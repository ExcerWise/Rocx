#![forbid(unsafe_code)]

//! Milestone 13 Task 4 tests for outline promote/demote/subtree move commands.

use rocx_commands::{
    CommandRequest, DocumentSelection, EditorSession, SessionConfig, execute_slot, slot_state,
};
use rocx_contracts::{CommandId, ControlErrorCode, ResourceLimits};
use rocx_layout::CaretPosition;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    NodeKind, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlNode, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_SETTINGS, REL_TYPE_STYLES, StoryScope, WML_NS, project_final_paragraph_text,
    write_zip_deterministic,
};
use serde_json::json;

fn cmd(id: &str) -> CommandId {
    CommandId::new(id).expect("valid CommandId")
}

fn build_outline_pkg(body_xml: &str, settings_xml: &str) -> OoxmlPackage {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
            <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
            <w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="2"/></w:pPr></w:style>
        </w:styles>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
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
    ])
    .expect("write zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0
}

fn body_paragraphs_info(session: &EditorSession) -> Vec<(String, Option<String>, Option<String>)> {
    let body = session.package().main_part().root.children[0]
        .as_element()
        .expect("body");
    body.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::Paragraph)
        .map(|p| {
            let ppr = p
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.is_wml("pPr"));
            let p_style = ppr.and_then(|pr| {
                pr.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| c.is_wml("pStyle"))
                    .and_then(|e| e.wml_attr("val"))
                    .map(str::to_owned)
            });
            let outline_lvl = ppr.and_then(|pr| {
                pr.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| c.is_wml("outlineLvl"))
                    .and_then(|e| e.wml_attr("val"))
                    .map(str::to_owned)
            });
            (project_final_paragraph_text(p), p_style, outline_lvl)
        })
        .collect()
}

fn body_para_ids(session: &EditorSession) -> Vec<rocx_contracts::NodeId> {
    let body = session.package().main_part().root.children[0]
        .as_element()
        .expect("body");
    body.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::Paragraph)
        .map(|p| p.id)
        .collect()
}

fn select_para(session: &mut EditorSession, para_id: rocx_contracts::NodeId) {
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: para_id,
                utf16_offset: 0,
            },
        ))
        .expect("set selection");
}

#[test]
fn outline_promote_demote_and_subtree_moves_roundtrip_and_undo() {
    let pkg = build_outline_pkg(
        r#"
        <w:p><w:pPr><w:pStyle w:val="Heading1"/><w:outlineLvl w:val="0"/></w:pPr><w:r><w:t>Chapter 1</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Heading2"/><w:outlineLvl w:val="1"/></w:pPr><w:r><w:t>Section 1.1</w:t></w:r></w:p>
        <w:p><w:r><w:t>Body 1.1</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Heading1"/><w:outlineLvl w:val="0"/></w:pPr><w:r><w:t>Chapter 2</w:t></w:r></w:p>
        <w:p><w:r><w:t>Body 2</w:t></w:r></w:p>
        "#,
        &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
    );
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let ids = body_para_ids(&session);

    // Promote Heading2 -> Heading1 (outlineLvl 1 -> 0).
    select_para(&mut session, ids[1]);
    let promote_res = session
        .execute_command(CommandRequest::new(cmd("outline.promote"), json!({})))
        .expect("promote Heading2 -> Heading1");
    assert!(promote_res.changed);
    let info = body_paragraphs_info(&session);
    assert_eq!(info[1].1.as_deref(), Some("Heading1"));
    assert_eq!(info[1].2.as_deref(), Some("0"));

    // Undo restores Heading2.
    session
        .execute_command(CommandRequest::new(cmd("edit.undo"), json!({})))
        .expect("undo promote");
    let info = body_paragraphs_info(&session);
    assert_eq!(info[1].1.as_deref(), Some("Heading2"));
    assert_eq!(info[1].2.as_deref(), Some("1"));

    // Demote Heading1 -> Heading2 (outlineLvl 0 -> 1).
    select_para(&mut session, ids[0]);
    session
        .execute_command(CommandRequest::new(cmd("outline.demote"), json!({})))
        .expect("demote Heading1 -> Heading2");
    let info = body_paragraphs_info(&session);
    assert_eq!(info[0].1.as_deref(), Some("Heading2"));
    assert_eq!(info[0].2.as_deref(), Some("1"));

    // Undo back to Heading1.
    session
        .execute_command(CommandRequest::new(cmd("edit.undo"), json!({})))
        .expect("undo demote");

    // Demote to Body on Section 1.1 -> Normal with no outlineLvl.
    select_para(&mut session, ids[1]);
    session
        .execute_command(CommandRequest::new(cmd("outline.demoteToBody"), json!({})))
        .expect("demoteToBody");
    let info = body_paragraphs_info(&session);
    assert_eq!(info[1].1.as_deref(), Some("Normal"));
    assert_eq!(info[1].2, None);

    // Undo restores Section 1.1 as Heading2 so Chapter 1 has subtree [Chapter 1, Section 1.1, Body 1.1].
    session
        .execute_command(CommandRequest::new(cmd("edit.undo"), json!({})))
        .expect("undo demoteToBody");

    // Move Chapter 1 subtree down past Chapter 2 subtree atomically.
    select_para(&mut session, ids[0]);
    assert!(
        !slot_state(&session, "outline.moveUp").enabled,
        "moveUp must be disabled at start of document"
    );
    let move_up_start = session
        .execute_command(CommandRequest::new(cmd("outline.moveUp"), json!({})))
        .expect_err("moveUp at document start must be rejected");
    assert_eq!(
        move_up_start.control_error_code(),
        ControlErrorCode::Rejected
    );

    let down_res = execute_slot(&mut session, "outline.moveDown", None).expect("moveDown subtree");
    assert!(down_res.changed);
    let after_down: Vec<String> = body_paragraphs_info(&session)
        .into_iter()
        .map(|(t, _, _)| t)
        .collect();
    assert_eq!(
        after_down,
        vec![
            "Chapter 2",
            "Body 2",
            "Chapter 1",
            "Section 1.1",
            "Body 1.1"
        ]
    );
    assert_eq!(
        session.ordered_selection().start.paragraph_id,
        ids[0],
        "cursor tracks moved heading"
    );
    assert!(
        !slot_state(&session, "outline.moveDown").enabled,
        "moveDown must be disabled at end of document"
    );
    let move_down_end = session
        .execute_command(CommandRequest::new(cmd("outline.moveDown"), json!({})))
        .expect_err("moveDown at document end must be rejected");
    assert_eq!(
        move_down_end.control_error_code(),
        ControlErrorCode::Rejected
    );

    // Move Chapter 1 subtree back up past Chapter 2.
    let up_res = execute_slot(&mut session, "outline.moveUp", None).expect("moveUp subtree");
    assert!(up_res.changed);
    let after_up: Vec<String> = body_paragraphs_info(&session)
        .into_iter()
        .map(|(t, _, _)| t)
        .collect();
    assert_eq!(
        after_up,
        vec![
            "Chapter 1",
            "Section 1.1",
            "Body 1.1",
            "Chapter 2",
            "Body 2"
        ]
    );

    // Undo and redo restore states cleanly.
    session
        .execute_command(CommandRequest::new(cmd("edit.undo"), json!({})))
        .expect("undo moveUp");
    let undone: Vec<String> = body_paragraphs_info(&session)
        .into_iter()
        .map(|(t, _, _)| t)
        .collect();
    assert_eq!(
        undone,
        vec![
            "Chapter 2",
            "Body 2",
            "Chapter 1",
            "Section 1.1",
            "Body 1.1"
        ]
    );
    session
        .execute_command(CommandRequest::new(cmd("edit.redo"), json!({})))
        .expect("redo moveUp");
    let redone: Vec<String> = body_paragraphs_info(&session)
        .into_iter()
        .map(|(t, _, _)| t)
        .collect();
    assert_eq!(
        redone,
        vec![
            "Chapter 1",
            "Section 1.1",
            "Body 1.1",
            "Chapter 2",
            "Body 2"
        ]
    );

    // ReadOnly document protection rejects all outline mutations.
    let ro_pkg = build_outline_pkg(
        r#"
        <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>H1</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>H2</w:t></w:r></w:p>
        "#,
        &format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="readOnly" w:enforcement="1"/></w:settings>"#
        ),
    );
    let mut ro_session =
        EditorSession::from_package(ro_pkg, None, SessionConfig::default()).expect("ro session");
    let ro_ids = body_para_ids(&ro_session);
    select_para(&mut ro_session, ro_ids[1]);
    for command_name in [
        "outline.promote",
        "outline.demote",
        "outline.demoteToBody",
        "outline.moveUp",
        "outline.moveDown",
    ] {
        let err = ro_session
            .execute_command(CommandRequest::new(cmd(command_name), json!({})))
            .expect_err("ReadOnly must reject outline command");
        assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
    }
}

fn body_child_summary(session: &EditorSession) -> Vec<(&'static str, Option<String>)> {
    let body = session.package().main_part().root.children[0]
        .as_element()
        .expect("body");
    body.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| !e.is_wml("sectPr"))
        .map(|e| {
            if e.kind == NodeKind::Table {
                ("tbl", None)
            } else {
                ("p", Some(project_final_paragraph_text(e)))
            }
        })
        .collect()
}

#[test]
fn outline_move_up_down_handles_tables_and_heading_subtrees_with_tables() {
    let pkg = build_outline_pkg(
        r#"
        <w:p><w:pPr><w:pStyle w:val="Heading1"/><w:outlineLvl w:val="0"/></w:pPr><w:r><w:t>Chapter 1</w:t></w:r></w:p>
        <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Cell 1</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
        <w:p><w:r><w:t>After Table</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Heading1"/><w:outlineLvl w:val="0"/></w:pPr><w:r><w:t>Chapter 2</w:t></w:r></w:p>
        <w:p><w:r><w:t>Body 2</w:t></w:r></w:p>
        "#,
        &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
    );
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let body = session.package().main_part().root.children[0]
        .as_element()
        .expect("body");
    let h1_ch1 = body.children[0].as_element().expect("ch1").id;
    let tbl = body.children[1].as_element().expect("tbl");
    let cell_para_id = tbl.children[1].as_element().expect("tr").children[0]
        .as_element()
        .expect("tc")
        .children[0]
        .as_element()
        .expect("cell para")
        .id;

    // Select cell paragraph inside <w:tbl> and move the table down past "After Table", then back up.
    select_para(&mut session, cell_para_id);
    assert!(slot_state(&session, "outline.moveUp").enabled);
    assert!(slot_state(&session, "outline.moveDown").enabled);

    let tbl_down = execute_slot(&mut session, "outline.moveDown", None).expect("moveDown table");
    assert!(tbl_down.changed);
    assert_eq!(
        body_child_summary(&session),
        vec![
            ("p", Some("Chapter 1".to_owned())),
            ("p", Some("After Table".to_owned())),
            ("tbl", None),
            ("p", Some("Chapter 2".to_owned())),
            ("p", Some("Body 2".to_owned())),
        ]
    );
    assert_eq!(
        session.ordered_selection().start.paragraph_id,
        cell_para_id,
        "caret remains anchored in table cell after moveDown"
    );

    let tbl_up = execute_slot(&mut session, "outline.moveUp", None).expect("moveUp table");
    assert!(tbl_up.changed);
    assert_eq!(
        body_child_summary(&session),
        vec![
            ("p", Some("Chapter 1".to_owned())),
            ("tbl", None),
            ("p", Some("After Table".to_owned())),
            ("p", Some("Chapter 2".to_owned())),
            ("p", Some("Body 2".to_owned())),
        ]
    );

    // Undo / redo table moveUp cleanly.
    session
        .execute_command(CommandRequest::new(cmd("edit.undo"), json!({})))
        .expect("undo moveUp tbl");
    assert_eq!(
        body_child_summary(&session),
        vec![
            ("p", Some("Chapter 1".to_owned())),
            ("p", Some("After Table".to_owned())),
            ("tbl", None),
            ("p", Some("Chapter 2".to_owned())),
            ("p", Some("Body 2".to_owned())),
        ]
    );
    session
        .execute_command(CommandRequest::new(cmd("edit.redo"), json!({})))
        .expect("redo moveUp tbl");
    assert_eq!(
        body_child_summary(&session),
        vec![
            ("p", Some("Chapter 1".to_owned())),
            ("tbl", None),
            ("p", Some("After Table".to_owned())),
            ("p", Some("Chapter 2".to_owned())),
            ("p", Some("Body 2".to_owned())),
        ]
    );

    // Select Chapter 1 heading and move the entire subtree (including <w:tbl>) down past Chapter 2.
    select_para(&mut session, h1_ch1);
    let sub_down =
        execute_slot(&mut session, "outline.moveDown", None).expect("moveDown heading+tbl");
    assert!(sub_down.changed);
    assert_eq!(
        body_child_summary(&session),
        vec![
            ("p", Some("Chapter 2".to_owned())),
            ("p", Some("Body 2".to_owned())),
            ("p", Some("Chapter 1".to_owned())),
            ("tbl", None),
            ("p", Some("After Table".to_owned())),
        ]
    );

    session
        .execute_command(CommandRequest::new(cmd("edit.undo"), json!({})))
        .expect("undo subtree moveDown");
    assert_eq!(
        body_child_summary(&session),
        vec![
            ("p", Some("Chapter 1".to_owned())),
            ("tbl", None),
            ("p", Some("After Table".to_owned())),
            ("p", Some("Chapter 2".to_owned())),
            ("p", Some("Body 2".to_owned())),
        ]
    );
    session
        .execute_command(CommandRequest::new(cmd("edit.redo"), json!({})))
        .expect("redo subtree moveDown");
    assert_eq!(
        body_child_summary(&session),
        vec![
            ("p", Some("Chapter 2".to_owned())),
            ("p", Some("Body 2".to_owned())),
            ("p", Some("Chapter 1".to_owned())),
            ("tbl", None),
            ("p", Some("After Table".to_owned())),
        ]
    );
}
