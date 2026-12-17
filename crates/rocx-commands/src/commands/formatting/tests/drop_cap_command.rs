use super::*;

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

    let paras = super::super::collect_story_paragraphs(session.package().main_part());
    assert_eq!(paras.len(), 2);
    let frame_el =
        super::super::find_element_in_part(session.package().main_part(), paras[0]).unwrap();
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
        super::super::collect_story_paragraphs(session.package().main_part()).len(),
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
    let cascade1 = super::super::build_cascade(&session);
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
    let cascade2 = super::super::build_cascade(&session);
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
    let p0 = super::super::collect_story_paragraphs(session.package().main_part())[0];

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
    let p0 = super::super::collect_story_paragraphs(session.package().main_part())[0];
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
