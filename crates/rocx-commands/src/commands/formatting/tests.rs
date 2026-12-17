use rocx_contracts::CommandId;
use rocx_store::serialize_ooxml_part;
use serde_json::json;

use crate::commands::CommandRequest;
use crate::error::CommandError;
use crate::session::{EditorSession, SessionConfig};
use crate::slots::{execute_slot, slot_state};

fn verify_extended_char_commands(session: &mut EditorSession) {
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.caps").unwrap(),
            json!({ "value": true }),
        ))
        .unwrap();
    assert!(
        session
            .can_execute(&CommandId::new("text.caps").unwrap())
            .active
    );
    assert!(
        !session
            .can_execute(&CommandId::new("text.smallCaps").unwrap())
            .active
    );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.smallCaps").unwrap(),
            json!({ "value": true }),
        ))
        .unwrap();
    assert!(
        !session
            .can_execute(&CommandId::new("text.caps").unwrap())
            .active
    );
    assert!(
        session
            .can_execute(&CommandId::new("text.smallCaps").unwrap())
            .active
    );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.doubleStrike").unwrap(),
            json!({ "value": true }),
        ))
        .unwrap();
    assert!(
        session
            .can_execute(&CommandId::new("text.doubleStrike").unwrap())
            .active
    );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.letterSpacing").unwrap(),
            json!({ "twips": 40 }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.position").unwrap(),
            json!({ "twips": -60 }),
        ))
        .unwrap();
    let xml =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml.contains("<w:smallCaps/>"), "missing smallCaps: {xml}");
    assert!(xml.contains("<w:dstrike/>"), "missing dstrike: {xml}");
    assert!(
        xml.contains(r#"<w:spacing w:val="40"/>"#),
        "missing spacing: {xml}"
    );
    assert!(
        xml.contains(r#"<w:position w:val="-6"/>"#),
        "missing position: {xml}"
    );

    for bad in [31_681, -31_681] {
        let err_ls = session
            .execute_command(CommandRequest::new(
                CommandId::new("text.letterSpacing").unwrap(),
                json!({ "twips": bad }),
            ))
            .expect_err("out-of-range letterSpacing must fail");
        assert!(matches!(err_ls, CommandError::BadRequest(_)));
        let err_pos = session
            .execute_command(CommandRequest::new(
                CommandId::new("text.position").unwrap(),
                json!({ "twips": bad }),
            ))
            .expect_err("out-of-range position must fail");
        assert!(matches!(err_pos, CommandError::BadRequest(_)));
    }
    let err_pt = session
        .execute_command(CommandRequest::new(
            CommandId::new("text.letterSpacing").unwrap(),
            json!({ "pt": 2000.0 }),
        ))
        .expect_err("out-of-range pt must fail");
    assert!(matches!(err_pt, CommandError::BadRequest(_)));
}

fn verify_pagination_roundtrip_and_undo(session: &mut EditorSession) {
    session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.pagination").unwrap(),
            json!({
                "widowControl": false,
                "keepNext": true,
                "keepLines": true,
                "pageBreakBefore": true
            }),
        ))
        .unwrap();
    let xml_pag =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(
        xml_pag.contains(r#"<w:widowControl w:val="0"/>"#),
        "got {xml_pag}"
    );
    assert!(xml_pag.contains("<w:keepNext/>"), "got {xml_pag}");
    assert!(xml_pag.contains("<w:keepLines/>"), "got {xml_pag}");
    assert!(xml_pag.contains("<w:pageBreakBefore/>"), "got {xml_pag}");

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
    let xml_undone =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(!xml_undone.contains("<w:keepNext/>"));
    assert!(!xml_undone.contains("<w:keepLines/>"));
    assert!(!xml_undone.contains("<w:pageBreakBefore/>"));

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.redo").unwrap(),
            json!({}),
        ))
        .unwrap();
    let xml_redone =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml_redone.contains("<w:keepNext/>"));
    assert!(xml_redone.contains("<w:keepLines/>"));
    assert!(xml_redone.contains("<w:pageBreakBefore/>"));

    let err_empty_pag = session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.pagination").unwrap(),
            json!({}),
        ))
        .expect_err("empty pagination must fail");
    assert!(matches!(err_empty_pag, CommandError::BadRequest(_)));
    session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.pagination").unwrap(),
            json!({ "keepNext": false }),
        ))
        .unwrap();
    let xml_partial =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml_partial.contains(r#"<w:keepNext w:val="0"/>"#));
    assert!(xml_partial.contains("<w:keepLines/>"));
}

fn verify_collapsed_pending_extended_props(
    session: &mut EditorSession,
    para_id: rocx_contracts::NodeId,
) {
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.letterSpacing").unwrap(),
            json!({}),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.position").unwrap(),
            json!({}),
        ))
        .unwrap();
    session
        .set_selection(crate::selection::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: session.package().main_part_id().clone(),
                paragraph_id: para_id,
                utf16_offset: 0,
            },
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.caps").unwrap(),
            json!({ "value": true }),
        ))
        .unwrap();
    assert!(
        session
            .can_execute(&CommandId::new("text.caps").unwrap())
            .active
    );
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.smallCaps").unwrap(),
            json!({ "value": true }),
        ))
        .unwrap();
    assert!(
        !session
            .can_execute(&CommandId::new("text.caps").unwrap())
            .active
    );
    assert!(
        session
            .can_execute(&CommandId::new("text.smallCaps").unwrap())
            .active
    );
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.doubleStrike").unwrap(),
            json!({ "value": true }),
        ))
        .unwrap();
    assert!(
        session
            .can_execute(&CommandId::new("text.doubleStrike").unwrap())
            .active
    );
}

fn session_with_style_and_body(styles_inner: &str, body_inner: &str) -> EditorSession {
    let ct = format!(
        r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/></Types>"#,
        rocx_store::OPC_CONTENT_TYPES_NS,
        rocx_store::CONTENT_TYPE_RELS,
        rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
        rocx_store::CONTENT_TYPE_STYLES,
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_OFFICE_DOCUMENT,
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_STYLES,
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{}"><w:body>{body_inner}</w:body></w:document>"#,
        rocx_store::WML_NS,
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{}">{styles_inner}</w:styles>"#,
        rocx_store::WML_NS,
    );
    let bytes = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) =
        rocx_store::OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .unwrap();
    EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap()
}

mod drop_cap_command;
mod list_restart_continue;
mod paragraph_tabs_replaces;
