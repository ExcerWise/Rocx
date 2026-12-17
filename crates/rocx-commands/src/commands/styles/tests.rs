use rocx_contracts::{CommandId, ControlErrorCode};
use rocx_layout::CaretPosition;
use rocx_store::{
    OoxmlNode, OoxmlProperty, StoryScope, StyleDefinition, StyleKind, StyleOp, TransactionOptions,
    TreeDocOp, embedded_default_normal_dotx, new_document_from_template, ops::find_element_in_part,
    serialize_ooxml_part,
};
use serde_json::json;

use crate::commands::CommandRequest;
use crate::selection::DocumentSelection;
use crate::session::{EditorSession, SessionConfig};
use crate::slots::{execute_slot, slot_state};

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

fn assert_character_styles_and_collapsed_caret(
    session: &mut EditorSession,
    part_id: rocx_contracts::PartId,
    p0: rocx_contracts::NodeId,
    p1: rocx_contracts::NodeId,
) {
    // Non-collapsed range over mixed bold/unbold runs applies <w:rStyle> per run without clobbering bold.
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
                    utf16_offset: 10,
                },
            )
            .unwrap(),
        )
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("style.apply").unwrap(),
            json!({ "styleId": "Emphasis" }),
        ))
        .unwrap();
    assert!(session.pending_run_props().is_none());
    assert!(
        slot_state(session, "styles.gallery").active,
        "non-collapsed range with Emphasis character style must mark styles.gallery active"
    );
    let p0_elem = find_element_in_part(session.package().main_part(), p0).unwrap();
    let runs: Vec<_> = p0_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("r"))
        .collect();
    assert_eq!(runs.len(), 2);
    let run0_xml = format!("{:?}", runs[0]);
    let run1_xml = format!("{:?}", runs[1]);
    assert!(run0_xml.contains("Emphasis") && run0_xml.contains("\"b\""));
    assert!(run1_xml.contains("Emphasis") && !run1_xml.contains("\"b\""));

    // Collapsed caret inside a run carrying <w:rStyle w:val="Emphasis"/> in a Normal paragraph is active.
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 2,
            },
        ))
        .unwrap();
    assert!(
        slot_state(session, "styles.gallery").active,
        "collapsed caret inside Emphasis run must mark styles.gallery active"
    );

    // Missing styleId (json!({})) rejects cleanly without mutating.
    let rev_before_missing_param = session.snapshot().revision;
    let missing_param_err = session
        .execute_command(CommandRequest::new(
            CommandId::new("style.apply").unwrap(),
            json!({}),
        ))
        .expect_err("missing styleId must reject");
    assert_eq!(
        missing_param_err.control_error_code(),
        ControlErrorCode::BadRequest
    );
    assert_eq!(session.snapshot().revision, rev_before_missing_param);

    // Reselect [0, 10] and apply DefaultParagraphFont over selection.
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
                    utf16_offset: 10,
                },
            )
            .unwrap(),
        )
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("style.apply").unwrap(),
            json!({ "styleId": "DefaultParagraphFont" }),
        ))
        .unwrap();
    assert!(!slot_state(session, "styles.gallery").active);
    let xml_dpf =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml_dpf.contains(r#"<w:rStyle w:val="DefaultParagraphFont"/>"#));

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
    let xml_undo_dpf =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(!xml_undo_dpf.contains("DefaultParagraphFont"));
    assert!(xml_undo_dpf.contains(r#"<w:rStyle w:val="Emphasis"/>"#));

    // Collapsed caret updates paragraph mark rPr and pending_run_props.
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p1,
                utf16_offset: 11,
            },
        ))
        .unwrap();
    execute_slot(session, "styles.gallery", Some(json!("Emphasis"))).unwrap();
    let p1_elem = find_element_in_part(session.package().main_part(), p1).unwrap();
    let p1_ppr_rpr = p1_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))
        .and_then(|ppr| {
            ppr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("rPr"))
        })
        .expect("collapsed character style updates pPr/rPr");
    assert!(
        p1_ppr_rpr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("rStyle") && e.wml_attr("val") == Some("Emphasis"))
    );
    let _ = TreeDocOp::InsertText {
        paragraph_id: p0,
        offset: 0,
        text: String::new(),
    };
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
    for preset in super::THEME_PRESETS {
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

fn verify_section_presets_roundtrip(session: &mut EditorSession) {
    use rocx_store::{settings_part_id, validate_package_invariants};

    let list_res = session
        .execute_command(CommandRequest::new(
            CommandId::new("section.listPresets").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert!(!list_res.changed);
    let presets = list_res.data["presets"].as_array().expect("presets array");
    assert_eq!(presets.len(), super::SECTION_PAGE_PRESETS.len());
    let preset_ids: Vec<&str> = presets.iter().filter_map(|p| p["id"].as_str()).collect();
    for expected in [
        "StandardPortrait",
        "StandardLandscape",
        "BookFacingSpread",
        "TwoColumnAcademic",
        "CompactNarrow",
        "ExecutiveA4",
    ] {
        assert!(preset_ids.contains(&expected), "missing preset {expected}");
    }
    assert_eq!(
        list_res.data["currentSection"]["pageWidthTwips"].as_i64(),
        Some(12_240)
    );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Intro" }),
        ))
        .unwrap();
    let apply_book = session
        .execute_command(CommandRequest::new(
            CommandId::new("section.applyPreset").unwrap(),
            json!({ "presetId": "BookFacingSpread" }),
        ))
        .unwrap();
    assert!(apply_book.changed);
    validate_package_invariants(session.package()).unwrap();
    let main_xml =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(main_xml.contains("<w:titlePg"));
    assert!(main_xml.contains(r#"w:gutter="360""#));
    let settings_xml = String::from_utf8(
        serialize_ooxml_part(
            session
                .package()
                .part(&settings_part_id(session.package()).unwrap())
                .unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    assert!(settings_xml.contains("mirrorMargins"));

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
    let settings_after_undo = String::from_utf8(
        serialize_ooxml_part(
            session
                .package()
                .part(&settings_part_id(session.package()).unwrap())
                .unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    assert!(!settings_after_undo.contains("mirrorMargins"));

    let apply_break = session
        .execute_command(CommandRequest::new(
            CommandId::new("section.applyPreset").unwrap(),
            json!({
                "presetId": "StandardLandscape",
                "insertBreak": true,
                "breakType": "nextPage"
            }),
        ))
        .unwrap();
    assert!(apply_break.changed);
    validate_package_invariants(session.package()).unwrap();
    let body_xml =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(body_xml.contains(r#"w:orient="landscape""#));
    assert!(body_xml.matches("<w:sectPr").count() >= 2);
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
    let body_after_break_undo =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert_eq!(body_after_break_undo.matches("<w:sectPr").count(), 1);
    assert!(!body_after_break_undo.contains(r#"w:orient="landscape""#));
}

fn verify_table_style_create_and_dup(session: &mut EditorSession) {
    use rocx_store::{TableStyleRegion, get_style};

    session
            .execute_command(CommandRequest::new(
                CommandId::new("style.createTableStyle").unwrap(),
                json!({
                    "styleId": "RocxModernGrid",
                    "name": "Rocx Modern Grid",
                    "rowBandSize": 2,
                    "colBandSize": 1,
                    "cellFillHex": "FAFAFA",
                    "tblBorders": [
                        { "edge": "Top", "val": "single", "sizeEighthsPt": 8, "spacePt": 0, "color": "224466" },
                        { "edge": "Bottom", "val": "single", "sizeEighthsPt": 8, "spacePt": 0, "color": "224466" }
                    ],
                    "conditionals": [
                        {
                            "region": "firstRow",
                            "cellFillHex": "1F4E79",
                            "cellVerticalAlign": "center",
                            "rPr": [
                                { "local_name": "b", "attributes": {} },
                                { "local_name": "color", "attributes": { "val": "FFFFFF" } }
                            ]
                        },
                        { "region": "band1Horz", "cellFillHex": "EBF1F5" },
                        {
                            "region": "lastRow",
                            "cellFillHex": "D9E1F2",
                            "rPr": [{ "local_name": "b", "attributes": {} }]
                        }
                    ]
                }),
            ))
            .unwrap();

    session
        .execute_command(CommandRequest::new(
            CommandId::new("style.duplicateTableStyle").unwrap(),
            json!({
                "sourceStyleId": "RocxModernGrid",
                "newStyleId": "RocxModernGridAlt",
                "newName": "Rocx Modern Grid Alt"
            }),
        ))
        .unwrap();
    let src_def = get_style(session.package(), "RocxModernGrid").expect("source style");
    let dup_def = get_style(session.package(), "RocxModernGridAlt").expect("dup style");
    assert_eq!(dup_def.kind, StyleKind::Table);
    assert_eq!(dup_def.name, "Rocx Modern Grid Alt");
    assert_eq!(dup_def.tbl_style_pr, src_def.tbl_style_pr);
    assert_eq!(dup_def.tbl_borders, src_def.tbl_borders);
    assert_eq!(dup_def.tbl_style_pr.len(), 3);
    assert!(
        dup_def
            .tbl_style_pr
            .iter()
            .any(|c| c.region == TableStyleRegion::FirstRow)
    );
    assert!(
        dup_def
            .tbl_style_pr
            .iter()
            .any(|c| c.region == TableStyleRegion::Band1Horz)
    );
}

fn verify_style_update_and_select_all(
    session: &mut EditorSession,
    part_id: &rocx_contracts::PartId,
    pids: &[rocx_contracts::NodeId],
) {
    use rocx_store::get_style;

    for &target_pid in &[pids[0], pids[2]] {
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: target_pid,
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("style.apply").unwrap(),
                json!({ "styleId": "Heading1" }),
            ))
            .unwrap();
    }
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: pids[0],
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: pids[0],
                    utf16_offset: 5,
                },
            )
            .unwrap(),
        )
        .unwrap();
    for (cmd_id, params) in [
        ("text.bold", json!({ "value": true })),
        ("text.color", json!({ "color": "C00000" })),
        ("paragraph.align", json!({ "align": "center" })),
        ("style.updateFromSelection", json!({})),
    ] {
        session
            .execute_command(CommandRequest::new(CommandId::new(cmd_id).unwrap(), params))
            .unwrap();
    }
    let h1 = get_style(session.package(), "Heading1").expect("Heading1 updated");
    assert!(h1.r_pr.iter().any(|p| {
        p.local_name == "color" && p.attributes.get("val").map(String::as_str) == Some("C00000")
    }));
    assert!(h1.p_pr.iter().any(|p| {
        p.local_name == "jc" && p.attributes.get("val").map(String::as_str) == Some("center")
    }));

    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: pids[1],
                utf16_offset: 0,
            },
        ))
        .unwrap();
    let sel_res = session
        .execute_command(CommandRequest::new(
            CommandId::new("style.selectAllInstances").unwrap(),
            json!({ "styleId": "Heading1" }),
        ))
        .unwrap();
    assert_eq!(sel_res.data["count"].as_u64(), Some(2));
    let found_ids: Vec<u64> = sel_res.data["paragraphIds"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_u64())
        .collect();
    assert_eq!(found_ids, vec![pids[0].0, pids[2].0]);
    assert_eq!(session.ordered_selection().start.paragraph_id, pids[0]);

    let normal_sel = session
        .execute_command(CommandRequest::new(
            CommandId::new("style.selectAllInstances").unwrap(),
            json!({ "styleId": "Normal" }),
        ))
        .unwrap();
    assert_eq!(normal_sel.data["count"].as_u64(), Some(1));
    assert_eq!(
        normal_sel.data["paragraphIds"].as_array().unwrap()[0].as_u64(),
        Some(pids[1].0)
    );
}

fn verify_sticky_painter_and_errors(
    session: &mut EditorSession,
    part_id: &rocx_contracts::PartId,
    pids: &[rocx_contracts::NodeId],
) {
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: pids[0],
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: pids[0],
                    utf16_offset: 3,
                },
            )
            .unwrap(),
        )
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.formatPainterToggle").unwrap(),
            json!({ "sticky": true }),
        ))
        .unwrap();
    assert!(session.format_painter().active && session.format_painter().sticky);

    for &target in &[pids[1], pids[2]] {
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: target,
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: target,
                        utf16_offset: 5,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.formatPainterApply").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert!(session.format_painter().active && session.format_painter().sticky);
    }

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.formatPainterToggle").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert!(!session.format_painter().active && !session.format_painter().sticky);

    let all_h1_after_paint = session
        .execute_command(CommandRequest::new(
            CommandId::new("style.selectAllInstances").unwrap(),
            json!({ "styleId": "Heading1" }),
        ))
        .unwrap();
    assert_eq!(all_h1_after_paint.data["count"].as_u64(), Some(3));

    for (cmd_id, params) in [
        ("section.applyPreset", json!({ "presetId": "DoesNotExist" })),
        (
            "section.applyPreset",
            json!({ "presetId": "CompactNarrow", "insertBreak": true, "breakType": "diagonal" }),
        ),
        (
            "style.duplicateTableStyle",
            json!({ "sourceStyleId": "Heading1", "newStyleId": "BadDup", "newName": "Bad" }),
        ),
        (
            "style.selectAllInstances",
            json!({ "styleId": "MissingStyleId" }),
        ),
    ] {
        assert!(
            session
                .execute_command(CommandRequest::new(CommandId::new(cmd_id).unwrap(), params))
                .is_err()
        );
    }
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
    assert!(after_mod.data["style"]["p_num_pr"].is_null());
    assert!(after_mod.data["shortcut"].is_null());
}
