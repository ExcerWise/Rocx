use rocx_commands::{EditorSession, SessionConfig};
use rocx_contracts::ResourceLimits;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_ENDNOTES,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
};

use super::{
    NavigatorObjectKind, collect_object_navigator, jump_to_navigator_object, truncate_label,
};

#[test]
fn blank_document_object_navigator_has_default_section_and_zero_other_objects() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let layout = session.ensure_layout().expect("layout").clone();
    let model = collect_object_navigator(&mut session, Some(&layout));

    assert_eq!(model.count(NavigatorObjectKind::Sections), 1);
    assert_eq!(model.count(NavigatorObjectKind::Tables), 0);
    assert_eq!(model.count(NavigatorObjectKind::Images), 0);
    assert_eq!(model.count(NavigatorObjectKind::Bookmarks), 0);
    assert_eq!(model.count(NavigatorObjectKind::Hyperlinks), 0);
    assert_eq!(model.count(NavigatorObjectKind::Footnotes), 0);
    assert_eq!(model.count(NavigatorObjectKind::Endnotes), 0);
    assert_eq!(model.count(NavigatorObjectKind::Comments), 0);
    assert_eq!(model.count(NavigatorObjectKind::Fields), 0);
    assert_eq!(model.count(NavigatorObjectKind::Captions), 0);
    assert_eq!(model.count(NavigatorObjectKind::IndexEntries), 0);
    assert_eq!(model.count(NavigatorObjectKind::Citations), 0);
    assert_eq!(model.count(NavigatorObjectKind::Subdocuments), 0);
    assert_eq!(model.total_objects(), 1);
    assert!(model.heading_stats.is_empty());
    assert!(
        model
            .heading_stats_for(rocx_contracts::NodeId(999))
            .is_none()
    );
}

#[test]
fn object_navigator_covers_sections_endnotes_fields_and_label_truncation() {
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:fldSimple w:instr=" PAGE "><w:r><w:t>1</w:t></w:r></w:fldSimple></w:p>
                <w:p><w:r><w:t>Endnote anchor</w:t></w:r><w:r><w:endnoteReference w:id="1"/></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="nextPage"/></w:sectPr></w:pPr><w:r><w:t>Sec 1 end</w:t></w:r></w:p>
                <w:p><w:r><w:t>Sec 2 start</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let endnotes_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}">
              <w:endnote w:id="1"><w:p><w:r><w:t>Endnote body</w:t></w:r></w:p></w:endnote>
            </w:endnotes>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="r3" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/endnotes.xml".to_owned(), endnotes_xml.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    let model = collect_object_navigator(&mut session, Some(&layout));

    assert_eq!(model.count(NavigatorObjectKind::Fields), 1);
    assert_eq!(model.count(NavigatorObjectKind::Endnotes), 1);
    assert_eq!(model.count(NavigatorObjectKind::Sections), 2);

    for kind in [
        NavigatorObjectKind::Fields,
        NavigatorObjectKind::Endnotes,
        NavigatorObjectKind::Sections,
    ] {
        let item = &model.items(kind)[0];
        let expected = item.target_paragraph_id.expect("target pid");
        jump_to_navigator_object(&mut session, item).expect("jump ok");
        assert_eq!(session.selection().focus().paragraph_id, expected);
    }

    let long = "x".repeat(100);
    let truncated = truncate_label(&long);
    assert_eq!(truncated.chars().count(), 64);
    assert!(truncated.ends_with('…'));
}

#[test]
fn object_navigator_formats_edge_cases_and_rejects_out_of_range_jump() {
    use rocx_contracts::NodeId;
    use serde_json::json;

    use super::{NavigatorObjectItem, format_item_text};

    for kind in NavigatorObjectKind::ALL {
        assert!(!kind.i18n_key().is_empty());
        assert!(!kind.goto_kind().is_empty());
        assert!(!kind.json_key().is_empty());
        let _ = kind.icon();
        let (lbl, _, _) = format_item_text(kind, 0, &json!({}), Some(2));
        assert!(!lbl.is_empty());
    }

    let (img_alt_lbl, img_pg, _) = format_item_text(
        NavigatorObjectKind::Images,
        0,
        &json!({ "name": "", "altText": "Diagram A" }),
        Some(0),
    );
    assert_eq!(img_alt_lbl, "Diagram A");
    assert_eq!(img_pg, "p. 1");

    let (hl_target_lbl, hl_detail, _) = format_item_text(
        NavigatorObjectKind::Hyperlinks,
        0,
        &json!({ "text": "", "target": "https://rocx.dev" }),
        None,
    );
    assert_eq!(hl_target_lbl, "https://rocx.dev");
    assert_eq!(hl_detail, "https://rocx.dev");

    let (cmt_author_only, _, _) = format_item_text(
        NavigatorObjectKind::Comments,
        0,
        &json!({ "author": "Alice", "preview": "" }),
        None,
    );
    assert_eq!(cmt_author_only, "Alice");

    let (cmt_preview_only, _, _) = format_item_text(
        NavigatorObjectKind::Comments,
        0,
        &json!({ "author": "", "preview": "Note" }),
        None,
    );
    assert_eq!(cmt_preview_only, "Note");

    let (fld_kind_only, _, _) = format_item_text(
        NavigatorObjectKind::Fields,
        0,
        &json!({ "kind": "REF", "instruction": "" }),
        None,
    );
    assert_eq!(fld_kind_only, "REF");

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let stale = NavigatorObjectItem {
        kind: NavigatorObjectKind::Tables,
        index: 99,
        label: "#100".to_owned(),
        detail: String::new(),
        target_paragraph_id: Some(NodeId(999)),
        target_node_id: None,
        target_part_id: None,
        bookmark_name: None,
        page_index: None,
    };
    assert!(jump_to_navigator_object(&mut session, &stale).is_err());
}

#[test]
fn object_navigator_lists_m17_captions_index_entries_citations_and_subdocs() {
    use rocx_commands::CommandRequest;
    use rocx_contracts::CommandId;
    use rocx_i18n::{Locale, catalog};
    use serde_json::json;

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let p0 = session.store().body().index().paragraphs()[0];
    let exec = |s: &mut EditorSession, cmd: &str, params: serde_json::Value| {
        s.execute_command(CommandRequest::new(
            CommandId::new(cmd).expect("valid cmd"),
            params,
        ))
    };

    exec(
        &mut session,
        "bibliography.upsertSource",
        json!({
            "tag": "Smith2024",
            "sourceType": "Book",
            "title": "Systems Design",
            "authors": [{ "first": "Jane", "middle": "", "last": "Smith" }],
            "year": "2024",
            "publisher": "Acme"
        }),
    )
    .expect("upsert source");

    exec(
        &mut session,
        "edit.insertText",
        json!({ "paragraphId": p0.0, "offset": 0, "text": "Intro body" }),
    )
    .expect("insert intro");
    exec(&mut session, "edit.splitParagraph", json!({})).expect("split 1");
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Citation host " }),
    )
    .expect("insert cite host");
    exec(&mut session, "edit.splitParagraph", json!({})).expect("split 2");
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Index host " }),
    )
    .expect("insert index host");

    let pids = session.store().body().index().paragraphs().to_vec();
    let cite_pid = pids[1];
    let xe_pid = pids[2];

    exec(
        &mut session,
        "bibliography.insertCitation",
        json!({
            "paragraphId": cite_pid.0,
            "offset": 14,
            "tag": "Smith2024",
            "pages": "42",
        }),
    )
    .expect("insert citation");

    exec(
        &mut session,
        "insert.caption",
        json!({
            "anchorParagraphId": cite_pid.0,
            "label": "Figure",
            "text": "Architecture Diagram",
            "position": "below"
        }),
    )
    .expect("insert caption");

    exec(
        &mut session,
        "insert.markIndexEntry",
        json!({
            "paragraphId": xe_pid.0,
            "offset": 0,
            "mainEntry": "Sorting",
            "subEntry": "Quicksort",
        }),
    )
    .expect("insert xe");

    exec(
        &mut session,
        "master.insertSubDocument",
        json!({
            "insertAfterBlockId": xe_pid.0,
            "targetPath": "chapters/ch1.docx",
        }),
    )
    .expect("insert subdoc without fs io");

    let layout = session.ensure_layout().expect("layout").clone();
    let model = collect_object_navigator(&mut session, Some(&layout));

    assert_eq!(model.count(NavigatorObjectKind::Captions), 1);
    assert_eq!(model.count(NavigatorObjectKind::IndexEntries), 1);
    assert_eq!(model.count(NavigatorObjectKind::Citations), 1);
    assert_eq!(model.count(NavigatorObjectKind::Subdocuments), 1);

    let cap_item = &model.items(NavigatorObjectKind::Captions)[0];
    assert!(cap_item.label.contains("Figure"));
    assert!(cap_item.label.contains("Architecture Diagram"));

    let xe_item = &model.items(NavigatorObjectKind::IndexEntries)[0];
    assert!(xe_item.label.contains("Sorting"));

    let cit_item = &model.items(NavigatorObjectKind::Citations)[0];
    assert!(cit_item.label.contains("Smith"));
    assert_eq!(cit_item.target_paragraph_id, Some(cite_pid));

    let sub_item = &model.items(NavigatorObjectKind::Subdocuments)[0];
    assert_eq!(sub_item.label, "chapters/ch1.docx");
    assert_eq!(sub_item.target_paragraph_id, Some(xe_pid));

    for kind in [
        NavigatorObjectKind::Captions,
        NavigatorObjectKind::IndexEntries,
        NavigatorObjectKind::Citations,
        NavigatorObjectKind::Subdocuments,
    ] {
        let item = &model.items(kind)[0];
        let expected_pid = item.target_paragraph_id.expect("target pid");
        let page_idx = jump_to_navigator_object(&mut session, item).expect("jump ok");
        assert!(page_idx.is_some());
        assert_eq!(session.selection().focus().paragraph_id, expected_pid);
        for loc in Locale::ALL {
            assert!(!catalog(loc).translate(kind.i18n_key()).trim().is_empty());
        }
    }
}

fn build_navigator_test_session(body_xml: &str) -> EditorSession {
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                {body_xml}
                <w:sectPr/>
              </w:body>
            </w:document>"#
    );
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <Types xmlns="{OPC_CONTENT_TYPES_NS}">
              <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
              <Default Extension="xml" ContentType="application/xml"/>
              <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
              <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
              <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <Relationships xmlns="{OPC_RELS_NS}">
              <Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>
            </Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <Relationships xmlns="{OPC_RELS_NS}">
              <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
              <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
            </Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ])
    .expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;
    EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session")
}

#[test]
fn object_navigator_nested_complex_fields_preserve_outer_instructions() {
    let mut session = build_navigator_test_session(
        r#"<w:p>
                <w:r><w:t>Figure </w:t></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> SEQ Figure </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>1</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:r><w:instrText xml:space="preserve"> \* ARABIC </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>1</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
            </w:p>
            <w:p>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> CITATION Smith2024 </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> DOCPROPERTY Year </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>2024</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:r><w:instrText xml:space="preserve"> \p 15 </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>(Smith, 2024, p. 15)</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> XE "OuterIndex" </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> REF Bm </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:r><w:instrText xml:space="preserve"> \b </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
            </w:p>"#,
    );
    let instrs = super::scan_body_field_instructions(session.package().main_part());
    assert!(
        instrs
            .iter()
            .any(|(_, i)| i.contains("SEQ Figure") && i.contains("ARABIC")),
        "outer SEQ instruction was truncated/corrupted: {instrs:?}"
    );
    assert!(
        instrs
            .iter()
            .any(|(_, i)| i.contains("CITATION Smith2024") && i.contains(r"\p 15")),
        "outer CITATION instruction was truncated/corrupted: {instrs:?}"
    );
    assert!(
        instrs
            .iter()
            .any(|(_, i)| i.contains(r#"XE "OuterIndex""#) && i.contains(r"\b")),
        "outer XE instruction was truncated/corrupted: {instrs:?}"
    );

    let model = collect_object_navigator(&mut session, None);
    assert_eq!(model.count(NavigatorObjectKind::Captions), 1);
    assert_eq!(model.count(NavigatorObjectKind::Citations), 1);
    assert_eq!(model.count(NavigatorObjectKind::IndexEntries), 1);
    assert_eq!(
        model.items(NavigatorObjectKind::Citations)[0].label,
        "Smith2024"
    );
    assert_eq!(
        model.items(NavigatorObjectKind::IndexEntries)[0].label,
        "OuterIndex"
    );
}

#[test]
fn object_navigator_excludes_deleted_and_moved_from_fields() {
    let mut session = build_navigator_test_session(
        r#"<w:p>
                <w:r><w:t>Live Caption </w:t></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> SEQ Figure \* ARABIC </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>1</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:del w:id="1" w:author="Alice" w:date="2026-01-01T00:00:00Z">
                    <w:r><w:delText>Deleted Caption </w:delText></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:delInstrText xml:space="preserve"> SEQ Figure \* ARABIC </w:delInstrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:delText>2</w:delText></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:delInstrText xml:space="preserve"> XE "DeletedIndex" </w:delInstrText></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:delInstrText xml:space="preserve"> CITATION Deleted2020 </w:delInstrText></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:del>
                <w:moveFrom w:id="2" w:author="Bob" w:date="2026-01-01T00:00:00Z">
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> SEQ Table \* ARABIC </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> XE "MovedIndex" </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> CITATION Moved2021 </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:moveFrom>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:delInstrText xml:space="preserve"> CITATION DelInstrOnly </w:delInstrText></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> CITATION Live2025 </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>(Live, 2025)</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> XE "LiveIndex" </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
            </w:p>"#,
    );
    let model = collect_object_navigator(&mut session, None);
    assert_eq!(model.count(NavigatorObjectKind::Captions), 1);
    assert_eq!(model.count(NavigatorObjectKind::IndexEntries), 1);
    assert_eq!(model.count(NavigatorObjectKind::Citations), 1);
    assert_eq!(
        model.items(NavigatorObjectKind::IndexEntries)[0].label,
        "LiveIndex"
    );
    assert_eq!(
        model.items(NavigatorObjectKind::Citations)[0].label,
        "Live2025"
    );
}

#[test]
fn m18_navigator_categories_cover_textboxes_header_controls_and_stale_target_error() {
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::CommandId;
    use rocx_i18n::{Locale, catalog};
    use serde_json::json;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    for loc in Locale::ALL {
        let cat = catalog(loc);
        for kind in NavigatorObjectKind::ALL {
            let text = cat.translate(kind.i18n_key());
            assert!(
                !text.trim().is_empty() && !text.starts_with("??"),
                "missing navigator key `{}` in {loc:?}",
                kind.i18n_key()
            );
        }
    }

    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.textBox").unwrap(),
            json!({ "text": "Sidebar Callout" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.headerFooter").unwrap(),
            json!({ "kind": "header", "type": "default" }),
        ))
        .unwrap();
    let main_id = session.package().main_part_id().clone();
    let header_rel_id = session
        .package()
        .relationships()
        .for_owner(Some(&main_id))
        .iter()
        .find(|r| r.rel_type == rocx_store::REL_TYPE_HEADER)
        .expect("header relationship")
        .id
        .clone();
    session
        .set_story_and_collapse(rocx_store::StoryScope::HeaderFooter {
            rel_id: header_rel_id,
        })
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({ "kind": "checkbox", "alias": "HeaderApprove", "inline": false }),
        ))
        .unwrap();

    let layout = session.ensure_layout().unwrap().clone();
    let model = collect_object_navigator(&mut session, Some(&layout));
    assert_eq!(model.count(NavigatorObjectKind::ShapesAndTextBoxes), 1);
    assert!(
        model.items(NavigatorObjectKind::ShapesAndTextBoxes)[0]
            .label
            .contains("Sidebar Callout")
    );
    assert_eq!(model.count(NavigatorObjectKind::FormControls), 1);
    assert_eq!(
        model.items(NavigatorObjectKind::FormControls)[0].label,
        "HeaderApprove"
    );

    let tb_item = &model.items(NavigatorObjectKind::ShapesAndTextBoxes)[0];
    jump_to_navigator_object(&mut session, tb_item).expect("jump to text box");
    assert_eq!(
        session.selection().selected_drawing(),
        tb_item.target_node_id
    );

    let hdr_ctl = &model.items(NavigatorObjectKind::FormControls)[0];
    jump_to_navigator_object(&mut session, hdr_ctl).expect("jump to header control");
    assert_eq!(session.selection().selected_sdt(), hdr_ctl.target_node_id);

    let stale = super::NavigatorObjectItem {
        kind: NavigatorObjectKind::FormControls,
        index: 0,
        label: "Deleted".to_owned(),
        detail: String::new(),
        target_paragraph_id: hdr_ctl.target_paragraph_id,
        target_node_id: Some(rocx_contracts::NodeId(999_999)),
        target_part_id: hdr_ctl.target_part_id.clone(),
        bookmark_name: None,
        page_index: None,
    };
    assert!(jump_to_navigator_object(&mut session, &stale).is_err());
}

#[test]
fn issue3_multiple_images_in_one_paragraph_across_pages_report_distinct_page_numbers() {
    let dir = std::env::temp_dir().join(format!(
        "rocx-issue3-pages-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let img_path = dir.join("tall.png");
    let img = image::RgbaImage::from_pixel(40, 40, image::Rgba([30, 120, 200, 255]));
    img.save(&img_path).unwrap();

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    // 3 tall images (5" x 6" = 4_572_000 x 5_486_400 EMU) in the same paragraph force 3 pages.
    for name in ["Tall A", "Tall B", "Tall C"] {
        session
            .execute_command(super::CommandRequest::new(
                rocx_contracts::CommandId::new("image.insert").unwrap(),
                serde_json::json!({
                    "path": img_path.to_string_lossy(),
                    "contentType": "image/png",
                    "name": name,
                    "widthEmu": 4_572_000,
                    "heightEmu": 5_486_400,
                }),
            ))
            .unwrap();
    }
    let layout = session.ensure_layout().unwrap().clone();
    assert!(
        layout.pages.len() >= 3,
        "expected at least 3 pages for 3 tall images, got {}",
        layout.pages.len()
    );

    let model = collect_object_navigator(&mut session, Some(&layout));
    let images = model.items(NavigatorObjectKind::Images);
    assert_eq!(images.len(), 3);
    let pages: Vec<Option<usize>> = images.iter().map(|i| i.page_index).collect();
    assert_eq!(pages, vec![Some(0), Some(1), Some(2)]);
    assert!(images[0].detail.contains("p. 1"));
    assert!(images[1].detail.contains("p. 2"));
    assert!(images[2].detail.contains("p. 3"));

    let jumped_page = jump_to_navigator_object(&mut session, &images[2]).unwrap();
    assert_eq!(jumped_page, Some(2));
    assert_eq!(
        session.selection().selected_drawing(),
        images[2].target_node_id
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn resolve_subdoc_target_paragraphs_handles_wrapped_mixed_bare_and_sdt_subdocs() {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, REL_TYPE_SUBDOCUMENT, RELS_NS, write_zip_deterministic,
    };

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId10" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch0.docx" TargetMode="External"/>
                <Relationship Id="rId11" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch1.docx" TargetMode="External"/>
                <Relationship Id="rId12" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch2.docx" TargetMode="External"/>
                <Relationship Id="rId13" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch3.docx" TargetMode="External"/>
            </Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>
                <w:p><w:subDoc r:id="rId10"/></w:p>
                <w:p><w:r><w:t>Lead Paragraph</w:t></w:r></w:p>
                <w:p><w:r><w:t>Mixed Paragraph</w:t></w:r><w:subDoc r:id="rId11"/></w:p>
                <w:subDoc r:id="rId12"/>
                <w:sdt><w:sdtPr><w:text/></w:sdtPr><w:sdtContent><w:p><w:subDoc r:id="rId13"/></w:p></w:sdtContent></w:sdt>
                <w:sectPr/>
            </w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        (
            "word/styles.xml".to_owned(),
            format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
        (
            "word/settings.xml".to_owned(),
            format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    let model = collect_object_navigator(&mut session, Some(&layout));
    let items = model.items(NavigatorObjectKind::Subdocuments);
    assert_eq!(items.len(), 4);

    let body_paras = session.store().body().index().paragraphs().to_vec();
    // Leading <w:p><w:subDoc/></w:p> resolves forward to "Lead Paragraph" (body_paras[1]).
    assert_eq!(items[0].target_paragraph_id, Some(body_paras[1]));
    // Mixed <w:p><w:r><w:t>Mixed Paragraph</w:t></w:r><w:subDoc/></w:p> resolves to itself (body_paras[2]).
    assert_eq!(items[1].target_paragraph_id, Some(body_paras[2]));
    // Bare <w:subDoc/> resolves backward to body_paras[2].
    assert_eq!(items[2].target_paragraph_id, Some(body_paras[2]));
    // SDT-wrapped <w:p><w:subDoc/></w:p> resolves backward to body_paras[2].
    assert_eq!(items[3].target_paragraph_id, Some(body_paras[2]));
}
