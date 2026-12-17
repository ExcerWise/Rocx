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

fn new_normal_session() -> EditorSession {
    let tpl = rocx_store::embedded_default_normal_dotx();
    let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
    EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap()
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

mod query_commands_registered;
