use super::*;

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
