use rocx_contracts::{CommandId, MarkupViewMode, ResourceLimits};
use rocx_store::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES,
    CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_COMMENTS,
    REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, REL_TYPE_HYPERLINK,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, StoryScope,
    TransactionOptions, TreeDocOp, WML_NS, write_zip_deterministic,
};
use serde_json::{Value, json};

use crate::builtin_registry;
use crate::commands::{CommandOutcome, CommandRequest};
use crate::control::{ControlClient, ControlServer, ControlServerConfig};
use crate::error::CommandError;
use crate::host::QueuedDocumentHost;
use crate::limits::{MAX_QUERY_RESPONSE_BYTES, MAX_QUERY_TABLE_CELLS, MAX_SELECTED_TEXT_CHARS};
use crate::session::{EditorSession, SessionConfig};

fn cmd(id: &str) -> CommandId {
    CommandId::new(id).expect("valid CommandId")
}

fn exec(
    session: &mut EditorSession,
    id: &str,
    params: Value,
) -> Result<CommandOutcome, CommandError> {
    session.execute_command(CommandRequest::new(cmd(id), params))
}

#[test]
fn query_commands_registered_and_non_mutating() {
    let reg = builtin_registry();
    for id in [
        "doc.getText",
        "doc.getParagraphs",
        "doc.getTables",
        "doc.getOutline",
        "doc.getSelection",
        "doc.setSelection",
        "doc.listCommands",
    ] {
        let meta = reg
            .meta(id)
            .unwrap_or_else(|| panic!("missing built-in query command `{id}`"));
        assert!(!meta.mutates_document, "{id} must be non-mutating");
        assert!(
            !meta.blocks_under_track_revisions,
            "{id} must work under trackRevisions"
        );
    }
}

#[test]
fn get_text_truncates_and_honors_markup_modes_and_stories() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rId4" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
              <w:p><w:r><w:t xml:space="preserve">Keep </w:t></w:r><w:del w:id="1" w:author="Bob"><w:r><w:delText>Old</w:delText></w:r></w:del><w:ins w:id="2" w:author="Alice"><w:r><w:t>New</w:t></w:r></w:ins></w:p>
              <w:del w:id="3" w:author="Bob"><w:p><w:r><w:delText>DeletedPara</w:delText></w:r></w:p></w:del>
              <w:p><w:r><w:t>Tail 😀</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let header_xml =
        format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>HeaderText</w:t></w:r></w:p></w:hdr>"#);
    let fn_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:r><w:t>NoteText</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/header1.xml".to_owned(), header_xml.as_bytes()),
        ("word/footnotes.xml".to_owned(), fn_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    let no_markup = exec(&mut session, "doc.getText", json!({})).unwrap();
    assert_eq!(no_markup.data["text"], "Keep New\nTail 😀");
    assert_eq!(no_markup.data["totalChars"], 15);
    assert_eq!(no_markup.data["returnedChars"], 15);
    assert_eq!(no_markup.data["truncated"], false);
    assert_eq!(no_markup.data["markupMode"], "noMarkup");

    let truncated = exec(&mut session, "doc.getText", json!({ "maxChars": 7 })).unwrap();
    assert_eq!(truncated.data["text"], "Keep Ne");
    assert_eq!(truncated.data["totalChars"], 15);
    assert_eq!(truncated.data["returnedChars"], 7);
    assert_eq!(truncated.data["truncated"], true);

    session.set_markup_mode(MarkupViewMode::AllMarkup);
    let all_markup = exec(&mut session, "doc.getText", json!({})).unwrap();
    assert_eq!(all_markup.data["text"], "Keep OldNew\nDeletedPara\nTail 😀");
    assert_eq!(all_markup.data["markupMode"], "allMarkup");

    session.set_markup_mode(MarkupViewMode::Original);
    let original = exec(&mut session, "doc.getText", json!({})).unwrap();
    assert_eq!(original.data["text"], "Keep Old\nDeletedPara\nTail 😀");
    assert_eq!(original.data["markupMode"], "original");

    let hdr = exec(
        &mut session,
        "doc.getText",
        json!({ "story": StoryScope::HeaderFooter { rel_id: "rId3".to_owned() } }),
    )
    .unwrap();
    assert_eq!(hdr.data["text"], "HeaderText");

    // Relationship pointing to non-header/footer part (styles.xml) must fail cleanly.
    let bad_rel = exec(
        &mut session,
        "doc.getText",
        json!({ "story": StoryScope::HeaderFooter { rel_id: "rId1".to_owned() } }),
    )
    .unwrap_err();
    assert!(matches!(bad_rel, CommandError::BadRequest(_)));

    let err = exec(&mut session, "doc.getText", json!({ "bogus": true })).unwrap_err();
    assert!(matches!(err, CommandError::BadRequest(_)));
}

fn new_normal_session() -> EditorSession {
    let tpl = rocx_store::embedded_default_normal_dotx();
    let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
    EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap()
}

#[test]
fn get_paragraphs_paginates_and_projects_styles_lists_and_runs() {
    let mut session = new_normal_session();
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Heading Alpha" }),
    )
    .unwrap();
    exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Bold 😀" }),
    )
    .unwrap();
    let p1 = session.store().body().index().paragraphs()[1];
    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: p1,
                    properties: vec![rocx_store::OoxmlProperty::val("pStyle", "Heading2")],
                    suppress_line_numbers: None,
                    suppress_auto_hyphens: None,
                },
                TreeDocOp::SetListNumbering {
                    paragraph_id: p1,
                    num_id: Some("7".to_owned()),
                    level: Some(2),
                    list_kind: Some(rocx_store::ListKind::Ordered),
                },
            ],
            TransactionOptions::interactive(),
        )
        .unwrap();
    exec(&mut session, "edit.selectAll", json!({})).unwrap();
    let _ = exec(&mut session, "text.bold", json!({ "value": true })).unwrap();

    let p0 = session.store().body().index().paragraphs()[0];
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetParagraphProperties {
                paragraph_id: p0,
                properties: vec![rocx_store::OoxmlProperty::val("pStyle", "Heading1")],
                suppress_line_numbers: None,
                suppress_auto_hyphens: None,
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

    let page1 = exec(
        &mut session,
        "doc.getParagraphs",
        json!({ "offset": 0, "limit": 1, "includeRuns": true }),
    )
    .unwrap();
    assert_eq!(page1.data["totalParagraphs"], 2);
    assert_eq!(page1.data["offset"], 0);
    assert_eq!(page1.data["limit"], 1);
    assert_eq!(page1.data["truncated"], true);
    let para0 = &page1.data["paragraphs"][0];
    assert_eq!(para0["index"], 0);
    assert_eq!(para0["nodeId"], p0.0);
    assert_eq!(para0["styleId"], "Heading1");
    assert_eq!(para0["headingLevel"], 1);
    assert_eq!(para0["text"], "Heading Alpha");
    assert_eq!(para0["utf16Len"], 13);
    let runs0 = para0["runs"].as_array().expect("runs present");
    assert!(!runs0.is_empty());
    assert_eq!(runs0[0]["bold"], true);

    let page2 = exec(
        &mut session,
        "doc.getParagraphs",
        json!({ "offset": 1, "limit": 10, "includeRuns": false }),
    )
    .unwrap();
    assert_eq!(page2.data["truncated"], false);
    let para1 = &page2.data["paragraphs"][0];
    assert_eq!(para1["index"], 1);
    assert_eq!(para1["styleId"], "Heading2");
    assert_eq!(para1["headingLevel"], 2);
    assert_eq!(para1["listNumId"], "7");
    assert_eq!(para1["listLevel"], 2);
    assert_eq!(para1["utf16Len"], 7);
    assert!(para1.get("runs").is_none());
}

#[test]
fn get_paragraphs_empty_slice_returns_early_with_matching_schema() {
    let mut session = new_normal_session();
    exec(&mut session, "edit.insertText", json!({ "text": "Para 0" })).unwrap();
    exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
    exec(&mut session, "edit.insertText", json!({ "text": "Para 1" })).unwrap();

    let zero_limit = exec(
        &mut session,
        "doc.getParagraphs",
        json!({ "offset": 0, "limit": 0 }),
    )
    .unwrap();
    assert_eq!(zero_limit.data["paragraphs"], json!([]));
    assert_eq!(zero_limit.data["totalParagraphs"], 2);
    assert_eq!(zero_limit.data["offset"], 0);
    assert_eq!(zero_limit.data["limit"], 0);
    assert_eq!(zero_limit.data["truncated"], true);

    let past_end = exec(
        &mut session,
        "doc.getParagraphs",
        json!({ "offset": 99, "limit": 10 }),
    )
    .unwrap();
    assert_eq!(past_end.data["paragraphs"], json!([]));
    assert_eq!(past_end.data["totalParagraphs"], 2);
    assert_eq!(past_end.data["offset"], 99);
    assert_eq!(past_end.data["limit"], 10);
    assert_eq!(past_end.data["truncated"], false);
}

#[test]
fn get_tables_and_outline_project_and_truncate_cleanly() {
    let mut session = new_normal_session();
    let p0 = session.store().body().index().paragraphs()[0];
    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Sec 1".to_owned(),
                },
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: p0,
                    properties: vec![rocx_store::OoxmlProperty::val("pStyle", "Heading1")],
                    suppress_line_numbers: None,
                    suppress_auto_hyphens: None,
                },
                TreeDocOp::InsertTable {
                    anchor_block_id: p0,
                    insert_after: true,
                    rows: 2,
                    cols: 3,
                    column_widths_twips: None,
                    style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let paras = session.store().body().index().paragraphs().to_vec();
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: paras[1],
                offset: 0,
                text: "Cell00".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

    let outline = exec(&mut session, "doc.getOutline", json!({})).unwrap();
    assert_eq!(outline.data["totalEntries"], 1);
    assert_eq!(outline.data["truncated"], false);
    assert_eq!(outline.data["entries"][0]["paragraphIndex"], 0);
    assert_eq!(outline.data["entries"][0]["level"], 1);
    assert_eq!(outline.data["entries"][0]["text"], "Sec 1");

    let outline_cap = exec(&mut session, "doc.getOutline", json!({ "maxEntries": 0 })).unwrap();
    assert_eq!(outline_cap.data["totalEntries"], 1);
    assert_eq!(outline_cap.data["truncated"], true);

    let tables = exec(
        &mut session,
        "doc.getTables",
        json!({ "maxCellsPerTable": 4 }),
    )
    .unwrap();
    assert_eq!(tables.data["totalTables"], 1);
    assert_eq!(tables.data["truncated"], false);
    let t0 = &tables.data["tables"][0];
    assert_eq!(t0["rowCount"], 2);
    assert_eq!(t0["colCount"], 3);
    assert_eq!(t0["cellsTruncated"], true);
    assert_eq!(t0["rows"][0][0]["text"], "Cell00");
    assert_eq!(t0["rows"][0][0]["paragraphIndices"], json!([1]));
}

#[test]
fn selection_commands_handle_indices_node_ids_clamping_and_bounds() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    exec(&mut session, "edit.insertText", json!({ "text": "A😀B" })).unwrap();
    exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
    let p1 = session.store().body().index().paragraphs()[1];
    exec(&mut session, "edit.insertText", json!({ "text": "Second" })).unwrap();

    // Odd UTF-16 offset `2` inside "A😀B" clamps to `1`, and `999` clamps to `4`.
    let set_surr = exec(
        &mut session,
        "doc.setSelection",
        json!({ "paragraphIndex": 0, "anchorOffset": 2, "focusOffset": 999 }),
    )
    .unwrap();
    assert_eq!(set_surr.data["anchorParagraphIndex"], 0);
    assert_eq!(set_surr.data["anchorOffset"], 1);
    assert_eq!(set_surr.data["focusParagraphIndex"], 0);
    assert_eq!(set_surr.data["focusOffset"], 4);
    assert_eq!(set_surr.data["isCollapsed"], false);

    let got = exec(&mut session, "doc.getSelection", json!({})).unwrap();
    assert_eq!(got.data["selectedText"], "😀B");
    assert_eq!(got.data["textTruncated"], false);

    // Select across paragraphs by nodeId.
    let set_nodes = exec(
        &mut session,
        "doc.setSelection",
        json!({ "nodeId": p0.0, "anchorOffset": 1, "focusNodeId": p1.0, "focusOffset": 3 }),
    )
    .unwrap();
    assert_eq!(set_nodes.data["anchorParagraphId"], p0.0);
    assert_eq!(set_nodes.data["focusParagraphId"], p1.0);
    let got_multi = exec(&mut session, "doc.getSelection", json!({})).unwrap();
    assert_eq!(got_multi.data["selectedText"], "😀B\nSec");

    // Mutually exclusive params must fail cleanly.
    assert!(matches!(
        exec(
            &mut session,
            "doc.setSelection",
            json!({ "paragraphIndex": 0, "nodeId": p0.0 })
        )
        .unwrap_err(),
        CommandError::BadRequest(_)
    ));
    assert!(matches!(
        exec(
            &mut session,
            "doc.setSelection",
            json!({ "paragraphIndex": 0, "focusParagraphIndex": 1, "focusNodeId": p1.0 })
        )
        .unwrap_err(),
        CommandError::BadRequest(_)
    ));

    // Selected text exceeding MAX_SELECTED_TEXT_CHARS sets textTruncated = true.
    let huge = "x".repeat(MAX_SELECTED_TEXT_CHARS + 25);
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p1,
                offset: 0,
                text: huge,
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    exec(
        &mut session,
        "doc.setSelection",
        json!({ "paragraphIndex": 1, "anchorOffset": 0, "focusOffset": 999_999 }),
    )
    .unwrap();
    let big_sel = exec(&mut session, "doc.getSelection", json!({})).unwrap();
    assert_eq!(big_sel.data["textTruncated"], true);
    assert_eq!(
        big_sel.data["selectedText"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        MAX_SELECTED_TEXT_CHARS
    );
}

#[test]
fn list_commands_returns_sorted_filtered_metadata() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let all = exec(&mut session, "doc.listCommands", json!({})).unwrap();
    let total = all.data["total"].as_u64().unwrap();
    assert!(total >= 97);

    let doc_only = exec(
        &mut session,
        "doc.listCommands",
        json!({ "prefix": "doc." }),
    )
    .unwrap();
    let cmds = doc_only.data["commands"].as_array().unwrap();
    let ids: Vec<&str> = cmds.iter().map(|c| c["id"].as_str().unwrap()).collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    assert_eq!(ids, sorted);
    assert!(ids.contains(&"doc.getText"));
    assert!(ids.contains(&"doc.listCommands"));
    assert_eq!(doc_only.data["total"], ids.len());
}

fn session_from_xml(doc_xml: &str, styles_xml: &str) -> EditorSession {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap()
}

fn with_loopback_control<F>(mut session: EditorSession, name: &str, f: F)
where
    F: FnOnce(&mut ControlClient),
{
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    let profile_dir = std::env::temp_dir().join(format!(
        "rust-docx-query-ctrl-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&profile_dir);
    std::fs::create_dir_all(&profile_dir).unwrap();

    let (host_client, mut inbox) = QueuedDocumentHost::pair(16);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    let pump = std::thread::spawn(move || {
        while !stop_bg.load(Ordering::Acquire) {
            inbox.drain_on_main_thread(&mut session);
            std::thread::sleep(Duration::from_millis(1));
        }
        inbox.drain_on_main_thread(&mut session);
    });

    let mut server = ControlServer::start_with_client(
        ControlServerConfig {
            bind_host: "127.0.0.1".to_owned(),
            bind_port: 0,
            profile_dir: profile_dir.clone(),
            instance_id: name.to_owned(),
            auth_timeout: Duration::from_secs(2),
            max_line_bytes: ResourceLimits::DEFAULT.max_control_line_bytes,
            max_connections: 4,
        },
        host_client,
    )
    .unwrap();
    let mut client =
        ControlClient::connect_from_profile(server.local_addr(), &profile_dir, name).unwrap();

    f(&mut client);

    drop(client);
    server.stop();
    stop.store(true, Ordering::Release);
    pump.join().unwrap();
    let _ = std::fs::remove_dir_all(&profile_dir);
}

fn control_exec(
    client: &mut ControlClient,
    id: &str,
    params: Value,
) -> Result<CommandOutcome, CommandError> {
    client.execute(CommandRequest::new(CommandId::new(id).unwrap(), params))
}

#[test]
fn get_paragraphs_hides_deleted_and_uninserted_ghost_metadata() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
              <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
            </w:styles>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
              <w:p><w:pPr><w:pStyle w:val="Normal"/></w:pPr><w:r><w:t>Lead</w:t></w:r></w:p>
              <w:del w:id="1" w:author="Bob"><w:p><w:pPr><w:pStyle w:val="Heading1"/><w:numPr><w:ilvl w:val="1"/><w:numId w:val="5"/></w:numPr></w:pPr><w:r><w:delText>GoneHeading</w:delText></w:r></w:p></w:del>
              <w:ins w:id="2" w:author="Alice"><w:p><w:pPr><w:pStyle w:val="Heading2"/><w:numPr><w:ilvl w:val="2"/><w:numId w:val="9"/></w:numPr></w:pPr><w:r><w:t>AddedHeading</w:t></w:r></w:p></w:ins>
            </w:body></w:document>"#
    );
    let mut session = session_from_xml(&doc_xml, &styles);

    let no_markup = exec(
        &mut session,
        "doc.getParagraphs",
        json!({ "includeRuns": true }),
    )
    .unwrap();
    let paras_nm = no_markup.data["paragraphs"].as_array().unwrap();
    assert_eq!(paras_nm.len(), 3);
    assert_eq!(paras_nm[0]["visible"], true);
    assert_eq!(paras_nm[1]["visible"], false);
    assert_eq!(paras_nm[1]["text"], "");
    assert_eq!(paras_nm[1]["utf16Len"], 0);
    assert_eq!(paras_nm[1]["runs"], json!([]));
    assert!(paras_nm[1]["styleId"].is_null());
    assert!(paras_nm[1]["headingLevel"].is_null());
    assert!(paras_nm[1]["listNumId"].is_null());
    assert!(paras_nm[1]["listLevel"].is_null());
    assert_eq!(paras_nm[2]["visible"], true);
    assert_eq!(paras_nm[2]["headingLevel"], 2);
    assert_eq!(paras_nm[2]["listNumId"], "9");

    exec(
        &mut session,
        "review.setMarkupMode",
        json!({ "mode": "original" }),
    )
    .unwrap();
    let original = exec(&mut session, "doc.getParagraphs", json!({})).unwrap();
    let paras_orig = original.data["paragraphs"].as_array().unwrap();
    assert_eq!(paras_orig[1]["visible"], true);
    assert_eq!(paras_orig[1]["headingLevel"], 1);
    assert_eq!(paras_orig[1]["listNumId"], "5");
    assert_eq!(paras_orig[2]["visible"], false);
    assert!(paras_orig[2]["styleId"].is_null());
    assert!(paras_orig[2]["headingLevel"].is_null());
    assert!(paras_orig[2]["listNumId"].is_null());
    assert!(paras_orig[2]["listLevel"].is_null());
}

#[test]
fn hostile_grid_span_does_not_overflow_table_col_count() {
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
              <w:tbl>
                <w:tr>
                  <w:tc><w:tcPr><w:gridSpan w:val="18446744073709551615"/></w:tcPr><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                  <w:tc><w:tcPr><w:gridSpan w:val="18446744073709551615"/></w:tcPr><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
                </w:tr>
              </w:tbl>
            </w:body></w:document>"#
    );
    let mut session = session_from_xml(&doc_xml, &styles);

    let res = exec(&mut session, "doc.getTables", json!({})).unwrap();
    assert_eq!(res.data["totalTables"], 1);
    assert!(res.data["tables"][0]["colCount"].as_u64().unwrap() > 0);
}

#[test]
fn query_commands_enforce_1mib_byte_budget_over_real_control_server() {
    // 1. doc.getText with 262_144 4-byte emojis / JSON quotes exceeds 1 MiB without byte budget.
    let mut emoji_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = emoji_session.store().body().index().paragraphs()[0];
    emoji_session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "😀\"".repeat(131_072),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let direct_text = exec(
        &mut emoji_session,
        "doc.getText",
        json!({ "maxChars": 262_144 }),
    )
    .unwrap();
    assert_eq!(direct_text.data["truncated"], true);
    assert!(serde_json::to_vec(&direct_text.data).unwrap().len() <= MAX_QUERY_RESPONSE_BYTES);
    with_loopback_control(emoji_session, "textcap", |client| {
        let res = control_exec(client, "doc.getText", json!({ "maxChars": 262_144 })).unwrap();
        assert_eq!(res.data["truncated"], true);
        assert!(serde_json::to_vec(&res.data).unwrap().len() <= MAX_QUERY_RESPONSE_BYTES);
    });

    // 2. Single huge paragraph and 200 large paragraphs (with/without includeRuns) stay <= byte cap.
    let mut single_huge_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let sh_p0 = single_huge_session.store().body().index().paragraphs()[0];
    single_huge_session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: sh_p0,
                offset: 0,
                text: "😀".repeat(300_000),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    with_loopback_control(single_huge_session, "hugepara", |client| {
        let res = control_exec(
            client,
            "doc.getParagraphs",
            json!({ "limit": 200, "includeRuns": true }),
        )
        .unwrap();
        assert_eq!(res.data["truncated"], true);
        assert_eq!(res.data["paragraphs"].as_array().unwrap().len(), 1);
        assert!(serde_json::to_vec(&res.data).unwrap().len() <= MAX_QUERY_RESPONSE_BYTES);
    });

    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut varied_ascii = |len: usize| -> String {
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789 ";
        let mut s = String::with_capacity(len);
        for _ in 0..len {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let idx = ((seed >> 33) as usize) % ALPHABET.len();
            s.push(ALPHABET[idx] as char);
        }
        s
    };

    let mut many_paras_xml = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>"#);
    for _ in 0..200 {
        many_paras_xml.push_str("<w:p><w:r><w:t>");
        many_paras_xml.push_str(&varied_ascii(7_500));
        many_paras_xml.push_str("</w:t></w:r></w:p>");
    }
    many_paras_xml.push_str("</w:body></w:document>");
    let many_paras_session = session_from_xml(
        &many_paras_xml,
        &format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#),
    );
    with_loopback_control(many_paras_session, "manyparas", |client| {
        let res = control_exec(
            client,
            "doc.getParagraphs",
            json!({ "limit": 200, "includeRuns": true }),
        )
        .unwrap();
        assert_eq!(res.data["truncated"], true);
        assert!(serde_json::to_vec(&res.data).unwrap().len() <= MAX_QUERY_RESPONSE_BYTES);
    });

    // 3. doc.getTables across 50 tables (> 2,000 cumulative cells) + single huge cell stay <= byte cap.
    let mut tables_xml = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>"#);
    for _ in 0..50 {
        tables_xml.push_str("<w:tbl>");
        for _ in 0..5 {
            tables_xml.push_str("<w:tr>");
            for _ in 0..10 {
                tables_xml.push_str("<w:tc><w:p><w:r><w:t>");
                tables_xml.push_str(&varied_ascii(32));
                tables_xml.push_str("</w:t></w:r></w:p></w:tc>");
            }
            tables_xml.push_str("</w:tr>");
        }
        tables_xml.push_str("</w:tbl>");
    }
    tables_xml.push_str("</w:body></w:document>");
    let tables_session =
        session_from_xml(&tables_xml, &format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#));
    with_loopback_control(tables_session, "manytables", |client| {
        let res = control_exec(
            client,
            "doc.getTables",
            json!({ "limit": 50, "maxCellsPerTable": 2_000 }),
        )
        .unwrap();
        assert_eq!(res.data["truncated"], true);
        assert!(serde_json::to_vec(&res.data).unwrap().len() <= MAX_QUERY_RESPONSE_BYTES);
        let total_cells: usize = res.data["tables"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|t| t["rows"].as_array().unwrap())
            .map(|r| r.as_array().unwrap().len())
            .sum();
        assert!(total_cells <= MAX_QUERY_TABLE_CELLS);
    });

    let mut huge_cell_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let hc_p0 = huge_cell_session.store().body().index().paragraphs()[0];
    huge_cell_session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertTable {
                anchor_block_id: hc_p0,
                insert_after: true,
                rows: 1,
                cols: 1,
                column_widths_twips: None,
                style_id: None,
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let cell_p = huge_cell_session.store().body().index().paragraphs()[1];
    huge_cell_session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: cell_p,
                offset: 0,
                text: "C".repeat(700_000),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    with_loopback_control(huge_cell_session, "hugecell", |client| {
        let res = control_exec(client, "doc.getTables", json!({})).unwrap();
        assert_eq!(res.data["truncated"], true);
        assert_eq!(res.data["tables"][0]["cellsTruncated"], true);
        assert!(serde_json::to_vec(&res.data).unwrap().len() <= MAX_QUERY_RESPONSE_BYTES);
    });

    // 4. doc.getOutline across 500 huge headings stays <= byte cap.
    let heading_styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
            </w:styles>"#
    );
    let mut outline_xml = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>"#);
    for _ in 0..500 {
        outline_xml.push_str(r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>"#);
        outline_xml.push_str(&varied_ascii(2_500));
        outline_xml.push_str("</w:t></w:r></w:p>");
    }
    outline_xml.push_str("</w:body></w:document>");
    let outline_session = session_from_xml(&outline_xml, &heading_styles);
    with_loopback_control(outline_session, "hugeoutline", |client| {
        let res = control_exec(client, "doc.getOutline", json!({ "maxEntries": 500 })).unwrap();
        assert_eq!(res.data["truncated"], true);
        assert_eq!(res.data["totalEntries"], 500);
        assert!(serde_json::to_vec(&res.data).unwrap().len() <= MAX_QUERY_RESPONSE_BYTES);
    });
}

fn build_rich_objects_session() -> EditorSession {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
              <w:body>
                <w:p><w:bookmarkStart w:id="0" w:name="_GoBack"/><w:bookmarkEnd w:id="0"/><w:bookmarkStart w:id="1" w:name="BmOne"/><w:r><w:t>P0</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>
                <w:p><w:r><w:footnoteReference w:id="1"/></w:r><w:hyperlink r:id="rId6"><w:r><w:t>ExtSite</w:t></w:r></w:hyperlink><w:fldSimple w:instr=" PAGE "><w:r><w:t>1</w:t></w:r></w:fldSimple></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="continuous"/></w:sectPr></w:pPr><w:commentRangeStart w:id="1"/><w:r><w:t>Middle</w:t></w:r><w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r><w:r><w:endnoteReference w:id="1"/></w:r></w:p>
                <w:p><w:bookmarkStart w:id="2" w:name="BmTwo"/><w:r><w:t>Sec2</w:t></w:r><w:bookmarkEnd w:id="2"/><w:r><w:footnoteReference w:id="2"/></w:r><w:r><w:endnoteReference w:id="2"/></w:r></w:p>
                <w:p><w:hyperlink w:anchor="BmOne"><w:r><w:t>Internal</w:t></w:r></w:hyperlink><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> DATE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Today</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:commentReference w:id="2"/></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> AUTHOR </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                <w:sectPr/>
              </w:body>
            </w:document>"#
    );
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p/></w:footnote><w:footnote w:id="0"><w:p/></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>First foot</w:t></w:r></w:p></w:footnote><w:footnote w:id="2"><w:p><w:r><w:t>Second foot</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let endnotes_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}"><w:endnote w:id="0"><w:p/></w:endnote><w:endnote w:id="1"><w:p><w:r><w:t>First end</w:t></w:r></w:p></w:endnote><w:endnote w:id="2"><w:p><w:r><w:t>Second end</w:t></w:r></w:p></w:endnote></w:endnotes>"#
    );
    let comments_xml = format!(
        r#"<w:comments xmlns:w="{WML_NS}"><w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>First remark</w:t></w:r></w:p></w:comment><w:comment w:id="2" w:author="Bob"><w:p><w:r><w:t>Second remark</w:t></w:r></w:p></w:comment></w:comments>"#
    );
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="rId4" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/><Relationship Id="rId5" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/><Relationship Id="rId6" Type="{REL_TYPE_HYPERLINK}" Target="https://example.com" TargetMode="External"/></Relationships>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/footnotes.xml".to_owned(), footnotes_xml.as_bytes()),
        ("word/endnotes.xml".to_owned(), endnotes_xml.as_bytes()),
        ("word/comments.xml".to_owned(), comments_xml.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut s = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let pids = s.store().body().index().paragraphs().to_vec();
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let img1 = exec(
            &mut s,
            "image.insert",
            json!({ "bytesBase64": png_b64, "contentType": "image/png", "name": "Pic1", "altText": "Alt 1" }),
        )
        .unwrap();
    assert!(img1.changed);
    exec(
        &mut s,
        "doc.setSelection",
        json!({ "nodeId": pids[3].0, "anchorOffset": 0 }),
    )
    .unwrap();
    let img2 = exec(
        &mut s,
        "image.insert",
        json!({ "bytesBase64": png_b64, "contentType": "image/png", "name": "Pic2" }),
    )
    .unwrap();
    let deco_id = img2.data["drawingId"].as_u64().unwrap();
    exec(
        &mut s,
        "image.altText",
        json!({ "drawingId": deco_id, "decorative": true }),
    )
    .unwrap();
    exec(
        &mut s,
        "table.insert",
        json!({ "rows": 2, "cols": 2, "insertAfter": true }),
    )
    .unwrap();
    exec(
        &mut s,
        "doc.setSelection",
        json!({ "nodeId": pids[4].0, "anchorOffset": 0 }),
    )
    .unwrap();
    exec(
        &mut s,
        "table.insert",
        json!({ "rows": 1, "cols": 3, "insertAfter": true }),
    )
    .unwrap();
    s
}

fn assert_rich_objects_all(s: &mut EditorSession) {
    let all = exec(s, "doc.listObjects", json!({ "kind": "all" })).unwrap();
    assert!(!all.changed);
    assert_eq!(all.data["truncated"], false);
    for (cat, expected_count) in [
        ("tables", 2usize),
        ("images", 2),
        ("bookmarks", 2),
        ("sections", 2),
        ("hyperlinks", 2),
        ("footnotes", 2),
        ("endnotes", 2),
        ("comments", 2),
        ("fields", 3),
    ] {
        assert_eq!(all.data["counts"][cat], expected_count, "count `{cat}`");
    }
    assert_eq!(all.data["images"][0]["altText"], "Alt 1");
    assert_eq!(all.data["images"][0]["decorative"], false);
    assert_eq!(all.data["images"][1]["decorative"], true);
    assert_eq!(all.data["sections"][1]["breakType"], "continuous");
    assert_eq!(all.data["hyperlinks"][0]["target"], "https://example.com");
    assert_eq!(all.data["hyperlinks"][1]["target"], "#BmOne");
    assert_eq!(all.data["footnotes"][0]["preview"], "First foot");
    assert_eq!(all.data["endnotes"][1]["preview"], "Second end");
    assert_eq!(all.data["comments"][0]["author"], "Alice");
    assert_eq!(all.data["fields"][0]["kind"], "simple");
    assert_eq!(all.data["fields"][0]["instruction"], "PAGE");
    assert_eq!(all.data["fields"][1]["kind"], "complex");
    assert_eq!(all.data["fields"][1]["instruction"], "DATE");
    assert_eq!(all.data["fields"][2]["instruction"], "AUTHOR");
}

fn assert_rich_objects_filters_and_limit(s: &mut EditorSession) {
    let cats = [
        "tables",
        "images",
        "bookmarks",
        "sections",
        "hyperlinks",
        "footnotes",
        "endnotes",
        "comments",
        "fields",
    ];
    for wanted in cats {
        let filtered = exec(s, "doc.listObjects", json!({ "kind": wanted })).unwrap();
        assert_eq!(filtered.data["truncated"], false);
        for c in cats {
            let len = filtered.data[c].as_array().unwrap().len();
            assert_eq!(len >= 2, c == wanted, "category `{c}` for `{wanted}`");
        }
        assert_eq!(filtered.data["counts"]["tables"], 2);
    }
    let limited = exec(s, "doc.listObjects", json!({ "limit": 1 })).unwrap();
    assert_eq!(limited.data["truncated"], true);
    for c in cats {
        assert_eq!(limited.data[c].as_array().unwrap().len(), 1);
    }
    assert_eq!(limited.data["counts"]["fields"], 3);
}

#[test]
fn doc_list_objects_covers_all_object_types_kind_filters_and_limit() {
    let mut s = build_rich_objects_session();
    assert_rich_objects_all(&mut s);
    assert_rich_objects_filters_and_limit(&mut s);
    assert!(exec(&mut s, "doc.listObjects", json!({ "kind": "unknown" })).is_err());
    assert!(exec(&mut s, "doc.listObjects", json!({ "extra": 1 })).is_err());
    assert!(exec(&mut s, "doc.getProperties", json!({ "extra": 1 })).is_err());
    let props = exec(&mut s, "doc.getProperties", json!({})).unwrap();
    assert_eq!(props.data["stats"]["tables"], 2);
    assert_eq!(props.data["stats"]["images"], 2);
}

#[test]
fn cross_reference_targets_enumerates_all_kinds_and_filters() {
    let mut s = build_rich_objects_session();
    let p0 = s.store().body().index().paragraphs()[0];
    s.transact_story(
        StoryScope::Body,
        [
            TreeDocOp::SetParagraphProperties {
                paragraph_id: p0,
                properties: vec![rocx_store::OoxmlProperty::val("pStyle", "Heading1")],
                suppress_line_numbers: None,
                suppress_auto_hyphens: None,
            },
            TreeDocOp::InsertCaption {
                anchor_paragraph_id: p0,
                label: "Figure".to_owned(),
                text: "System Diagram".to_owned(),
                separator: ": ".to_owned(),
                position: rocx_store::CaptionPosition::Below,
                include_chapter_level: None,
                bookmark_name: Some("_RefCapFig1".to_owned()),
            },
        ],
        TransactionOptions::interactive(),
    )
    .unwrap();

    let all = exec(&mut s, "doc.crossReferenceTargets", json!({})).expect("all targets");
    assert!(!all.changed);
    let all_arr = all.data["targets"].as_array().unwrap();
    assert!(all_arr.iter().any(|t| t["targetKind"] == "heading"));
    assert!(
        all_arr
            .iter()
            .any(|t| t["targetKind"] == "bookmark" && t["bookmark"] == "BmOne")
    );
    assert!(
        all_arr
            .iter()
            .any(|t| t["targetKind"] == "caption" && t["label"] == "Figure")
    );
    assert!(all_arr.iter().any(|t| t["targetKind"] == "footnote"));
    assert!(all_arr.iter().any(|t| t["targetKind"] == "endnote"));

    let caps = exec(
        &mut s,
        "doc.crossReferenceTargets",
        json!({ "targetKind": "caption", "label": "figure" }),
    )
    .unwrap();
    let cap_arr = caps.data["targets"].as_array().unwrap();
    assert_eq!(cap_arr.len(), 1);
    assert_eq!(cap_arr[0]["bookmark"], "_RefCapFig1");

    let no_tbl = exec(
        &mut s,
        "doc.crossReferenceTargets",
        json!({ "targetKind": "caption", "label": "Table" }),
    )
    .unwrap();
    assert!(no_tbl.data["targets"].as_array().unwrap().is_empty());

    assert!(
        exec(
            &mut s,
            "doc.crossReferenceTargets",
            json!({ "targetKind": "invalid" })
        )
        .is_err()
    );
    assert!(exec(&mut s, "doc.crossReferenceTargets", json!({ "unknown": 1 })).is_err());
}
