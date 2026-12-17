use super::*;

#[test]
fn paste_special_dialog_builds_expected_paste_mode_commands() {
    use super::super::{PasteSpecialDialogState, PasteSpecialMode};
    use crate::chrome_router::dialog_for_slot;
    use crate::state::ActiveDialog;

    assert!(std::mem::size_of::<ActiveDialog>() <= 2);
    assert_ne!(ActiveDialog::PasteSpecial, ActiveDialog::OdtSaveLossPrompt);
    assert_eq!(
        dialog_for_slot("edit.pasteSpecial"),
        Some(ActiveDialog::PasteSpecial)
    );

    let mut dlg = PasteSpecialDialogState::default();
    assert_eq!(dlg.mode, PasteSpecialMode::MergeFormatting);

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    for (mode, expected_wire) in [
        (PasteSpecialMode::KeepSource, "keepSource"),
        (PasteSpecialMode::MergeFormatting, "mergeFormatting"),
        (PasteSpecialMode::PlainText, "plainText"),
    ] {
        dlg.mode = mode;
        let mut cmd = dlg.to_command().expect("valid paste special command");
        assert_eq!(cmd.command.as_str(), "edit.paste");
        assert_eq!(cmd.params["mode"], json!(expected_wire));
        assert!(
            !super::super::super::dialog_title_for_kind(
                &ActiveDialog::PasteSpecial,
                catalog(Locale::En)
            )
            .is_empty()
        );

        // Verify the emitted mode executes cleanly in EditorSession.
        cmd.params["plainText"] = json!("Sample");
        let out = session
            .execute_command(cmd)
            .expect("paste command executes");
        assert!(out.changed);
    }
}

#[test]
fn paste_special_dialog_state_from_saved_preselects_last_or_default_and_use_as_default() {
    use super::super::{PasteSpecialDialogState, PasteSpecialMode};
    use crate::profile::DefaultPasteMode;

    let fresh =
        PasteSpecialDialogState::from_saved(DefaultPasteMode::KeepSourceFormatting, None, false);
    assert_eq!(fresh.mode, PasteSpecialMode::KeepSource);
    assert!(!fresh.use_as_default);
    assert_eq!(fresh.validation_error, None);

    let from_def = PasteSpecialDialogState::from_default(DefaultPasteMode::KeepTextOnly);
    assert_eq!(from_def.mode, PasteSpecialMode::PlainText);
    assert!(!from_def.use_as_default);

    let last_only = PasteSpecialDialogState::from_saved(
        DefaultPasteMode::KeepSourceFormatting,
        Some(DefaultPasteMode::KeepTextOnly),
        false,
    );
    assert_eq!(last_only.mode, PasteSpecialMode::PlainText);
    assert!(!last_only.use_as_default);

    let custom_default = PasteSpecialDialogState::from_saved(
        DefaultPasteMode::MergeFormatting,
        Some(DefaultPasteMode::MergeFormatting),
        true,
    );
    assert_eq!(custom_default.mode, PasteSpecialMode::MergeFormatting);
    assert!(custom_default.use_as_default);

    let fallback_with_flag =
        PasteSpecialDialogState::from_saved(DefaultPasteMode::MergeFormatting, None, true);
    assert_eq!(fallback_with_flag.mode, PasteSpecialMode::MergeFormatting);
    assert!(fallback_with_flag.use_as_default);
}

#[test]
fn font_and_paragraph_dialog_states_read_and_emit_extended_properties() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);

    let mut font = FontDialogState::from_session(&session);
    assert!(!font.all_caps);
    assert!(!font.small_caps);
    assert!(!font.double_strike);
    assert_eq!(font.letter_spacing_text, "0 pt");
    assert_eq!(font.position_text, "0 pt");

    // Setting both caps and small_caps keeps them mutually exclusive.
    font.all_caps = true;
    font.small_caps = true;
    font.double_strike = true;
    font.letter_spacing_text = "1.5 pt + 0.5 pt".to_owned();
    font.position_text = "-3 pt".to_owned();
    let font_cmds = font.validate_and_commands(cat).expect("valid font cmds");
    assert_font_cmd(&font_cmds, "text.doubleStrike", "value", json!(true));
    assert_font_cmd(&font_cmds, "text.caps", "value", json!(true));
    assert_font_cmd(&font_cmds, "text.smallCaps", "value", json!(false));
    assert_font_cmd(&font_cmds, "text.letterSpacing", "twips", json!(40));
    assert_font_cmd(&font_cmds, "text.position", "twips", json!(-60));

    for req in font_cmds {
        session.execute_command(req).expect("apply font command");
    }
    let reloaded_font = FontDialogState::from_session(&session);
    assert!(reloaded_font.all_caps);
    assert!(!reloaded_font.small_caps);
    assert!(reloaded_font.double_strike);
    assert_eq!(reloaded_font.letter_spacing_text, "2 pt");
    assert_eq!(reloaded_font.position_text, "-3 pt");

    let mut bad_font = font.clone();
    bad_font.letter_spacing_text = "2000 pt".to_owned();
    assert!(bad_font.validate_and_commands(cat).is_err());
    let mut bad_pos = font;
    bad_pos.position_text = "-2000 pt".to_owned();
    assert!(bad_pos.validate_and_commands(cat).is_err());

    verify_paragraph_pagination_dialog_state(&mut session, cat);
}

#[test]
fn font_dialog_units_blur_and_fourteen_locale_labels_resolve() {
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);
    let mut unit_font = FontDialogState::from_session(&session);
    unit_font.letter_spacing_text = "1 mm".to_owned();
    unit_font.position_text = "0.5 cm".to_owned();
    let unit_cmds = unit_font
        .validate_and_commands(cat)
        .expect("metric unit cmds");
    assert_font_cmd(&unit_cmds, "text.letterSpacing", "twips", json!(57));
    assert_font_cmd(&unit_cmds, "text.position", "twips", json!(283));

    let mut host = super::super::super::DialogHost::default();
    host.font.letter_spacing_text = "1.5 + 0.5".to_owned();
    host.font.position_text = "-2.5 pt".to_owned();
    assert_eq!(
        super::super::super::normalize_host_field_on_blur(&mut host, "font.letter_spacing")
            .map(|(v, _)| v),
        Some("2 pt".to_owned())
    );
    assert_eq!(
        super::super::super::normalize_host_field_on_blur(&mut host, "font.position")
            .map(|(v, _)| v),
        Some("-2.5 pt".to_owned())
    );

    for locale in Locale::ALL {
        let loc_cat = catalog(locale);
        for key in [
            "dialogs.font.allCaps",
            "dialogs.font.smallCaps",
            "dialogs.font.doubleStrike",
            "dialogs.font.letterSpacing",
            "dialogs.font.position",
            "dialogs.paragraph.pagination",
            "dialogs.paragraph.widowControl",
            "dialogs.paragraph.keepNext",
            "dialogs.paragraph.keepLines",
            "dialogs.paragraph.pageBreakBefore",
        ] {
            let translated = loc_cat.translate(key);
            assert!(
                !translated.is_empty() && !translated.starts_with("??"),
                "missing translation for `{key}` in {locale:?}"
            );
        }
    }
}

#[test]
fn page_setup_borders_and_picture_watermark_dialog_states() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);
    assert_eq!(
        crate::chrome_router::dialog_for_slot("design.pageBorders"),
        Some(crate::state::ActiveDialog::PageBorders)
    );
    assert_extended_page_setup_dialog_state(&mut session, cat);
    assert_page_borders_dialog_state(&mut session, cat);

    let wm = WatermarkDialogState {
        kind: "picture".to_owned(),
        picture_path: "/tmp/logo.png".to_owned(),
        picture_scale_pct: "150%".to_owned(),
        picture_washout: false,
        ..WatermarkDialogState::default()
    };
    let wm_cmd = wm.to_command(cat).expect("valid picture watermark cmd");
    assert_eq!(wm_cmd.command.as_str(), "insert.watermark");
    assert_eq!(wm_cmd.params["spec"], json!("picture"));
    assert_eq!(wm_cmd.params["path"], json!("/tmp/logo.png"));
    assert_eq!(wm_cmd.params["washout"], json!(false));
    assert_eq!(wm_cmd.params["scalePct"], json!(150));

    let bad_wm = WatermarkDialogState {
        kind: "picture".to_owned(),
        picture_path: String::new(),
        ..WatermarkDialogState::default()
    };
    assert!(bad_wm.to_command(cat).is_err());
}

#[test]
fn font_advanced_typography_commands_and_dialog_roundtrip() {
    use rocx_contracts::{
        FontVariationCoord, OpenTypeLigatures, OpenTypeNumForm, OpenTypeNumSpacing,
    };

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Advanced" }),
        ))
        .unwrap();
    let pid = session.store().body().index().paragraphs()[0];
    session
        .execute_command(CommandRequest::new(
            CommandId::new("doc.setSelection").unwrap(),
            json!({ "nodeId": pid.0, "anchorOffset": 0, "focusOffset": 8 }),
        ))
        .unwrap();

    let mut st = FontDialogState::from_session(&session);
    st.active_tab = super::super::FontDialogTab::AdvancedTypography;
    st.char_scale_pct_text = "135%".to_owned();
    st.kerning_min_pt_text = "14 pt".to_owned();
    st.ligatures = Some(OpenTypeLigatures::All);
    st.num_form = OpenTypeNumForm::OldStyle;
    st.num_spacing = OpenTypeNumSpacing::Tabular;
    st.contextual_alternates = Some(true);
    st.stylistic_sets = (1 << 0) | (1 << 4);
    st.variation_values = vec![FontVariationCoord::new(*b"wght", 700.0).unwrap()];

    let cmds = st.validate_and_commands(cat).expect("valid font commands");
    for req in cmds {
        session.execute_command(req).expect("apply font command");
    }

    let reloaded = FontDialogState::from_session(&session);
    assert_eq!(reloaded.char_scale_pct_text, "135%");
    assert_eq!(reloaded.kerning_min_pt_text, "14 pt");
    assert_eq!(reloaded.ligatures, Some(OpenTypeLigatures::All));
    assert_eq!(reloaded.num_form, OpenTypeNumForm::OldStyle);
    assert_eq!(reloaded.num_spacing, OpenTypeNumSpacing::Tabular);
    assert_eq!(reloaded.contextual_alternates, Some(true));
    assert_eq!(reloaded.stylistic_sets, (1 << 0) | (1 << 4));
    assert_eq!(
        reloaded.variation_values,
        vec![FontVariationCoord::new(*b"wght", 700.0).unwrap()]
    );

    // Verify tri-state contextual_alternates transitions: Some(true) -> Some(false) -> None -> Some(true).
    for state_val in [Some(false), None, Some(true)] {
        let mut st_tri = FontDialogState::from_session(&session);
        st_tri.contextual_alternates = state_val;
        let tri_cmds = st_tri.validate_and_commands(cat).expect("tri-state cmds");
        let ot_cmd = tri_cmds
            .iter()
            .find(|c| c.command.as_str() == "text.openType")
            .expect("text.openType emitted on contextual_alternates transition");
        match state_val {
            Some(val) => assert_eq!(ot_cmd.params["contextualAlternates"], json!(val)),
            None => assert!(ot_cmd.params["contextualAlternates"].is_null()),
        }
        for req in tri_cmds {
            session
                .execute_command(req)
                .expect("apply tri-state command");
        }
        assert_eq!(
            FontDialogState::from_session(&session).contextual_alternates,
            state_val
        );
    }

    let mut bad_scale = st.clone();
    bad_scale.char_scale_pct_text = "750%".to_owned();
    assert!(bad_scale.validate_and_commands(cat).is_err());

    let mut bad_kern = st.clone();
    bad_kern.kerning_min_pt_text = "2000 pt".to_owned();
    assert!(bad_kern.validate_and_commands(cat).is_err());

    let mut cap_check = st;
    cap_check.family = "Carlito".to_owned();
    cap_check.refresh_capabilities(&mut session);
    assert!(
        cap_check
            .capabilities
            .as_ref()
            .is_some_and(|c| c.open_type_features.iter().any(|f| &f.tag == b"liga"))
    );

    // Collapsed caret shows pending OpenType & axis overrides live in caret formatting.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("doc.setSelection").unwrap(),
            json!({ "nodeId": pid.0, "anchorOffset": 8, "focusOffset": 8 }),
        ))
        .unwrap();
    let mut collapsed_st = FontDialogState::from_session(&session);
    collapsed_st.ligatures = Some(OpenTypeLigatures::Historical);
    collapsed_st.variation_values = vec![FontVariationCoord::new(*b"wght", 525.0).unwrap()];
    for req in collapsed_st
        .validate_and_commands(cat)
        .expect("collapsed cmds")
    {
        session.execute_command(req).expect("apply collapsed");
    }
    let reloaded_collapsed = FontDialogState::from_session(&session);
    assert_eq!(
        reloaded_collapsed.ligatures,
        Some(OpenTypeLigatures::Historical)
    );
    assert_eq!(
        reloaded_collapsed.variation_values,
        vec![FontVariationCoord::new(*b"wght", 525.0).unwrap()]
    );
}

#[test]
fn collapsed_pending_opentype_preserves_style_inherited_features() {
    use crate::ui::status_bar::resolve_caret_formatting;
    use rocx_commands::SessionConfig;
    use rocx_contracts::{OpenTypeLigatures, OpenTypeNumSpacing, ResourceLimits};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_STYLES, OoxmlPackage, W14_NS, WML_NS,
        WarningCollector, build_ooxml_part, ensure_part, read_xml_bounded, styles_part_id,
    };

    let mut pkg = OoxmlPackage::new_blank();
    let mut w = WarningCollector::new(32);
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}">
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
    <w:name w:val="Normal"/>
    <w:rPr><w14:ligatures w14:val="standard"/></w:rPr>
  </w:style>
</w:styles>"#
    );
    let styles_tree =
        read_xml_bounded(styles_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("styles xml");
    let styles_id = styles_part_id(&pkg).expect("styles part id");
    let styles_part = build_ooxml_part(styles_id, CONTENT_TYPE_STYLES, &styles_tree, &mut w)
        .expect("styles part");
    ensure_part(&mut pkg, styles_part).expect("ensure styles part");

    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Sample</w:t></w:r></w:p></w:body></w:document>"#
    );
    let doc_tree = read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("doc xml");
    let main_id = pkg.main_part_id().clone();
    let main_part = build_ooxml_part(main_id, CONTENT_TYPE_DOCUMENT_MAIN, &doc_tree, &mut w)
        .expect("main part");
    ensure_part(&mut pkg, main_part).expect("ensure main part");

    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let pid = session.store().body().index().paragraphs()[0];
    session
        .execute_command(CommandRequest::new(
            CommandId::new("doc.setSelection").unwrap(),
            json!({ "nodeId": pid.0, "anchorOffset": 3, "focusOffset": 3 }),
        ))
        .expect("collapsed caret");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.openType").unwrap(),
            json!({ "numSpacing": "tabular" }),
        ))
        .expect("set pending numSpacing");

    let caret_fmt = resolve_caret_formatting(&session);
    let caret_ot = caret_fmt.run_style.opentype();
    assert_eq!(caret_ot.ligatures, Some(OpenTypeLigatures::Standard));
    assert_eq!(caret_ot.num_spacing, OpenTypeNumSpacing::Tabular);

    let dialog_state = FontDialogState::from_session(&session);
    assert_eq!(dialog_state.ligatures, Some(OpenTypeLigatures::Standard));
    assert_eq!(dialog_state.num_spacing, OpenTypeNumSpacing::Tabular);

    // Typing at that collapsed caret commits the pending override while retaining style ligatures.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "X" }),
        ))
        .expect("insert text");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("doc.setSelection").unwrap(),
            json!({ "nodeId": pid.0, "anchorOffset": 4, "focusOffset": 3 }),
        ))
        .expect("select typed run");
    let after_typing = FontDialogState::from_session(&session);
    assert_eq!(after_typing.ligatures, Some(OpenTypeLigatures::Standard));
    assert_eq!(after_typing.num_spacing, OpenTypeNumSpacing::Tabular);
}

#[test]
fn drop_cap_command_and_dialog_validate_and_dispatch() {
    use crate::chrome_router::dialog_for_slot;
    use crate::state::ActiveDialog;
    use crate::ui::slot_widgets::slot_icon;
    use gpui_kit::assets::IconName;
    use rocx_contracts::DropCapMode;

    assert_eq!(
        dialog_for_slot("insert.dropCap"),
        Some(ActiveDialog::DropCap)
    );
    assert_ne!(slot_icon("insert.dropCap"), IconName::SlidersHorizontal);

    let cat = catalog(Locale::En);
    let st = DropCapDialogState {
        mode: DropCapMode::Dropped,
        font_family: "Georgia".to_owned(),
        lines_text: "3".to_owned(),
        char_count_text: "2".to_owned(),
        distance_pt_text: "7.2 pt".to_owned(),
        validation_error: None,
    };
    let cmd = st.to_command(cat).expect("valid DropCap command");
    assert_eq!(cmd.command.as_str(), "paragraph.dropCap");
    assert_eq!(cmd.params["mode"], json!("dropped"));
    assert_eq!(cmd.params["lines"], json!(3));
    assert_eq!(cmd.params["charCount"], json!(2));
    assert_eq!(cmd.params["fontFamily"], json!("Georgia"));
    assert!((cmd.params["distancePt"].as_f64().unwrap() - 7.2).abs() < 1e-6);

    let none_st = DropCapDialogState {
        mode: DropCapMode::None,
        ..DropCapDialogState::default()
    };
    let none_cmd = none_st.to_command(cat).expect("valid None command");
    assert_eq!(none_cmd.params["mode"], json!("none"));

    let bad_lines = DropCapDialogState {
        mode: DropCapMode::Dropped,
        lines_text: "11".to_owned(),
        ..DropCapDialogState::default()
    };
    assert!(bad_lines.to_command(cat).is_err());

    let bad_chars = DropCapDialogState {
        mode: DropCapMode::InMargin,
        char_count_text: "0".to_owned(),
        ..DropCapDialogState::default()
    };
    assert!(bad_chars.to_command(cat).is_err());

    let bad_dist = DropCapDialogState {
        mode: DropCapMode::Dropped,
        distance_pt_text: "100 pt".to_owned(),
        ..DropCapDialogState::default()
    };
    assert!(bad_dist.to_command(cat).is_err());

    // Populate state back from a session whose active paragraph or preceding frame has a drop cap.
    let mut session =
        rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default())
            .expect("blank session");
    session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "Drop cap body" }),
        ))
        .expect("insert text");
    session
        .execute_command(cmd)
        .expect("apply drop cap via dialog cmd");
    let hydrated = DropCapDialogState::from_session(&session);
    assert_eq!(hydrated.mode, DropCapMode::Dropped);
    assert_eq!(hydrated.lines_text, "3");
    assert_eq!(hydrated.char_count_text, "2");
    assert_eq!(hydrated.font_family, "Georgia");
}

#[test]
fn drop_cap_dialog_hydrates_across_range_and_proof_markers_but_not_across_table() {
    use rocx_contracts::{DropCapMode, ResourceLimits};
    use rocx_layout::CaretPosition;
    use rocx_store::{OoxmlPackage, StoryScope, WML_NS, write_zip_deterministic};

    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p>
      <w:pPr><w:framePr w:dropCap="drop" w:lines="3" w:hSpace="144" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/></w:pPr>
      <w:r><w:rPr><w:rFonts w:ascii="Georgia" w:hAnsi="Georgia" w:cs="Georgia"/></w:rPr><w:t>L</w:t></w:r>
    </w:p>
    <w:bookmarkStart w:id="0" w:name="_GoBack"/>
    <w:bookmarkEnd w:id="0"/>
    <w:proofErr w:type="spellStart"/>
    <w:commentRangeStart w:id="1"/>
    <w:p><w:r><w:t>orem ipsum</w:t></w:r></w:p>
    <w:commentRangeEnd w:id="1"/>
    <w:proofErr w:type="spellEnd"/>
    <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl>
    <w:p><w:r><w:t>After table</w:t></w:r></w:p>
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
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let part_id = session.package().main_part_id().clone();
    let paras = session.store().body().index().paragraphs().to_vec();
    let body_para = paras[1];
    let after_tbl_para = paras[3];

    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: body_para,
                utf16_offset: 0,
            },
        ))
        .expect("select body para");
    let hydrated = DropCapDialogState::from_session(&session);
    assert_eq!(hydrated.mode, DropCapMode::Dropped);
    assert_eq!(hydrated.lines_text, "3");
    assert_eq!(hydrated.font_family, "Georgia");

    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: after_tbl_para,
                utf16_offset: 0,
            },
        ))
        .expect("select after table");
    let after_tbl = DropCapDialogState::from_session(&session);
    assert_eq!(after_tbl.mode, DropCapMode::None);
}

#[test]
fn line_numbers_dialog_validates_bounds_and_preview() {
    use crate::chrome_router::dialog_for_slot;
    use crate::state::ActiveDialog;
    use crate::ui::dialogs::steppers_previews::build_line_numbers_preview_spec;
    use crate::ui::slot_widgets::slot_icon;
    use gpui_kit::assets::IconName;
    use rocx_contracts::LineNumberRestart;

    assert_eq!(
        dialog_for_slot("layout.lineNumbers"),
        Some(ActiveDialog::LineNumbers)
    );
    assert_eq!(slot_icon("layout.lineNumbers"), IconName::ListOrdered);

    let cat = catalog(Locale::En);
    let st = LineNumbersDialogState {
        enabled: true,
        restart: LineNumberRestart::NewSection,
        start_at_text: "10".to_owned(),
        count_by_text: "2".to_owned(),
        from_text_pt_text: "24 pt".to_owned(),
        suppress_paragraph: true,
        initial_suppress_paragraph: false,
        validation_error: None,
    };

    let prev = build_line_numbers_preview_spec(&st);
    assert!(prev.enabled);
    assert_eq!(prev.start_at, 10);
    assert_eq!(prev.count_by, 2);
    assert!(prev.suppress_paragraph);
    assert_eq!(prev.lines, vec![None, None, Some(10), None, Some(12)]);

    let unsuppressed_prev = build_line_numbers_preview_spec(&LineNumbersDialogState {
        suppress_paragraph: false,
        ..st.clone()
    });
    assert_eq!(
        unsuppressed_prev.lines,
        vec![Some(10), None, Some(12), None, Some(14)]
    );

    for bad in [
        LineNumbersDialogState {
            start_at_text: "0".to_owned(),
            ..st.clone()
        },
        LineNumbersDialogState {
            start_at_text: "32768".to_owned(),
            ..st.clone()
        },
        LineNumbersDialogState {
            count_by_text: "0".to_owned(),
            ..st.clone()
        },
        LineNumbersDialogState {
            count_by_text: "101".to_owned(),
            ..st.clone()
        },
        LineNumbersDialogState {
            from_text_pt_text: "-1 pt".to_owned(),
            ..st.clone()
        },
        LineNumbersDialogState {
            from_text_pt_text: "721 pt".to_owned(),
            ..st
        },
    ] {
        assert!(
            bad.validate_and_commands(cat).is_err(),
            "expected invalid LineNumbers state to fail: {bad:?}"
        );
    }
}

#[test]
fn line_numbers_dialog_hydrates_and_emits_commands() {
    use rocx_contracts::LineNumberRestart;

    let cat = catalog(Locale::En);
    let st = LineNumbersDialogState {
        enabled: true,
        restart: LineNumberRestart::NewSection,
        start_at_text: "10".to_owned(),
        count_by_text: "2".to_owned(),
        from_text_pt_text: "24 pt".to_owned(),
        suppress_paragraph: true,
        initial_suppress_paragraph: false,
        validation_error: None,
    };
    let cmds = st
        .validate_and_commands(cat)
        .expect("valid LineNumbers commands");
    assert_eq!(cmds.len(), 2);
    assert_eq!(cmds[0].command.as_str(), "layout.lineNumbers");
    assert_eq!(cmds[0].params["mode"], json!("restartSection"));
    assert_eq!(cmds[0].params["start"], json!(10));
    assert_eq!(cmds[0].params["countBy"], json!(2));
    assert_eq!(cmds[0].params["distanceTwips"], json!(480));
    assert_eq!(cmds[1].command.as_str(), "paragraph.suppressLineNumbers");
    assert_eq!(cmds[1].params["suppress"], json!(true));

    let mut session =
        rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default())
            .expect("blank session");
    for cmd in cmds {
        session.execute_command(cmd).expect("execute dialog cmd");
    }
    let mut hydrated = LineNumbersDialogState::from_session(&session);
    assert!(hydrated.enabled);
    assert_eq!(hydrated.restart, LineNumberRestart::NewSection);
    assert_eq!(hydrated.start_at_text, "10");
    assert_eq!(hydrated.count_by_text, "2");
    assert_eq!(hydrated.from_text_pt_text, "24 pt");
    assert!(hydrated.suppress_paragraph);

    hydrated.enabled = false;
    hydrated.suppress_paragraph = false;
    let off_cmds = hydrated
        .validate_and_commands(cat)
        .expect("disable line numbers");
    assert_eq!(off_cmds[0].params["mode"], json!("none"));
    assert_eq!(off_cmds[1].params["suppress"], json!(false));
}

#[test]
fn table_formula_dialog_smart_default_chips_formats_and_live_preview() {
    use super::super::TableFormulaDialogState;
    use rocx_contracts::CommandId;
    use rocx_layout::CaretPosition;
    use rocx_store::{
        NodeKind, StoryScope, TransactionOptions, TreeDocOp, ops::find_element_in_part,
    };

    let mut session =
        rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default())
            .expect("blank session");
    let tbl_res = session
        .execute_command(rocx_commands::CommandRequest::new(
            CommandId::new("table.insert").unwrap(),
            json!({ "rows": 2, "cols": 2 }),
        ))
        .expect("insert table");
    let cell_ids: Vec<rocx_contracts::NodeId> = tbl_res.data["cellIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| rocx_contracts::NodeId(v.as_u64().unwrap()))
        .collect();
    let part_id = session.package().main_part_id().clone();
    let find_p = |cid: rocx_contracts::NodeId| {
        find_element_in_part(session.package().main_part(), cid)
            .unwrap()
            .children
            .iter()
            .find_map(|c| {
                c.as_element()
                    .filter(|e| e.kind == NodeKind::Paragraph)
                    .map(|e| e.id)
            })
            .unwrap()
    };
    let p00 = find_p(cell_ids[0]);
    let p01 = find_p(cell_ids[1]);
    let p10 = find_p(cell_ids[2]);
    let p11 = find_p(cell_ids[3]);

    // Only (0, 0) has numeric text "10", (0, 1) is blank -> (1, 0) gets =SUM(ABOVE), (1, 1) gets =SUM(LEFT).
    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p00,
                    offset: 0,
                    text: "10".to_owned(),
                },
                TreeDocOp::InsertText {
                    paragraph_id: p10,
                    offset: 0,
                    text: "20".to_owned(),
                },
            ],
            TransactionOptions::interactive(),
        )
        .unwrap();

    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p01,
                utf16_offset: 0,
            },
        ))
        .unwrap();
    let st_top_right = TableFormulaDialogState::from_session(&session);
    assert_eq!(st_top_right.formula_text, "=SUM(LEFT)");
    assert_eq!(st_top_right.preview_result, "10");

    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p11,
                utf16_offset: 0,
            },
        ))
        .unwrap();
    let mut st = TableFormulaDialogState::from_session(&session);
    assert_eq!(st.formula_text, "=SUM(LEFT)");
    assert_eq!(st.preview_result, "20");

    st.number_format = "$#,##0.00".to_owned();
    st.refresh_preview(&session);
    assert_eq!(st.preview_result, "$20.00");

    let next = st.apply_function_chip("AVERAGE", &session);
    assert_eq!(next, "=AVERAGE(LEFT)");
    assert_eq!(st.preview_result, "$20.00");

    let _ = st.apply_function_chip("ROUND", &session);
    assert_eq!(st.formula_text, "=ROUND(SUM(LEFT), 2)");

    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let cmd = st.to_command(cat).expect("valid formula cmd");
    assert_eq!(cmd.command.as_str(), "table.formula");
    session.execute_command(cmd).expect("exec formula");

    // Reopening hydrates existing formula and format, and flags self-reference preview error.
    let mut hydrated = TableFormulaDialogState::from_session(&session);
    assert_eq!(hydrated.formula_text, "=ROUND(SUM(LEFT), 2)");
    assert_eq!(hydrated.number_format, "$#,##0.00");
    hydrated.formula_text = "=B2".to_owned();
    hydrated.refresh_preview(&session);
    assert!(hydrated.preview_is_error);
    assert_eq!(hydrated.preview_result, "!Circular Ref");

    hydrated.formula_text = "=BADFUNC(1)".to_owned();
    assert!(hydrated.to_command(cat).is_err());
}

#[test]
fn locale_table_formula_formats_adapts_to_language_and_allows_custom_format() {
    use super::super::TableFormulaDialogState;
    use rocx_contracts::CommandId;
    use rocx_layout::CaretPosition;
    use rocx_store::{
        NodeKind, StoryScope, TransactionOptions, TreeDocOp, ops::find_element_in_part,
    };

    verify_locale_table_formula_preset_catalog();

    // Document language overrides session locale and custom editable format round-trips with accurate preview.
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let tbl_res = session
        .execute_command(CommandRequest::new(
            CommandId::new("table.insert").unwrap(),
            json!({ "rows": 1, "cols": 2 }),
        ))
        .expect("insert table");
    let cell_ids: Vec<NodeId> = tbl_res.data["cellIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| NodeId(v.as_u64().unwrap()))
        .collect();
    let find_p = |cid: NodeId| {
        find_element_in_part(session.package().main_part(), cid)
            .unwrap()
            .children
            .iter()
            .find_map(|c| {
                c.as_element()
                    .filter(|e| e.kind == NodeKind::Paragraph)
                    .map(|e| e.id)
            })
            .unwrap()
    };
    let p0 = find_p(cell_ids[0]);
    let p1 = find_p(cell_ids[1]);
    let part_id = session.package().main_part_id().clone();
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "1234.5".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p1,
                utf16_offset: 0,
            },
        ))
        .unwrap();

    // Without document proofing_lang on the cell, TableFormula falls back to session locale.
    session.set_locale(Locale::Fr);
    let st_fallback = TableFormulaDialogState::from_session(&session);
    assert_eq!(st_fallback.lang_tag, "fr");

    // When the active cell/document carries an explicit proofing language, it takes precedence.
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p1,
                offset: 0,
                text: "0".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("proof.setRunLanguage").unwrap(),
            json!({ "scope": "document", "lang": "de-DE" }),
        ))
        .expect("set doc lang");

    let mut st = TableFormulaDialogState::from_session(&session);
    assert_eq!(st.lang_tag, "de-DE");
    assert_eq!(st.preview_result, "1234.5");

    st.number_format = "#.##0,00 €".to_owned();
    st.refresh_preview(&session);
    assert_eq!(st.preview_result, "1.234,50 €");

    // User-typed custom format (not in German preset list) previews & persists cleanly.
    st.number_format = "0,000".to_owned();
    st.refresh_preview(&session);
    assert_eq!(st.preview_result, "1234,500");

    let cat = catalog(Locale::De);
    let cmd = st.to_command(cat).expect("valid custom cmd");
    session.execute_command(cmd).expect("exec custom formula");

    let reopened = TableFormulaDialogState::from_session(&session);
    assert_eq!(reopened.number_format, "0,000");
    assert_eq!(reopened.preview_result, "1234,500");

    let mut bad_fmt = reopened;
    bad_fmt.number_format = r#"0"00"#.to_owned();
    assert!(bad_fmt.to_command(cat).is_err());
}
