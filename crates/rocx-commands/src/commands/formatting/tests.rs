use rocx_contracts::CommandId;
use rocx_store::serialize_ooxml_part;
use serde_json::json;

use crate::commands::CommandRequest;
use crate::error::CommandError;
use crate::session::{EditorSession, SessionConfig};
use crate::slots::{execute_slot, slot_state};

#[test]
fn paragraph_tabs_replaces_and_validates_tab_stops() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(slot_state(&session, "format.tabs").enabled);

    let out = session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.tabs").unwrap(),
            json!({
                "stops": [{ "positionTwips": 1440, "alignment": "center", "leader": "dot" }],
                "inForcePositionsTwips": [720]
            }),
        ))
        .unwrap();
    assert!(out.changed);

    let xml =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(
            xml.contains(
                r#"<w:tabs><w:tab w:pos="720" w:val="clear"/><w:tab w:leader="dot" w:pos="1440" w:val="center"/></w:tabs>"#
            ),
            "unexpected tabs xml: {xml}"
        );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
    let xml_undone =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(!xml_undone.contains("<w:tabs"));

    // Supports `num` alignment + `middleDot` leader via format.tabs slot as well.
    execute_slot(
        &mut session,
        "format.tabs",
        Some(json!({
            "stops": [{ "positionTwips": 2160, "alignment": "num", "leader": "middleDot" }]
        })),
    )
    .unwrap();
    let xml_num =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml_num.contains(r#"<w:tab w:leader="middleDot" w:pos="2160" w:val="num"/>"#));

    // Out-of-range twips trigger CommandError::Rejected.
    let err = session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.tabs").unwrap(),
            json!({
                "stops": [{ "positionTwips": 40_000, "alignment": "left" }]
            }),
        ))
        .expect_err("out-of-range twips must reject");
    assert!(matches!(err, CommandError::Rejected(_)), "got {err:?}");

    let err_clear = session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.tabs").unwrap(),
            json!({
                "stops": [],
                "inForcePositionsTwips": [-40_000]
            }),
        ))
        .expect_err("out-of-range inForcePositionsTwips must reject");
    assert!(
        matches!(err_clear, CommandError::Rejected(_)),
        "got {err_clear:?}"
    );
}

#[test]
fn extended_character_and_pagination_commands_roundtrip_and_undo() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Hello" }),
        ))
        .unwrap();
    let part_id = session.package().main_part_id().clone();
    let para_id = super::collect_story_paragraphs(session.package().main_part())[0];
    session
        .set_selection(
            crate::selection::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: para_id,
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id: para_id,
                    utf16_offset: 5,
                },
            )
            .unwrap(),
        )
        .unwrap();

    verify_extended_char_commands(&mut session);
    verify_pagination_roundtrip_and_undo(&mut session);
    verify_collapsed_pending_extended_props(&mut session, para_id);
    rocx_store::validate_package_invariants(session.package()).expect("valid docx invariants");
}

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

#[test]
fn extended_character_and_pagination_track_changes_roundtrip() {
    let mut tracked_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    tracked_session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Tracked" }),
        ))
        .unwrap();
    let t_part_id = tracked_session.package().main_part_id().clone();
    let t_para_id = super::collect_story_paragraphs(tracked_session.package().main_part())[0];
    tracked_session
        .set_selection(
            crate::selection::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: t_part_id.clone(),
                    paragraph_id: t_para_id,
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id: t_part_id,
                    paragraph_id: t_para_id,
                    utf16_offset: 7,
                },
            )
            .unwrap(),
        )
        .unwrap();
    tracked_session
        .execute_command(CommandRequest::new(
            CommandId::new("review.toggleTrackChanges").unwrap(),
            json!({ "enabled": true }),
        ))
        .unwrap();
    for (cmd, params) in [
        ("text.caps", json!({ "value": true })),
        ("text.doubleStrike", json!({ "value": true })),
        ("text.letterSpacing", json!({ "pt": 1.5 })),
        ("text.position", json!({ "pt": 2.5 })),
        (
            "paragraph.pagination",
            json!({ "keepNext": true, "widowControl": false }),
        ),
    ] {
        tracked_session
            .execute_command(CommandRequest::new(CommandId::new(cmd).unwrap(), params))
            .unwrap();
    }
    assert!(
        tracked_session
            .can_execute(&CommandId::new("text.caps").unwrap())
            .active
    );
    assert!(
        tracked_session
            .can_execute(&CommandId::new("text.doubleStrike").unwrap())
            .active
    );
    let tracked_xml =
        String::from_utf8(serialize_ooxml_part(tracked_session.package().main_part()).unwrap())
            .unwrap();
    assert!(tracked_xml.contains("<w:rPrChange"));
    assert!(tracked_xml.contains("<w:pPrChange"));
    rocx_store::validate_package_invariants(tracked_session.package())
        .expect("tracked docx invariants");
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

#[test]
fn extended_character_caps_mutual_exclusivity_under_style_inheritance() {
    let styles = r#"
            <w:style w:type="paragraph" w:styleId="SmallCapsStyle">
                <w:name w:val="SmallCapsStyle"/>
                <w:rPr><w:smallCaps/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="CapsStyle">
                <w:name w:val="CapsStyle"/>
                <w:rPr><w:caps/></w:rPr>
            </w:style>
        "#;
    let body = r#"
            <w:p><w:pPr><w:pStyle w:val="SmallCapsStyle"/></w:pPr><w:r><w:rPr><w:smallCaps/></w:rPr><w:t>Both</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="SmallCapsStyle"/></w:pPr><w:r><w:rPr><w:smallCaps w:val="0"/></w:rPr><w:t>Suppressed</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="CapsStyle"/></w:pPr><w:r><w:rPr><w:caps/></w:rPr><w:t>SymBoth</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="CapsStyle"/></w:pPr><w:r><w:rPr><w:caps w:val="0"/></w:rPr><w:t>SymSuppressed</w:t></w:r></w:p>
        "#;
    let mut session = session_with_style_and_body(styles, body);
    let part_id = session.package().main_part_id().clone();
    let paras = super::collect_story_paragraphs(session.package().main_part());

    // Case 1 & 2: Style sets smallCaps; run has direct <w:smallCaps/> or <w:smallCaps w:val="0"/>.
    for (idx, len) in [(0usize, 4u32), (1usize, 10u32)] {
        session
            .set_selection(
                crate::selection::DocumentSelection::new(
                    rocx_store::StoryScope::Body,
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[idx],
                        utf16_offset: 0,
                    },
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[idx],
                        utf16_offset: len,
                    },
                )
                .unwrap(),
            )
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
                .active,
            "para {idx}: caps should be active"
        );
        assert!(
            !session
                .can_execute(&CommandId::new("text.smallCaps").unwrap())
                .active,
            "para {idx}: smallCaps must be suppressed despite style inheritance"
        );
    }

    // Case 3 & 4 (symmetric): Style sets caps; run has direct <w:caps/> or <w:caps w:val="0"/>.
    for (idx, len) in [(2usize, 7u32), (3usize, 13u32)] {
        session
            .set_selection(
                crate::selection::DocumentSelection::new(
                    rocx_store::StoryScope::Body,
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[idx],
                        utf16_offset: 0,
                    },
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[idx],
                        utf16_offset: len,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.smallCaps").unwrap(),
                json!({ "value": true }),
            ))
            .unwrap();
        assert!(
            session
                .can_execute(&CommandId::new("text.smallCaps").unwrap())
                .active,
            "para {idx}: smallCaps should be active"
        );
        assert!(
            !session
                .can_execute(&CommandId::new("text.caps").unwrap())
                .active,
            "para {idx}: caps must be suppressed despite style inheritance"
        );
    }
}

#[test]
fn style_inherited_run_toggles_preserve_suppression_and_avoid_spurious_zero() {
    let styles = r#"
            <w:style w:type="paragraph" w:styleId="CapsPara">
                <w:name w:val="CapsPara"/>
                <w:rPr><w:caps/></w:rPr>
            </w:style>
            <w:style w:type="character" w:styleId="CharCaps">
                <w:name w:val="CharCaps"/>
                <w:rPr><w:caps/></w:rPr>
            </w:style>
        "#;
    let body = r#"
            <w:p><w:pPr><w:pStyle w:val="CapsPara"/></w:pPr><w:r><w:rPr><w:caps w:val="0"/></w:rPr><w:t>ParaSuppressed</w:t></w:r></w:p>
            <w:p><w:r><w:rPr><w:rStyle w:val="CharCaps"/><w:caps w:val="0"/></w:rPr><w:t>CharSuppressed</w:t></w:r></w:p>
            <w:p><w:r><w:rPr><w:smallCaps/></w:rPr><w:t>DirectSmallA</w:t></w:r></w:p>
            <w:p><w:r><w:rPr><w:smallCaps/></w:rPr><w:t>DirectSmallB</w:t></w:r></w:p>
            <w:p><w:r><w:t>Plain</w:t></w:r></w:p>
        "#;
    let mut session = session_with_style_and_body(styles, body);
    let part_id = session.package().main_part_id().clone();
    let paras = super::collect_story_paragraphs(session.package().main_part());

    // (a1) Paragraph style sets <w:caps/>, run has <w:caps w:val="0"/> -> text.caps { value: false } preserves caps = false.
    session
        .set_selection(
            crate::selection::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[0],
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[0],
                    utf16_offset: 14,
                },
            )
            .unwrap(),
        )
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.caps").unwrap(),
            json!({ "value": false }),
        ))
        .unwrap();
    assert!(
        !session
            .can_execute(&CommandId::new("text.caps").unwrap())
            .active,
        "para 0: caps must stay false after confirming false"
    );

    // (a2) Character style <w:rStyle w:val="CharCaps"/> sets <w:caps/>, run has <w:caps w:val="0"/>.
    session
        .set_selection(
            crate::selection::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[1],
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[1],
                    utf16_offset: 14,
                },
            )
            .unwrap(),
        )
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.caps").unwrap(),
            json!({ "value": false }),
        ))
        .unwrap();
    assert!(
        !session
            .can_execute(&CommandId::new("text.caps").unwrap())
            .active,
        "para 1 ranged: caps must stay false under rStyle"
    );

    // Collapsed caret on the <w:rStyle w:val="CharCaps"/> run with <w:caps w:val="0"/>:
    session
        .set_selection(crate::selection::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: paras[1],
                utf16_offset: 2,
            },
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.caps").unwrap(),
            json!({ "value": false }),
        ))
        .unwrap();
    let pending = session
        .pending_run_props()
        .expect("collapsed caret sets pending_run_props");
    assert!(
        pending
            .iter()
            .any(|p| p.local_name == "caps"
                && p.attributes.get("val").map(String::as_str) == Some("0")),
        "collapsed caret under rStyle must preserve <w:caps w:val=\"0\"/>, got {pending:?}"
    );

    // (b) Direct-only <w:smallCaps/> without style:
    // Toggling text.caps removes <w:smallCaps/> cleanly without emitting <w:smallCaps w:val="0"/>.
    session
        .set_selection(
            crate::selection::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[2],
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[2],
                    utf16_offset: 12,
                },
            )
            .unwrap(),
        )
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.caps").unwrap(),
            json!({}),
        ))
        .unwrap();
    let para2_el = super::find_element_in_part(session.package().main_part(), paras[2]).unwrap();
    let para2_xml = format!("{para2_el:?}");
    assert!(
        !para2_xml.contains("smallCaps"),
        "direct smallCaps must be removed cleanly without w:val=\"0\": {para2_xml}"
    );

    // Toggling text.smallCaps off on direct-only <w:smallCaps/> removes it without emitting w:val="0".
    session
        .set_selection(
            crate::selection::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[3],
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[3],
                    utf16_offset: 12,
                },
            )
            .unwrap(),
        )
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.smallCaps").unwrap(),
            json!({}),
        ))
        .unwrap();
    let para3_el = super::find_element_in_part(session.package().main_part(), paras[3]).unwrap();
    let para3_xml = format!("{para3_el:?}");
    assert!(
        !para3_xml.contains("smallCaps"),
        "toggling off direct smallCaps must remove it cleanly without w:val=\"0\": {para3_xml}"
    );

    // (c) prop_bool_active treats "off" as false, and collapsed caret after style.apply sees CharCaps.
    assert!(!super::prop_bool_active(
        &[rocx_store::OoxmlProperty::val("caps", "off")],
        "caps"
    ));
    session
        .set_selection(crate::selection::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: paras[4],
                utf16_offset: 2,
            },
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("style.apply").unwrap(),
            json!({ "styleId": "CharCaps" }),
        ))
        .unwrap();
    assert!(
        session
            .can_execute(&CommandId::new("text.caps").unwrap())
            .active,
        "collapsed caret after style.apply(CharCaps) must report caps active"
    );
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.caps").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert!(
        !session
            .can_execute(&CommandId::new("text.caps").unwrap())
            .active,
        "toggling text.caps after style.apply(CharCaps) must turn caps off"
    );
}

#[test]
fn section_page_setup_extended_handles_simultaneous_gutter_and_margin_swaps_and_columns() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

    // Start with wide gutter (7200) and normal 1in (1440) margins on 12240pt-wide Letter.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("section.pageSetupExtended").unwrap(),
            json!({ "gutterTwips": 7200 }),
        ))
        .unwrap();

    // Simultaneous gutter decrease (7200 -> 0) + margin widen (1440 -> 5000 each) + columns + mirrorMargins.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("section.pageSetupExtended").unwrap(),
            json!({
                "pageWidthTwips": 12240,
                "pageHeightTwips": 15840,
                "orientation": "portrait",
                "marginTopTwips": 1080,
                "marginRightTwips": 5000,
                "marginBottomTwips": 1080,
                "marginLeftTwips": 5000,
                "gutterTwips": 0,
                "rtlGutter": true,
                "mirrorMargins": true,
                "verticalAlign": "center",
                "columns": {
                    "count": 2,
                    "spaceTwips": 360,
                    "equalWidth": true,
                    "separator": true
                }
            }),
        ))
        .expect("gutter decrease + margin widen must succeed atomically");

    let xml_a =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml_a.contains(r#"w:left="5000""#), "{xml_a}");
    assert!(xml_a.contains(r#"w:right="5000""#), "{xml_a}");
    assert!(xml_a.contains(r#"w:gutter="0""#), "{xml_a}");
    assert!(xml_a.contains(r#"w:num="2""#), "{xml_a}");
    assert!(xml_a.contains(r#"w:sep="1""#), "{xml_a}");

    // Simultaneous gutter increase (0 -> 7200) + margin narrow (5000 -> 1440 each).
    session
        .execute_command(CommandRequest::new(
            CommandId::new("section.pageSetupExtended").unwrap(),
            json!({
                "marginLeftTwips": 1440,
                "marginRightTwips": 1440,
                "gutterTwips": 7200,
                "mirrorMargins": false,
            }),
        ))
        .expect("gutter increase + margin narrow must succeed atomically");

    let xml_b =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml_b.contains(r#"w:left="1440""#), "{xml_b}");
    assert!(xml_b.contains(r#"w:right="1440""#), "{xml_b}");
    assert!(xml_b.contains(r#"w:gutter="7200""#), "{xml_b}");

    // Single undo restores the 5000/5000/0 state + mirrorMargins=true in one step.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
    let xml_undo =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml_undo.contains(r#"w:left="5000""#), "{xml_undo}");
    assert!(xml_undo.contains(r#"w:gutter="0""#), "{xml_undo}");

    // Invalid simultaneous margins + gutter >= page width must fail cleanly without mutating state.
    let err = session
        .execute_command(CommandRequest::new(
            CommandId::new("section.pageSetupExtended").unwrap(),
            json!({
                "marginLeftTwips": 6000,
                "marginRightTwips": 6000,
                "gutterTwips": 1000,
                "mirrorMargins": false,
            }),
        ))
        .expect_err("oversized margins + gutter must fail");
    assert!(matches!(err, CommandError::Rejected(_)));
    let xml_after_err =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(
        xml_after_err.contains(r#"w:left="5000""#),
        "{xml_after_err}"
    );
    assert!(xml_after_err.contains(r#"w:gutter="0""#), "{xml_after_err}");
}

#[test]
fn font_advanced_typography_commands_roundtrip() {
    use rocx_contracts::{
        FontVariationCoord, OpenTypeLigatures, OpenTypeNumForm, OpenTypeNumSpacing,
    };
    use rocx_fonts::FontCapabilities;
    use rocx_store::{
        OoxmlNode, ops::find_element_in_part, read_rpr_opentype, read_rpr_variations,
    };

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Typography" }),
        ))
        .expect("insert text");
    let pid = session.store().body().index().paragraphs()[0];
    session
        .execute_command(CommandRequest::new(
            CommandId::new("doc.setSelection").unwrap(),
            json!({ "nodeId": pid.0, "anchorOffset": 0, "focusOffset": 10 }),
        ))
        .expect("select text");

    // 1) font.capabilities inspects bundled Carlito.
    let cap_out = session
        .execute_command(CommandRequest::new(
            CommandId::new("font.capabilities").unwrap(),
            json!({ "family": "Carlito" }),
        ))
        .expect("font.capabilities succeeds");
    let caps: FontCapabilities =
        serde_json::from_value(cap_out.data).expect("deserialize FontCapabilities");
    assert_eq!(caps.family, "Carlito");
    assert!(caps.open_type_features.iter().any(|f| &f.tag == b"liga"));

    // 2) text.openType sets w14 features, charScalePct, and kerningMinPt.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.openType").unwrap(),
            json!({
                "ligatures": "standardContextual",
                "numForm": "oldStyle",
                "numSpacing": "tabular",
                "contextualAlternates": true,
                "stylisticSets": ["ss01", "ss04"],
                "charScalePct": 120,
                "kerningMinPt": 10.5
            }),
        ))
        .expect("text.openType succeeds");

    // 3) text.fontVariations sets axes and rejects invalid tags/counts.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.fontVariations").unwrap(),
            json!({
                "axes": [
                    { "tag": "wght", "value": 650.0 },
                    { "tag": "wdth", "value": 95.0 }
                ]
            }),
        ))
        .expect("text.fontVariations succeeds");

    let para = find_element_in_part(session.package().main_part(), pid).unwrap();
    let rpr = para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("r"))
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .unwrap();
    let ot = read_rpr_opentype(rpr);
    assert_eq!(ot.ligatures, Some(OpenTypeLigatures::StandardContextual));
    assert_eq!(ot.num_form, OpenTypeNumForm::OldStyle);
    assert_eq!(ot.num_spacing, OpenTypeNumSpacing::Tabular);
    assert_eq!(ot.contextual_alternates, Some(true));
    assert_eq!(ot.stylistic_sets, (1 << 0) | (1 << 3));
    assert_eq!(
        read_rpr_variations(rpr),
        vec![
            FontVariationCoord::new(*b"wght", 650.0).unwrap(),
            FontVariationCoord::new(*b"wdth", 95.0).unwrap(),
        ]
    );

    // Invalid inputs rejected cleanly.
    assert!(
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.openType").unwrap(),
                json!({ "charScalePct": 700 }),
            ))
            .is_err()
    );
    assert!(
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.fontVariations").unwrap(),
                json!({ "axes": [{ "tag": "bad", "value": 400.0 }] }),
            ))
            .is_err()
    );

    // Empty axes clears variable font coordinates.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.fontVariations").unwrap(),
            json!({ "axes": [] }),
        ))
        .expect("clear axes");
    let para_cleared = find_element_in_part(session.package().main_part(), pid).unwrap();
    let rpr_cleared = para_cleared
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("r"))
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .unwrap();
    assert!(read_rpr_variations(rpr_cleared).is_empty());

    // Collapsed caret queues pending OpenType & variable axes onto subsequently typed text.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("doc.setSelection").unwrap(),
            json!({ "nodeId": pid.0, "anchorOffset": 10, "focusOffset": 10 }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.openType").unwrap(),
            json!({ "ligatures": "historical", "charScalePct": 110 }),
        ))
        .expect("collapsed openType");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.fontVariations").unwrap(),
            json!({ "axes": [{ "tag": "wght", "value": 550.0 }] }),
        ))
        .expect("collapsed variations");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Tail" }),
        ))
        .expect("insert text with pending typography");
    let para_tail = find_element_in_part(session.package().main_part(), pid).unwrap();
    let last_rpr = para_tail
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .rfind(|e| e.is_wml("r"))
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .unwrap();
    assert_eq!(
        read_rpr_opentype(last_rpr).ligatures,
        Some(OpenTypeLigatures::Historical)
    );
    assert_eq!(
        read_rpr_variations(last_rpr),
        vec![FontVariationCoord::new(*b"wght", 550.0).unwrap()]
    );

    // Tracked Changes blocks text.openType and text.fontVariations cleanly.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.toggleTrackChanges").unwrap(),
            json!({ "enabled": true }),
        ))
        .expect("enable track changes");
    assert!(
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.openType").unwrap(),
                json!({ "ligatures": "none" }),
            ))
            .is_err()
    );
    assert!(
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.fontVariations").unwrap(),
                json!({ "axes": [] }),
            ))
            .is_err()
    );
}

#[test]
fn drop_cap_command_and_dialog_validate_and_dispatch() {
    use crate::slots::{CLASSIC_MENUS, ClassicMenuItem, RIBBON_TABS, execute_slot, slot_state};
    use rocx_contracts::{DropCapMode, DropCapSpec, ResourceLimits};
    use rocx_store::{OoxmlPackage, WML_NS, read_drop_cap_spec, write_zip_deterministic};

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Drop cap paragraph" }),
        ))
        .unwrap();

    // Slot registered in Ribbon Insert tab & Classic Format menu.
    assert!(slot_state(&session, "insert.dropCap").enabled);
    let in_insert_ribbon = RIBBON_TABS
        .iter()
        .find(|t| t.id == "insert")
        .expect("insert tab")
        .groups
        .iter()
        .any(|g| g.slots.contains(&"insert.dropCap"));
    assert!(
        in_insert_ribbon,
        "insert.dropCap must be in Insert ribbon tab"
    );
    let in_format_classic = CLASSIC_MENUS
        .iter()
        .find(|m| m.id == "format")
        .expect("format classic menu")
        .items
        .iter()
        .any(|it| matches!(it, ClassicMenuItem::Slot("insert.dropCap")));
    assert!(
        in_format_classic,
        "insert.dropCap must be in Classic Format menu"
    );

    // Bounds validation rejects invalid payloads cleanly.
    for bad in [
        json!({}),
        json!({ "mode": "bogus" }),
        json!({ "mode": "dropped", "lines": 0 }),
        json!({ "mode": "dropped", "lines": 11 }),
        json!({ "mode": "dropped", "distancePt": -1.0 }),
        json!({ "mode": "dropped", "distancePt": 73.0 }),
        json!({ "mode": "dropped", "charCount": 0 }),
        json!({ "mode": "dropped", "charCount": 11 }),
        json!({ "mode": "dropped", "fontFamily": "" }),
    ] {
        assert!(
            session
                .execute_command(CommandRequest::new(
                    CommandId::new("paragraph.dropCap").unwrap(),
                    bad.clone(),
                ))
                .is_err(),
            "expected invalid dropCap payload to reject: {bad}"
        );
    }

    // Valid execution via slot & command.
    execute_slot(
        &mut session,
        "insert.dropCap",
        Some(json!({
            "mode": "dropped",
            "lines": 3,
            "distancePt": 7.2,
            "charCount": 1,
            "fontFamily": "Georgia"
        })),
    )
    .expect("execute insert.dropCap slot");

    let paras = super::collect_story_paragraphs(session.package().main_part());
    assert_eq!(paras.len(), 2);
    let frame_el = super::find_element_in_part(session.package().main_part(), paras[0]).unwrap();
    assert_eq!(
        read_drop_cap_spec(frame_el),
        Some(DropCapSpec {
            mode: DropCapMode::Dropped,
            lines: 3,
            distance_twips: 144,
            char_count: 1,
            font_family: Some("Georgia".to_owned()),
        })
    );

    // Remove drop cap via command.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.dropCap").unwrap(),
            json!({ "mode": "none" }),
        ))
        .expect("remove dropCap");
    assert_eq!(
        super::collect_story_paragraphs(session.package().main_part()).len(),
        1
    );

    // Honors read-only protection.
    let ro_doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Locked doc</w:t></w:r></w:p></w:body></w:document>"#
    );
    let ro_settings = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="readOnly" w:enforcement="1"/></w:settings>"#
    );
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
        rocx_store::OPC_CONTENT_TYPES_NS,
        rocx_store::CONTENT_TYPE_RELS,
        rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
        rocx_store::CONTENT_TYPE_SETTINGS
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_OFFICE_DOCUMENT
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="settings.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_SETTINGS
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), ro_doc.as_bytes()),
        ("word/settings.xml".to_owned(), ro_settings.as_bytes()),
    ])
    .unwrap();
    let (ro_pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    let mut ro_session =
        EditorSession::from_package(ro_pkg, None, SessionConfig::default()).unwrap();
    assert!(!slot_state(&ro_session, "insert.dropCap").enabled);
    assert!(
        ro_session
            .execute_command(CommandRequest::new(
                CommandId::new("paragraph.dropCap").unwrap(),
                json!({ "mode": "dropped", "lines": 3, "distancePt": 0.0, "charCount": 1 }),
            ))
            .is_err()
    );
}

#[test]
fn doc_set_paragraph_composer_command_validates_and_respects_protection() {
    use rocx_contracts::{ParagraphComposerMode, ResourceLimits};
    use rocx_store::{OoxmlPackage, WML_NS, read_paragraph_composer, write_zip_deterministic};

    use crate::slots::{CLASSIC_MENUS, ClassicMenuItem, RIBBON_TABS, execute_slot, slot_state};

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    assert_eq!(
        read_paragraph_composer(session.package()),
        ParagraphComposerMode::Greedy
    );
    let init_slot = slot_state(&session, "layout.paragraphComposer");
    assert!(init_slot.enabled);
    assert!(!init_slot.active);

    let in_layout_ribbon = RIBBON_TABS
        .iter()
        .find(|t| t.id == "layout")
        .expect("layout tab")
        .groups
        .iter()
        .any(|g| g.slots.contains(&"layout.paragraphComposer"));
    assert!(
        in_layout_ribbon,
        "layout.paragraphComposer must be in Layout ribbon tab"
    );
    let in_format_menu = CLASSIC_MENUS
        .iter()
        .find(|m| m.id == "format")
        .expect("format menu")
        .items
        .iter()
        .any(|it| matches!(it, ClassicMenuItem::Slot("layout.paragraphComposer")));
    assert!(
        in_format_menu,
        "layout.paragraphComposer must be in Classic Format menu"
    );

    // Invalid tokens reject cleanly.
    for bad in [
        json!({ "mode": "bogus" }),
        json!({ "mode": 123 }),
        json!({ "mode": null }),
        json!({ "mode": "multiLine", "extra": true }),
    ] {
        assert!(
            session
                .execute_command(CommandRequest::new(
                    CommandId::new("doc.setParagraphComposer").unwrap(),
                    bad.clone(),
                ))
                .is_err(),
            "expected invalid payload to reject: {bad}"
        );
    }

    // Command sets MultiLine and toggles back via slot.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("doc.setParagraphComposer").unwrap(),
            json!({ "mode": "multiLine" }),
        ))
        .expect("set multiLine");
    assert_eq!(
        read_paragraph_composer(session.package()),
        ParagraphComposerMode::MultiLine
    );
    assert!(slot_state(&session, "layout.paragraphComposer").active);

    execute_slot(&mut session, "layout.paragraphComposer", None)
        .expect("toggle composer slot to greedy");
    assert_eq!(
        read_paragraph_composer(session.package()),
        ParagraphComposerMode::Greedy
    );
    assert!(!slot_state(&session, "layout.paragraphComposer").active);

    execute_slot(&mut session, "layout.paragraphComposer", None)
        .expect("toggle composer slot back to multiLine");
    assert_eq!(
        read_paragraph_composer(session.package()),
        ParagraphComposerMode::MultiLine
    );
    assert!(slot_state(&session, "layout.paragraphComposer").active);

    // Honors ReadOnly protection.
    let ro_doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:body></w:document>"#
    );
    let ro_settings = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="readOnly" w:enforcement="1"/></w:settings>"#
    );
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
        rocx_store::OPC_CONTENT_TYPES_NS,
        rocx_store::CONTENT_TYPE_RELS,
        rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
        rocx_store::CONTENT_TYPE_SETTINGS
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_OFFICE_DOCUMENT
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="settings.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_SETTINGS
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), ro_doc.as_bytes()),
        ("word/settings.xml".to_owned(), ro_settings.as_bytes()),
    ])
    .unwrap();
    let (ro_pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    let mut ro_session =
        EditorSession::from_package(ro_pkg, None, SessionConfig::default()).unwrap();
    assert!(!slot_state(&ro_session, "layout.paragraphComposer").enabled);
    assert!(
        ro_session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.setParagraphComposer").unwrap(),
                json!({ "mode": "multiLine" }),
            ))
            .is_err()
    );
}

#[test]
fn clear_formatting_clears_opentype_variations_empty_mark_and_pending_state() {
    use rocx_contracts::{FontVariationCoord, OpenTypeFeatureSettings, ResourceLimits};
    use rocx_store::{
        MC_NS, OoxmlNode, OoxmlPackage, ROCX_EXT_NS, W14_NS, WML_NS, ops::find_element_in_part,
        read_rpr_opentype, read_rpr_variations, validate_package_invariants,
        write_zip_deterministic,
    };

    // (a) Non-collapsed selection with w14:* + rocx:fontVars + w:w + w:kern + bold.
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Styled" }),
        ))
        .expect("insert text");
    let pid = session.store().body().index().paragraphs()[0];
    session
        .execute_command(CommandRequest::new(
            CommandId::new("doc.setSelection").unwrap(),
            json!({ "nodeId": pid.0, "anchorOffset": 0, "focusOffset": 6 }),
        ))
        .expect("select text");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.bold").unwrap(),
            json!({ "value": true }),
        ))
        .expect("bold");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.openType").unwrap(),
            json!({
                "ligatures": "standardContextual",
                "numForm": "oldStyle",
                "numSpacing": "tabular",
                "contextualAlternates": true,
                "stylisticSets": ["ss01", "ss04"],
                "charScalePct": 120,
                "kerningMinPt": 10.5
            }),
        ))
        .expect("openType");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.fontVariations").unwrap(),
            json!({ "axes": [{ "tag": "wght", "value": 650.0 }] }),
        ))
        .expect("variations");

    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.clearFormatting").unwrap(),
            json!({}),
        ))
        .expect("clearFormatting on range");

    let para = find_element_in_part(session.package().main_part(), pid).unwrap();
    let run = para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("r"))
        .unwrap();
    let rpr = run
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"));
    assert!(
        rpr.is_none_or(|el| {
            read_rpr_opentype(el) == OpenTypeFeatureSettings::default()
                && read_rpr_variations(el).is_empty()
                && el.children.is_empty()
        }),
        "expected all OpenType, variation, and D8 props cleared, got: {rpr:?}"
    );
    validate_package_invariants(session.package()).expect("valid package after range clear");

    // (b) Collapsed caret resets pending_run_opentype and pending_run_variations.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("doc.setSelection").unwrap(),
            json!({ "nodeId": pid.0, "anchorOffset": 6, "focusOffset": 6 }),
        ))
        .expect("collapse at end");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.openType").unwrap(),
            json!({ "ligatures": "historical" }),
        ))
        .expect("pending openType");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.fontVariations").unwrap(),
            json!({ "axes": [{ "tag": "wght", "value": 550.0 }] }),
        ))
        .expect("pending variations");
    assert!(session.pending_run_opentype().is_some());
    assert_eq!(
        session.pending_run_variations(),
        Some(&[FontVariationCoord::new(*b"wght", 550.0).unwrap()][..])
    );
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.clearFormatting").unwrap(),
            json!({}),
        ))
        .expect("clearFormatting at collapsed caret");
    assert!(session.pending_run_props().is_none());
    assert!(session.pending_run_opentype().is_none());
    assert!(session.pending_run_variations().is_none());

    // (c) Empty paragraph mark with <w:pPr><w:rPr> carrying w14:* and rocx:fontVars.
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:w14="{W14_NS}" xmlns:rocx="{ROCX_EXT_NS}" mc:Ignorable="w14 rocx">
  <w:body>
    <w:p>
      <w:pPr>
        <w:rPr>
          <w:b/>
          <w:w w:val="120"/>
          <w14:ligatures w14:val="standard"/>
          <w14:cntxtAlts w14:val="1"/>
          <rocx:fontVars><rocx:axis tag="wght" val="700"/></rocx:fontVars>
        </w:rPr>
      </w:pPr>
    </w:p>
  </w:body>
</w:document>"#
    );
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/></Types>"#,
        rocx_store::OPC_CONTENT_TYPES_NS,
        rocx_store::CONTENT_TYPE_RELS,
        rocx_store::CONTENT_TYPE_DOCUMENT_MAIN
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_OFFICE_DOCUMENT
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    let mut empty_session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let empty_pid = empty_session.store().body().index().paragraphs()[0];
    empty_session
        .execute_command(CommandRequest::new(
            CommandId::new("text.clearFormatting").unwrap(),
            json!({}),
        ))
        .expect("clearFormatting on empty paragraph mark");
    let empty_para = find_element_in_part(empty_session.package().main_part(), empty_pid).unwrap();
    let mark_rpr = empty_para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))
        .and_then(|ppr| {
            ppr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("rPr"))
        });
    assert!(
        mark_rpr.is_none_or(|el| {
            read_rpr_opentype(el) == OpenTypeFeatureSettings::default()
                && read_rpr_variations(el).is_empty()
                && el.children.is_empty()
        }),
        "expected empty paragraph mark rPr typography cleared, got: {mark_rpr:?}"
    );
    validate_package_invariants(empty_session.package())
        .expect("valid package after empty paragraph mark clear");
}

#[test]
fn line_numbers_paint_and_command_round_trip() {
    use crate::slots::{RIBBON_TABS, execute_slot, slot_descriptor};
    use rocx_contracts::{LineNumberRestart, LineNumberingSpec};
    use rocx_store::{
        OoxmlNode, StoryScope, TransactionOptions, TreeDocOp,
        ops::{find_element_in_part, read_section_line_numbering},
        validate_package_invariants,
    };

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Line numbered paragraph".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

    // Slot registered in Layout -> Page Setup Ribbon group.
    assert!(slot_descriptor("layout.lineNumbers").is_some());
    let layout_tab = RIBBON_TABS.iter().find(|t| t.id == "layout").unwrap();
    let page_setup_grp = layout_tab
        .groups
        .iter()
        .find(|g| g.id == "layout.pageSetup")
        .unwrap();
    assert!(page_setup_grp.slots.contains(&"layout.lineNumbers"));

    // Execute layout.lineNumbers via slot & command across modes.
    assert!(
        execute_slot(
            &mut session,
            "layout.lineNumbers",
            Some(json!("continuous"))
        )
        .unwrap()
        .changed
    );
    assert_eq!(
        read_section_line_numbering(session.package(), Some(p0)),
        Some(LineNumberingSpec {
            count_by: 1,
            start: 1,
            distance_twips: None,
            restart: LineNumberRestart::Continuous,
        })
    );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("layout.lineNumbers").unwrap(),
            json!({
                "mode": "restartSection",
                "start": 5,
                "countBy": 2,
                "distanceTwips": 360
            }),
        ))
        .unwrap();
    assert_eq!(
        read_section_line_numbering(session.package(), Some(p0)),
        Some(LineNumberingSpec {
            count_by: 2,
            start: 5,
            distance_twips: Some(360),
            restart: LineNumberRestart::NewSection,
        })
    );

    // Execute paragraph.suppressLineNumbers true -> false.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.suppressLineNumbers").unwrap(),
            json!({ "suppress": true }),
        ))
        .unwrap();
    let cascade1 = super::build_cascade(&session);
    let p0_el = find_element_in_part(session.package().part(&part_id).unwrap(), p0).unwrap();
    let p0_ppr = p0_el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"));
    assert!(
        cascade1
            .resolve_paragraph(None, p0_ppr.map(std::sync::Arc::as_ref), None)
            .suppress_line_numbers()
    );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.suppressLineNumbers").unwrap(),
            json!({ "suppress": false }),
        ))
        .unwrap();
    let cascade2 = super::build_cascade(&session);
    let p0_el2 = find_element_in_part(session.package().part(&part_id).unwrap(), p0).unwrap();
    let p0_ppr2 = p0_el2
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"));
    assert!(
        !cascade2
            .resolve_paragraph(None, p0_ppr2.map(std::sync::Arc::as_ref), None)
            .suppress_line_numbers()
    );

    // Turn off line numbering via mode="none".
    execute_slot(&mut session, "layout.lineNumbers", Some(json!("none"))).unwrap();
    assert_eq!(
        read_section_line_numbering(session.package(), Some(p0)),
        None
    );
    validate_package_invariants(session.package()).expect("valid package");
}

#[test]
fn suppress_line_numbers_preserves_existing_paragraph_d8_properties() {
    use rocx_store::{OoxmlNode, ops::find_element_in_part, validate_package_invariants};

    let styles = r#"
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
            </w:style>
            <w:style w:type="paragraph" w:styleId="KeepHeading">
                <w:name w:val="KeepHeading"/>
                <w:basedOn w:val="Normal"/>
            </w:style>
        "#;
    let body = r#"
            <w:p>
                <w:pPr>
                    <w:pStyle w:val="KeepHeading"/>
                    <w:keepNext/>
                    <w:spacing w:before="240" w:after="120"/>
                    <w:jc w:val="center"/>
                </w:pPr>
                <w:r><w:t>Formatted paragraph</w:t></w:r>
            </w:p>
        "#;
    let mut session = session_with_style_and_body(styles, body);
    let p0 = super::collect_story_paragraphs(session.package().main_part())[0];

    let assert_props_intact = |sess: &EditorSession| {
        let para = find_element_in_part(sess.package().main_part(), p0).unwrap();
        let ppr = para
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("pPr"))
            .expect("pPr must exist");
        let child_attr = |local: &str, attr: &str| {
            ppr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml(local))
                .and_then(|e| e.wml_attr(attr))
                .map(str::to_owned)
        };
        let has_child = |local: &str| {
            ppr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.is_wml(local))
        };
        assert_eq!(child_attr("pStyle", "val").as_deref(), Some("KeepHeading"));
        assert_eq!(child_attr("jc", "val").as_deref(), Some("center"));
        assert_eq!(child_attr("spacing", "before").as_deref(), Some("240"));
        assert_eq!(child_attr("spacing", "after").as_deref(), Some("120"));
        assert!(has_child("keepNext"), "keepNext must be preserved");
    };

    assert_props_intact(&session);

    session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.suppressLineNumbers").unwrap(),
            json!({ "suppress": true }),
        ))
        .unwrap();
    assert_props_intact(&session);
    assert!(
        session
            .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
            .active
    );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.suppressLineNumbers").unwrap(),
            json!({ "suppress": false }),
        ))
        .unwrap();
    assert_props_intact(&session);
    assert!(
        !session
            .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
            .active
    );
    let xml =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(!xml.contains("suppressLineNumbers"));

    // Undo restores suppression while preserving D8 props; redo clears again.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert_props_intact(&session);
    assert!(
        session
            .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
            .active
    );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.redo").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert_props_intact(&session);
    assert!(
        !session
            .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
            .active
    );
    validate_package_invariants(session.package()).expect("valid package");
}

#[test]
fn suppress_line_numbers_overrides_inherited_style_and_re_suppresses() {
    use rocx_store::validate_package_invariants;

    let styles = r#"
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
            </w:style>
            <w:style w:type="paragraph" w:styleId="NoLineNums">
                <w:name w:val="NoLineNums"/>
                <w:basedOn w:val="Normal"/>
                <w:pPr><w:suppressLineNumbers/></w:pPr>
            </w:style>
        "#;
    let body = r#"
            <w:p>
                <w:pPr>
                    <w:pStyle w:val="NoLineNums"/>
                    <w:jc w:val="right"/>
                </w:pPr>
                <w:r><w:t>Styled line</w:t></w:r>
            </w:p>
            <w:sectPr>
                <w:lnNumType w:countBy="1" w:start="1" w:restart="newPage"/>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
            </w:sectPr>
        "#;
    let mut session = session_with_style_and_body(styles, body);

    // Inherited suppression starts active; layout omits line numbers.
    assert!(
        session
            .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
            .active
    );
    let initial_layout = session.ensure_layout().expect("initial layout");
    assert!(initial_layout.pages[0].line_numbers.is_empty());

    // Un-suppressing emits <w:suppressLineNumbers w:val="0"/> and layout emits line 1.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.suppressLineNumbers").unwrap(),
            json!({ "suppress": false }),
        ))
        .unwrap();
    let xml_unsuppressed =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(
        xml_unsuppressed.contains(r#"<w:suppressLineNumbers w:val="0"/>"#),
        "expected explicit override, got: {xml_unsuppressed}"
    );
    assert!(xml_unsuppressed.contains(r#"<w:pStyle w:val="NoLineNums"/>"#));
    assert!(xml_unsuppressed.contains(r#"<w:jc w:val="right"/>"#));
    assert!(
        !session
            .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
            .active
    );
    let unsuppressed_layout = session.ensure_layout().expect("unsuppressed layout");
    let nums: Vec<u32> = unsuppressed_layout.pages[0]
        .line_numbers
        .iter()
        .map(|n| n.number)
        .collect();
    assert_eq!(nums, vec![1]);

    // Toggling without explicit param re-suppresses and omits line numbers again.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.suppressLineNumbers").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert!(
        session
            .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
            .active
    );
    let re_suppressed_layout = session.ensure_layout().expect("re-suppressed layout");
    assert!(re_suppressed_layout.pages[0].line_numbers.is_empty());
    let xml_resuppressed =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml_resuppressed.contains(r#"<w:pStyle w:val="NoLineNums"/>"#));
    assert!(xml_resuppressed.contains(r#"<w:jc w:val="right"/>"#));
    validate_package_invariants(session.package()).expect("valid package");
}

#[test]
fn suppress_line_numbers_records_ppr_change_under_track_changes() {
    use rocx_store::{
        OoxmlProperty, StoryScope, TransactionOptions, TreeDocOp, validate_package_invariants,
    };

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = super::collect_story_paragraphs(session.package().main_part())[0];
    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Tracked line".to_owned(),
                },
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: p0,
                    properties: vec![
                        OoxmlProperty::val("jc", "center"),
                        OoxmlProperty::flag("keepNext"),
                    ],
                    suppress_line_numbers: None,
                    suppress_auto_hyphens: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .unwrap();

    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.toggleTrackChanges").unwrap(),
            json!({ "enabled": true }),
        ))
        .unwrap();

    session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.suppressLineNumbers").unwrap(),
            json!({ "suppress": true }),
        ))
        .unwrap();
    let xml_tracked =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(
        xml_tracked.contains("<w:pPrChange"),
        "expected <w:pPrChange> under Track Changes, got: {xml_tracked}"
    );
    assert!(xml_tracked.contains("<w:suppressLineNumbers/>"));
    assert!(xml_tracked.contains(r#"<w:jc w:val="center"/>"#));
    assert!(xml_tracked.contains("<w:keepNext/>"));
    assert!(
        session
            .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
            .active
    );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.suppressLineNumbers").unwrap(),
            json!({ "suppress": false }),
        ))
        .unwrap();
    let xml_cleared =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml_cleared.contains("<w:pPrChange"));
    assert!(xml_cleared.contains(r#"<w:jc w:val="center"/>"#));
    assert!(xml_cleared.contains("<w:keepNext/>"));
    assert!(
        !session
            .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
            .active
    );
    let para_after_clear =
        rocx_store::ops::find_element_in_part(session.package().main_part(), p0).unwrap();
    let ppr_after_clear = para_after_clear
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))
        .unwrap();
    assert!(
        !ppr_after_clear
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .any(|e| e.is_wml("suppressLineNumbers"))
    );
    assert!(
        ppr_after_clear
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .any(|e| e.is_wml("pPrChange"))
    );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert!(
        session
            .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
            .active
    );
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.redo").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert!(
        !session
            .can_execute(&CommandId::new("paragraph.suppressLineNumbers").unwrap())
            .active
    );
    validate_package_invariants(session.package()).expect("valid package");
}

#[test]
fn list_restart_and_continue_enablement_transitions() {
    use rocx_layout::CaretPosition;
    use rocx_store::{
        DocumentProtectionEdit, LifecycleOp, MultilevelListSpec, StoryScope, TransactionOptions,
    };

    use crate::DocumentSelection;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let restart_cmd = CommandId::new("list.restartNumbering").unwrap();
    let continue_cmd = CommandId::new("list.continueNumbering").unwrap();

    // Plain paragraph: both restart and continue are disabled.
    assert!(!session.can_execute(&restart_cmd).enabled);
    assert!(!session.can_execute(&continue_cmd).enabled);

    // Insert 3 paragraphs: p0 (list), p1 (break), p2 (list).
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Item 1" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.splitParagraph").unwrap(),
            json!({}),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Break" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.splitParagraph").unwrap(),
            json!({}),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Item 2" }),
        ))
        .unwrap();

    let p0 = session.store().body().index().paragraphs()[0];
    let p1 = session.store().body().index().paragraphs()[1];
    let p2 = session.store().body().index().paragraphs()[2];
    let part_id = session.package().main_part_id().clone();

    // Apply multilevel list to p0 and p2 via lifecycle op so p0 is first and p2 has preceding p0.
    session
        .apply_lifecycle_op(
            &LifecycleOp::DefineMultilevelList {
                spec: MultilevelListSpec::preset("decimalOutline").unwrap(),
                apply_to_paragraphs: vec![p0, p2],
                initial_level: 0,
            },
            TransactionOptions::interactive(),
        )
        .unwrap();

    // Caret on p0: restart enabled, continue disabled (no preceding matching list).
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 0,
            },
        ))
        .unwrap();
    assert!(session.can_execute(&restart_cmd).enabled);
    assert!(!session.can_execute(&continue_cmd).enabled);

    // Caret on p1 (non-list break): both disabled.
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p1,
                utf16_offset: 0,
            },
        ))
        .unwrap();
    assert!(!session.can_execute(&restart_cmd).enabled);
    assert!(!session.can_execute(&continue_cmd).enabled);

    // Caret on p2: both restart and continue enabled (p0 precedes p2 with same abstractNumId).
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p2,
                utf16_offset: 0,
            },
        ))
        .unwrap();
    assert!(session.can_execute(&restart_cmd).enabled);
    assert!(session.can_execute(&continue_cmd).enabled);

    // Read-only protection disables both.
    session
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::ReadOnly,
                enforced: true,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert!(!session.can_execute(&restart_cmd).enabled);
    assert!(!session.can_execute(&continue_cmd).enabled);
}

#[test]
fn m19_paragraph_suppress_auto_hyphens_and_format_round_trip() {
    use rocx_store::{StoreRejection, validate_package_invariants};

    let styles = r#"
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
            </w:style>
            <w:style w:type="paragraph" w:styleId="HyphenOff">
                <w:name w:val="HyphenOff"/>
                <w:basedOn w:val="Normal"/>
                <w:pPr><w:suppressAutoHyphens/></w:pPr>
            </w:style>
        "#;
    let body = r#"
            <w:p>
                <w:pPr><w:pStyle w:val="HyphenOff"/></w:pPr>
                <w:r><w:t>Antidisestablishmentarianism</w:t></w:r>
            </w:p>
            <w:sectPr/>
        "#;
    let mut session = session_with_style_and_body(styles, body);

    let sup_cmd = CommandId::new("paragraph.suppressAutoHyphens").unwrap();
    assert!(session.can_execute(&sup_cmd).active);

    // Parameterless toggle turns inherited suppressAutoHyphens off (<w:suppressAutoHyphens w:val="0"/>).
    session
        .execute_command(CommandRequest::new(sup_cmd.clone(), json!({})))
        .expect("toggle off");
    assert!(!session.can_execute(&sup_cmd).active);
    let xml_off =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml_off.contains(r#"<w:suppressAutoHyphens w:val="0"/>"#));

    // Undo / redo round-trip.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert!(session.can_execute(&sup_cmd).active);
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.redo").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert!(!session.can_execute(&sup_cmd).active);

    // paragraph.format applies alignment, pagination flags, contextualSpacing, suppressLineNumbers, and suppressAutoHyphens together.
    let fmt_cmd = CommandId::new("paragraph.format").unwrap();
    assert!(
        session
            .execute_command(CommandRequest::new(fmt_cmd.clone(), json!({})))
            .is_err()
    );
    assert!(
        session
            .execute_command(CommandRequest::new(
                fmt_cmd.clone(),
                json!({ "align": "diagonal" })
            ))
            .is_err()
    );
    session
        .execute_command(CommandRequest::new(
            fmt_cmd.clone(),
            json!({
                "align": "justify",
                "widowControl": true,
                "keepNext": true,
                "keepLines": true,
                "pageBreakBefore": false,
                "contextualSpacing": true,
                "suppressLineNumbers": true,
                "suppressAutoHyphens": true
            }),
        ))
        .expect("paragraph.format");
    let xml_fmt =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml_fmt.contains(r#"<w:jc w:val="both"/>"#));
    assert!(xml_fmt.contains("<w:keepNext/>"));
    assert!(xml_fmt.contains("<w:suppressLineNumbers/>"));
    assert!(xml_fmt.contains("<w:suppressAutoHyphens/>"));

    // Track Changes cleanly rejects suppressAutoHyphens rather than silently dropping it.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.toggleTrackChanges").unwrap(),
            json!({ "enabled": true }),
        ))
        .unwrap();
    assert!(!session.can_execute(&sup_cmd).enabled);
    assert_eq!(
        session.can_execute(&sup_cmd).reason_key,
        Some("disabledReason.trackedOnly")
    );
    assert!(matches!(
        session.execute_command(CommandRequest::new(sup_cmd, json!({ "suppress": false }))),
        Err(CommandError::Rejected(
            StoreRejection::TrackedChangesUnsupported
        ))
    ));
    assert!(matches!(
        session.execute_command(CommandRequest::new(
            fmt_cmd,
            json!({ "suppressAutoHyphens": false })
        )),
        Err(CommandError::Rejected(
            StoreRejection::TrackedChangesUnsupported
        ))
    ));

    validate_package_invariants(session.package()).expect("valid package");
}

#[test]
fn paragraph_format_sets_outline_level_and_bidi() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let fmt_cmd = CommandId::new("paragraph.format").unwrap();
    session
        .execute_command(CommandRequest::new(
            fmt_cmd.clone(),
            json!({ "outlineLevel": 2, "bidi": true }),
        ))
        .expect("set outlineLevel and bidi");
    let xml =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml.contains(r#"<w:outlineLvl w:val="2"/>"#));
    assert!(xml.contains("<w:bidi/>"));

    // Passing 9 or null clears outlineLvl cleanly.
    session
        .execute_command(CommandRequest::new(
            fmt_cmd,
            json!({ "outlineLevel": 9, "bidi": false }),
        ))
        .expect("clear outlineLevel and bidi");
    let cleared_xml =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(!cleared_xml.contains("outlineLvl"));
    assert!(cleared_xml.contains(r#"<w:bidi w:val="0"/>"#));
}

#[test]
fn format_emphasis_mark_and_ruby_commands_with_undo() {
    use rocx_store::validate_package_invariants;
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let part_id = session.package().main_part_id().clone();
    let pid = session.selection().focus().paragraph_id;
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "東京タワー" }),
        ))
        .expect("insert base text");
    session
        .set_selection(
            crate::selection::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: pid,
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: pid,
                    utf16_offset: 2,
                },
            )
            .unwrap(),
        )
        .expect("select 東京");

    let em_cmd = CommandId::new("format.emphasisMark").unwrap();
    session
        .execute_command(CommandRequest::new(
            em_cmd.clone(),
            json!({ "mark": "dot" }),
        ))
        .expect("set dot emphasisMark");
    let xml_em =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml_em.contains(r#"<w:em w:val="dot"/>"#));

    assert!(
        session
            .execute_command(CommandRequest::new(
                em_cmd.clone(),
                json!({ "mark": "bogus" })
            ))
            .is_err()
    );

    let ruby_cmd = CommandId::new("format.ruby").unwrap();
    session
        .execute_command(CommandRequest::new(
            ruby_cmd.clone(),
            json!({
                "rubyText": "とうきょう",
                "align": "distributeSpace",
                "hps": 10,
                "hpsRaise": 18,
                "hpsBaseText": 20,
                "lid": "ja-JP"
            }),
        ))
        .expect("insert ruby from selection");
    let xml_ruby =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml_ruby.contains("<w:ruby>"));
    assert!(xml_ruby.contains("とうきょう"));
    assert!(xml_ruby.contains("東京"));

    // Collapse caret onto ruby atom (offset 0) -> update then remove without passing explicit rubyNodeId!
    session
        .set_selection(crate::selection::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id,
                paragraph_id: pid,
                utf16_offset: 0,
            },
        ))
        .expect("caret at ruby");
    session
        .execute_command(CommandRequest::new(
            ruby_cmd.clone(),
            json!({
                "action": "update",
                "rubyText": "トウキョウ",
                "align": "center"
            }),
        ))
        .expect("update ruby at caret");
    let xml_updated =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml_updated.contains("トウキョウ"));
    assert!(xml_updated.contains(r#"<w:rubyAlign w:val="center"/>"#));

    session
        .execute_command(CommandRequest::new(
            ruby_cmd.clone(),
            json!({ "action": "remove" }),
        ))
        .expect("remove ruby at caret");
    let xml_removed =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(!xml_removed.contains("<w:ruby>"));
    assert!(xml_removed.contains("東京"));

    // Undo remove restores ruby.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .expect("undo remove");
    let xml_undone =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml_undone.contains("<w:ruby>"));

    // Collapsed emphasis mark queues pending run props for next typed text.
    session
        .execute_command(CommandRequest::new(em_cmd, json!({ "mark": "circle" })))
        .expect("pending circle");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Z" }),
        ))
        .expect("insert Z with pending em");
    let xml_pending =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml_pending.contains(r#"<w:em w:val="circle"/>"#));

    // Invalid ruby parameters reject cleanly.
    assert!(
        session
            .execute_command(CommandRequest::new(
                ruby_cmd,
                json!({ "rubyText": "x", "align": "badAlign" }),
            ))
            .is_err()
    );
    validate_package_invariants(session.package()).expect("valid package");
}

#[test]
fn formatting_utf16_offsets_and_ruby_lookup_handle_unit_atoms_after_ruby() {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, WML_NS, validate_package_invariants,
        write_zip_deterministic,
    };
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:r><w:t>A</w:t><w:softHyphen/><w:footnoteReference w:id="1"/></w:r>
                        <w:r>
                            <w:ruby>
                                <w:rubyPr><w:rubyAlign w:val="center"/><w:hps w:val="10"/><w:hpsRaise w:val="18"/><w:hpsBaseText w:val="20"/><w:lid w:val="ja-JP"/></w:rubyPr>
                                <w:rt><w:r><w:t>かん</w:t></w:r></w:rt>
                                <w:rubyBase><w:r><w:t>漢</w:t></w:r></w:rubyBase>
                            </w:ruby>
                        </w:r>
                        <w:r><w:t>Tail</w:t></w:r>
                    </w:p>
                    <w:sectPr/>
                </w:body>
            </w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), rels.as_bytes()),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let pid = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part().part_id.clone();

    // Offsets: 0='A', 1=softHyphen, 2=footnoteReference, 3=ruby, 4..8="Tail".
    session
        .set_selection(
            crate::selection::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: pid,
                    utf16_offset: 4,
                },
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: pid,
                    utf16_offset: 8,
                },
            )
            .unwrap(),
        )
        .expect("select Tail after ruby");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.bold").unwrap(),
            json!({ "value": true }),
        ))
        .expect("bold Tail");
    let bold_xml =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert_eq!(bold_xml.matches("<w:b/>").count(), 1);
    assert!(bold_xml.contains("<w:b/></w:rPr><w:t>Tail</w:t>"));

    // Caret at offset 3 (preceded by softHyphen and footnoteReference) resolves ruby cleanly.
    session
        .set_selection(crate::selection::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id,
                paragraph_id: pid,
                utf16_offset: 3,
            },
        ))
        .expect("caret at ruby after softHyphen and footnoteReference");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("format.ruby").unwrap(),
            json!({ "action": "update", "rubyText": "カン" }),
        ))
        .expect("update ruby after softHyphen and footnoteReference");
    let updated_xml =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(updated_xml.contains("カン"));
    validate_package_invariants(session.package()).expect("valid package");
}
