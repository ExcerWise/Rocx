use super::*;

#[test]
fn style_apply_sets_paragraph_and_character_styles_atomically_and_rejects_unknown_ids() {
    let tpl = embedded_default_normal_dotx();
    let pkg = new_document_from_template(&tpl, None, true).expect("doc from Normal.dotx");
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    let mut emphasis = StyleDefinition::new(StyleKind::Character, "Emphasis", "Emphasis");
    emphasis.based_on = Some("DefaultParagraphFont".to_owned());
    emphasis.r_pr = vec![OoxmlProperty::flag("i")];
    session
        .apply_style_op(
            StyleOp::CreateStyle(emphasis),
            TransactionOptions::interactive(),
        )
        .unwrap();

    let part_id = session.package().main_part_id().clone();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "First line" }),
        ))
        .unwrap();
    let split_out = session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.splitParagraph").unwrap(),
            json!({}),
        ))
        .unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let p1 = rocx_contracts::NodeId(split_out.data["paragraphId"].as_u64().unwrap());
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Second line" }),
        ))
        .unwrap();

    // Preserve direct paragraph alignment + mixed run bold across runs.
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 5,
                },
            )
            .unwrap(),
        )
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.align").unwrap(),
            json!({ "align": "center" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.bold").unwrap(),
            json!({ "value": true }),
        ))
        .unwrap();

    // Select across both paragraphs and apply Heading1 paragraph style atomically.
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p1,
                    utf16_offset: 6,
                },
            )
            .unwrap(),
        )
        .unwrap();

    let before_slot = slot_state(&session, "styles.gallery");
    assert!(before_slot.enabled);
    assert!(!before_slot.active);

    let apply_p = session
        .execute_command(CommandRequest::new(
            CommandId::new("style.apply").unwrap(),
            json!({ "styleId": "Heading1" }),
        ))
        .unwrap();
    assert!(apply_p.changed);

    let after_slot = slot_state(&session, "styles.gallery");
    assert!(after_slot.enabled);
    assert!(after_slot.active);

    let xml_after_p =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert_eq!(
        xml_after_p
            .matches(r#"<w:pStyle w:val="Heading1"/>"#)
            .count(),
        2
    );
    assert!(xml_after_p.contains(r#"<w:jc w:val="center"/>"#));

    // Unknown styleId rejects cleanly without mutating store.
    let rev_before_err = session.snapshot().revision;
    let missing_err = session
        .execute_command(CommandRequest::new(
            CommandId::new("style.apply").unwrap(),
            json!({ "styleId": "NoSuchStyle" }),
        ))
        .expect_err("unknown styleId must reject");
    assert_ne!(
        missing_err.control_error_code(),
        ControlErrorCode::InternalError
    );
    assert_eq!(session.snapshot().revision, rev_before_err);

    // Table style cannot be applied as paragraph/character style via style.apply.
    let table_err = session
        .execute_command(CommandRequest::new(
            CommandId::new("style.apply").unwrap(),
            json!({ "styleId": "TableGrid" }),
        ))
        .expect_err("table style must reject");
    assert_eq!(table_err.control_error_code(), ControlErrorCode::BadRequest);
    assert_eq!(session.snapshot().revision, rev_before_err);

    // Single undo reverts multi-paragraph Heading1 application.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
    let xml_after_undo =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(!xml_after_undo.contains(r#"<w:pStyle w:val="Heading1"/>"#));

    assert_character_styles_and_collapsed_caret(&mut session, part_id, p0, p1);
}

#[test]
fn apply_theme_updates_theme1_xml_resolves_in_theme_catalog_and_undoes_cleanly() {
    use rocx_layout::{RgbColor, ThemeCatalog};
    use rocx_store::validate_package_invariants;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

    session
        .execute_command(CommandRequest::new(
            CommandId::new("design.applyTheme").unwrap(),
            json!({ "theme": "Facet" }),
        ))
        .expect("apply Facet theme");
    validate_package_invariants(session.package()).expect("invariants valid after applyTheme");
    let theme_facet = ThemeCatalog::from_package(session.package());
    assert_eq!(
        theme_facet.resolve_color("accent1"),
        Some(RgbColor::new(0x90, 0xC2, 0x26))
    );
    assert_eq!(
        theme_facet.fonts().major_latin.as_deref(),
        Some("Trebuchet MS")
    );
    assert_eq!(
        theme_facet.fonts().minor_latin.as_deref(),
        Some("Trebuchet MS")
    );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("design.applyColorScheme").unwrap(),
            json!({ "scheme": "Ion" }),
        ))
        .expect("apply Ion color scheme");
    validate_package_invariants(session.package())
        .expect("invariants valid after applyColorScheme");
    let theme_ion_colors = ThemeCatalog::from_package(session.package());
    assert_eq!(
        theme_ion_colors.resolve_color("accent1"),
        Some(RgbColor::new(0xB0, 0x15, 0x13))
    );
    assert_eq!(
        theme_ion_colors.fonts().major_latin.as_deref(),
        Some("Trebuchet MS")
    );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("design.applyFontScheme").unwrap(),
            json!({ "scheme": "Organic" }),
        ))
        .expect("apply Organic font scheme");
    validate_package_invariants(session.package()).expect("invariants valid after applyFontScheme");
    let theme_organic_fonts = ThemeCatalog::from_package(session.package());
    assert_eq!(
        theme_organic_fonts.resolve_color("accent1"),
        Some(RgbColor::new(0xB0, 0x15, 0x13))
    );
    assert_eq!(
        theme_organic_fonts.fonts().major_latin.as_deref(),
        Some("Garamond")
    );
    assert_eq!(
        theme_organic_fonts.fonts().minor_latin.as_deref(),
        Some("Garamond")
    );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .expect("undo font scheme");
    let after_undo_1 = ThemeCatalog::from_package(session.package());
    assert_eq!(
        after_undo_1.fonts().major_latin.as_deref(),
        Some("Trebuchet MS")
    );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .expect("undo color scheme");
    let after_undo_2 = ThemeCatalog::from_package(session.package());
    assert_eq!(
        after_undo_2.resolve_color("accent1"),
        Some(RgbColor::new(0x90, 0xC2, 0x26))
    );

    // Verify all 6 curated presets round-trip through design.applyTheme and StyleCascade.
    for preset in super::super::THEME_PRESETS {
        session
            .execute_command(CommandRequest::new(
                CommandId::new("design.applyTheme").unwrap(),
                json!({ "theme": preset.id }),
            ))
            .unwrap();
        let cat = ThemeCatalog::from_package(session.package());
        assert_eq!(
            cat.resolve_color("accent1"),
            RgbColor::from_hex(preset.accents[0])
        );
        assert_eq!(cat.fonts().major_latin.as_deref(), Some(preset.major_latin));
        assert_eq!(cat.fonts().minor_latin.as_deref(), Some(preset.minor_latin));
        let resolved_run = session.style_cascade().resolve_run_with_props(
            &rocx_layout::ResolvedRunStyle::default(),
            None,
            &[OoxmlProperty::with_attrs(
                "color",
                [("themeColor", "accent1")],
            )],
        );
        assert_eq!(resolved_run.color, RgbColor::from_hex(preset.accents[0]));
    }

    // Unknown preset rejects cleanly with BadRequest.
    let bad = session
        .execute_command(CommandRequest::new(
            CommandId::new("design.applyTheme").unwrap(),
            json!({ "theme": "DoesNotExist" }),
        ))
        .unwrap_err();
    assert!(matches!(bad, crate::error::CommandError::BadRequest(_)));

    // Custom color & font schemes work cleanly.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("design.applyColorScheme").unwrap(),
            json!({ "name": "Brand", "accent1": "112233" }),
        ))
        .unwrap();
    assert_eq!(
        ThemeCatalog::from_package(session.package()).resolve_color("accent1"),
        Some(RgbColor::new(0x11, 0x22, 0x33))
    );
    session
        .execute_command(CommandRequest::new(
            CommandId::new("design.applyFontScheme").unwrap(),
            json!({ "name": "BrandFonts", "majorLatin": "Georgia", "minorLatin": "Verdana" }),
        ))
        .unwrap();
    assert_eq!(
        ThemeCatalog::from_package(session.package())
            .fonts()
            .major_latin
            .as_deref(),
        Some("Georgia")
    );
}

#[test]
fn apply_theme_preset_preserves_east_asian_and_cs_typefaces() {
    use rocx_layout::ThemeCatalog;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("design.applyFontScheme").unwrap(),
            json!({
                "name": "CjkRtlFonts",
                "majorLatin": "Georgia",
                "minorLatin": "Verdana",
                "majorEastAsia": "Yu Gothic",
                "minorEastAsia": "Meiryo",
                "majorCs": "Segoe UI",
                "minorCs": "Tahoma"
            }),
        ))
        .unwrap();

    // Preset themes and font schemes leave existing <a:ea> and <a:cs> typefaces intact.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("design.applyTheme").unwrap(),
            json!({ "theme": "Facet" }),
        ))
        .unwrap();
    let after_preset_theme = ThemeCatalog::from_package(session.package());
    assert_eq!(
        after_preset_theme.fonts().major_latin.as_deref(),
        Some("Trebuchet MS")
    );
    assert_eq!(
        after_preset_theme.fonts().major_east_asia.as_deref(),
        Some("Yu Gothic")
    );
    assert_eq!(
        after_preset_theme.fonts().minor_east_asia.as_deref(),
        Some("Meiryo")
    );
    assert_eq!(
        after_preset_theme.fonts().major_cs.as_deref(),
        Some("Segoe UI")
    );
    assert_eq!(
        after_preset_theme.fonts().minor_cs.as_deref(),
        Some("Tahoma")
    );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("design.applyFontScheme").unwrap(),
            json!({ "scheme": "Slate" }),
        ))
        .unwrap();
    let after_preset_fonts = ThemeCatalog::from_package(session.package());
    assert_eq!(
        after_preset_fonts.fonts().major_latin.as_deref(),
        Some("Segoe UI Light")
    );
    assert_eq!(
        after_preset_fonts.fonts().major_east_asia.as_deref(),
        Some("Yu Gothic")
    );
    assert_eq!(
        after_preset_fonts.fonts().minor_cs.as_deref(),
        Some("Tahoma")
    );
}

#[test]
fn section_presets_table_style_create_duplicate_update_from_selection_and_sticky_painter() {
    let pkg = rocx_store::new_document_from_template(
        &rocx_store::embedded_default_normal_dotx(),
        None,
        true,
    )
    .unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();

    verify_section_presets_roundtrip(&mut session);
    verify_table_style_create_and_dup(&mut session);

    for text in ["SecondHeading", "ThirdHeading"] {
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.splitParagraph").unwrap(),
                json!({}),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": text }),
            ))
            .unwrap();
    }
    let pids = session.store().body().index().paragraphs().to_vec();
    assert_eq!(pids.len(), 3);

    verify_style_update_and_select_all(&mut session, &part_id, &pids);
    verify_sticky_painter_and_errors(&mut session, &part_id, &pids);
}

#[test]
fn style_create_modify_round_trip_tabs_borders_frame_numbering_language_and_shortcut() {
    let pkg = rocx_store::new_document_from_template(
        &rocx_store::embedded_default_normal_dotx(),
        None,
        true,
    )
    .unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    session
            .execute_command(CommandRequest::new(
                CommandId::new("style.create").unwrap(),
                json!({
                    "styleId": "CalloutStyle",
                    "name": "Callout Style",
                    "typography":{"features":{"stylistic_sets":5},"axes":[[[119,103,104,116],"650"]]},
                    "kind": "paragraph",
                    "basedOn": "Normal",
                    "pPr": [
                        { "local_name": "framePr", "attributes": { "w": "2880", "hRule": "auto", "wrap": "around", "hAnchor": "margin", "vAnchor": "text", "xAlign": "right", "hSpace": "180" } },
                        { "local_name": "shd", "attributes": { "val": "clear", "fill": "F2F4F8" } }
                    ],
                    "rPr": [
                        { "local_name": "lang", "attributes": { "val": "pt-BR" } },
                        { "local_name": "noProof", "attributes": {} }
                    ],
                    "pBorders": [
                        { "edge": "left", "val": "single", "sizeEighthsPt": 24, "spacePt": 6, "color": "2563EB" },
                        { "edge": "bottom", "val": "dashed", "sizeEighthsPt": 8, "spacePt": 4, "color": "64748B" }
                    ],
                    "pTabs": [
                        { "positionTwips": 1440, "alignment": "right", "leader": "dot" }
                    ],
                    "numberingPreset": { "preset": "decimalOutline", "ilvl": 1 },
                    "shortcut": {
                        "modifiers": { "primary": true, "ctrl": false, "shift": true, "alt": false, "meta": false },
                        "key": { "Char": "k" }
                    }
                }),
            ))
            .expect("create style with all format categories");

    let got = session
        .execute_command(CommandRequest::new(
            CommandId::new("style.get").unwrap(),
            json!({ "styleId": "CalloutStyle" }),
        ))
        .unwrap();
    assert_eq!(
        got.data["style"]["typography"]["features"]["stylistic_sets"],
        5
    );
    assert_eq!(got.data["style"]["typography"]["axes"][0][1], "650");
    assert_eq!(got.data["style"]["p_borders"].as_array().unwrap().len(), 2);
    assert_eq!(got.data["style"]["p_tabs"].as_array().unwrap().len(), 1);
    assert!(got.data["style"]["p_num_pr"].is_object());
    assert_eq!(got.data["style"]["p_num_pr"]["ilvl"], 1);
    assert!(got.data["shortcut"].is_object());

    let shortcuts = session
        .execute_command(CommandRequest::new(
            CommandId::new("style.listShortcuts").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert_eq!(shortcuts.data["shortcuts"].as_array().unwrap().len(), 1);

    // Single undo reverts style + numbering definition + shortcut atomically.
    assert!(session.undo().is_some());
    assert!(rocx_store::get_style(session.package(), "CalloutStyle").is_none());
    assert!(session.style_shortcuts().is_empty());

    // Redo restores all of them.
    assert!(session.redo().is_some());
    assert!(rocx_store::get_style(session.package(), "CalloutStyle").is_some());
    assert_eq!(session.style_shortcuts().len(), 1);

    // Modify clears numbering and shortcut, while preserving borders when pBorders is omitted.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("style.modify").unwrap(),
            json!({
                "styleId": "CalloutStyle",
                "typography":{"features":{"stylistic_sets":2},"axes":[]},
                "pNumPr": null,
                "shortcut": null
            }),
        ))
        .unwrap();
    let after_mod = session
        .execute_command(CommandRequest::new(
            CommandId::new("style.get").unwrap(),
            json!({ "styleId": "CalloutStyle" }),
        ))
        .unwrap();
    assert_eq!(
        after_mod.data["style"]["p_borders"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        after_mod.data["style"]["typography"]["features"]["stylistic_sets"],
        2
    );
    assert_eq!(after_mod.data["style"]["typography"]["axes"], json!([]));
    assert!(after_mod.data["style"]["p_num_pr"].is_null());
    assert!(after_mod.data["shortcut"].is_null());
}
