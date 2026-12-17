use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::{CommandId, NodeId, ResourceLimits};
use rocx_i18n::{Locale, catalog};
use rocx_store::OoxmlPackage;
use serde_json::json;

use super::{
    BordersShadingDialogState, DropCapDialogState, EquationDialogState, FontDialogState,
    HyperlinkDialogState, ImageDialogState, ImageDimensionUnit, InsertSpecialDialogsState,
    InsertTableDialogState, LineNumbersDialogState, PageBordersDialogState, PageSetupDialogState,
    ParagraphDialogState, SpecialIndentKind, SplitCellDialogState, TablePropertiesDialogState,
    TabsDialogState, WatermarkDialogState,
};

fn assert_image_unit_conversions(img: &mut ImageDialogState, cat: &rocx_i18n::Catalog) {
    img.width_pt_text = "144 pt".to_owned();
    img.height_pt_text = "72 pt".to_owned();
    img.set_unit(ImageDimensionUnit::In);
    assert_eq!(
        (img.width_pt_text.as_str(), img.height_pt_text.as_str()),
        ("2 in", "1 in")
    );
    let cmds = img.validate_and_commands(cat).expect("valid in inches");
    assert_eq!(cmds[0].params["widthEmu"], json!(1_828_800));
    assert_eq!(cmds[0].params["heightEmu"], json!(914_400));
    assert_eq!(
        cmds[4].params["hyperlink"],
        json!("https://example.org/banner")
    );

    img.set_unit(ImageDimensionUnit::Cm);
    assert_eq!(
        (img.width_pt_text.as_str(), img.height_pt_text.as_str()),
        ("5.08 cm", "2.54 cm")
    );

    img.set_unit(ImageDimensionUnit::Mm);
    assert_eq!(
        (img.width_pt_text.as_str(), img.height_pt_text.as_str()),
        ("50.8 mm", "25.4 mm")
    );

    img.set_unit(ImageDimensionUnit::Px);
    assert_eq!(
        (img.width_pt_text.as_str(), img.height_pt_text.as_str()),
        ("192 px", "96 px")
    );
}

fn assert_font_cmd(
    cmds: &[rocx_commands::CommandRequest],
    name: &str,
    key: &str,
    expected: serde_json::Value,
) {
    assert!(
        cmds.iter()
            .any(|c| c.command.as_str() == name && c.params[key] == expected),
        "missing `{name}` with `{key}={expected}`"
    );
}

fn verify_paragraph_pagination_dialog_state(session: &mut EditorSession, cat: &rocx_i18n::Catalog) {
    let mut para = ParagraphDialogState::from_session(session);
    assert!(para.widow_control);
    assert!(!para.keep_next);
    assert!(!para.keep_lines);
    assert!(!para.page_break_before);

    para.widow_control = false;
    para.keep_next = true;
    para.keep_lines = true;
    para.page_break_before = true;
    let para_cmds = para.validate_and_commands(cat).expect("valid para cmds");
    assert!(para_cmds.iter().any(|c| {
        c.command.as_str() == "paragraph.pagination"
            && c.params["widowControl"] == json!(false)
            && c.params["keepNext"] == json!(true)
            && c.params["keepLines"] == json!(true)
            && c.params["pageBreakBefore"] == json!(true)
    }));
    for req in para_cmds {
        session.execute_command(req).expect("apply para command");
    }
    let reloaded_para = ParagraphDialogState::from_session(session);
    assert!(!reloaded_para.widow_control);
    assert!(reloaded_para.keep_next);
    assert!(reloaded_para.keep_lines);
    assert!(reloaded_para.page_break_before);
}

fn assert_extended_page_setup_dialog_state(session: &mut EditorSession, cat: &rocx_i18n::Catalog) {
    let mut ps = PageSetupDialogState::from_session(session);
    ps.mirror_margins = true;
    ps.gutter_text = "36 pt".to_owned();
    ps.rtl_gutter = true;
    ps.vertical_align = "center".to_owned();
    ps.columns_count_text = "3".to_owned();
    ps.columns_space_text = "18 pt".to_owned();
    ps.columns_separator = true;
    let ps_cmds = ps.validate_and_commands(cat).expect("valid page setup");
    assert_eq!(ps_cmds.len(), 1);
    assert_eq!(ps_cmds[0].command.as_str(), "section.pageSetupExtended");
    assert_eq!(ps_cmds[0].params["mirrorMargins"], json!(true));
    assert_eq!(ps_cmds[0].params["gutterTwips"], json!(720));
    assert_eq!(ps_cmds[0].params["rtlGutter"], json!(true));
    assert_eq!(ps_cmds[0].params["verticalAlign"], json!("center"));
    assert_eq!(ps_cmds[0].params["columns"]["count"], json!(3));
    assert_eq!(ps_cmds[0].params["columns"]["spaceTwips"], json!(360));
    assert_eq!(ps_cmds[0].params["columns"]["separator"], json!(true));
    for req in ps_cmds {
        session.execute_command(req).expect("apply page setup");
    }
    let mut bad_cols = ps.clone();
    bad_cols.columns_count_text = "46".to_owned();
    assert!(bad_cols.validate_and_commands(cat).is_err());
    let mut bad_gutter = ps;
    bad_gutter.gutter_text = "-10 pt".to_owned();
    assert!(bad_gutter.validate_and_commands(cat).is_err());

    let reloaded = PageSetupDialogState::from_session(session);
    assert!(reloaded.mirror_margins);
    assert!(reloaded.rtl_gutter);
    assert_eq!(reloaded.vertical_align, "center");
    assert_eq!(reloaded.columns_count_text, "3");
    assert!(reloaded.columns_separator);
    assert_page_setup_gutter_margin_swaps(session, cat);
}

fn apply_page_setup_margins_and_gutter(
    session: &mut EditorSession,
    cat: &rocx_i18n::Catalog,
    gutter: &str,
    left: &str,
    right: &str,
) -> PageSetupDialogState {
    let mut ps = PageSetupDialogState::from_session(session);
    ps.gutter_text = gutter.to_owned();
    ps.margin_left_in_text = left.to_owned();
    ps.margin_right_in_text = right.to_owned();
    for req in ps.validate_and_commands(cat).expect("valid page setup") {
        session.execute_command(req).expect("apply page setup");
    }
    PageSetupDialogState::from_session(session)
}

fn assert_page_setup_gutter_margin_swaps(session: &mut EditorSession, cat: &rocx_i18n::Catalog) {
    let _ = apply_page_setup_margins_and_gutter(session, cat, "360 pt", "1 in", "1 in");

    // Simultaneous gutter decrease (5 in -> 0 in) + margin widen (1 in -> 3.4 in).
    let after_swap = apply_page_setup_margins_and_gutter(session, cat, "0 pt", "3.4 in", "3.4 in");
    assert_eq!(after_swap.gutter_text, "0 in");
    assert_eq!(after_swap.margin_left_in_text, "3.4 in");
    assert_eq!(after_swap.margin_right_in_text, "3.4 in");

    // Reverse simultaneous swap: gutter increase (0 in -> 5 in) + margin narrow (3.4 in -> 1 in).
    let after_reverse = apply_page_setup_margins_and_gutter(session, cat, "360 pt", "1 in", "1 in");
    assert_eq!(after_reverse.gutter_text, "5 in");
    assert_eq!(after_reverse.margin_left_in_text, "1 in");
    assert_eq!(after_reverse.margin_right_in_text, "1 in");
}

fn assert_page_borders_dialog_state(session: &mut EditorSession, cat: &rocx_i18n::Catalog) {
    let mut pb = PageBordersDialogState::from_session(session);
    pb.apply_preset("box");
    pb.border_style = "double".to_owned();
    pb.width_eighths_pt = 12;
    pb.space_pt_text = "24 pt".to_owned();
    pb.color_hex = "#336699".to_owned();
    pb.offset_from = "page".to_owned();
    pb.display = "firstPage".to_owned();
    let pb_cmds = pb.validate_and_commands(cat).expect("valid page borders");
    assert_eq!(pb_cmds.len(), 1);
    assert_eq!(pb_cmds[0].command.as_str(), "section.pageBorders");
    assert_eq!(pb_cmds[0].params["display"], json!("firstPage"));
    for req in pb_cmds {
        session.execute_command(req).expect("apply page borders");
    }
    let reloaded = PageBordersDialogState::from_session(session);
    assert!(reloaded.top && reloaded.bottom && reloaded.left && reloaded.right);
    assert_eq!(reloaded.border_style, "double");
    assert_eq!(reloaded.color_hex, "336699");
    assert_eq!(reloaded.display, "firstPage");

    pb.color_hex = "nothex".to_owned();
    assert!(pb.validate_and_commands(cat).is_err());

    // `w:val="nil"` must load as inactive edge just like `w:val="none"`.
    let doc_xml = format!(
        r#"<w:document xmlns:w="{}"><w:body><w:p><w:r><w:t>X</w:t></w:r></w:p><w:sectPr><w:pgBorders><w:top w:val="nil"/><w:left w:val="none"/><w:bottom w:val="single" w:sz="8" w:space="12" w:color="112233"/></w:pgBorders></w:sectPr></w:body></w:document>"#,
        rocx_store::WML_NS,
    );
    let base_bytes = OoxmlPackage::new_blank().to_bytes().unwrap();
    let raw_zip =
        rocx_store::read_zip_bounded(&base_bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .unwrap();
    let patched: Vec<(String, Vec<u8>)> = raw_zip
        .entries
        .into_iter()
        .map(|e| {
            if e.raw_zip_name == "word/document.xml" {
                (e.raw_zip_name, doc_xml.as_bytes().to_vec())
            } else {
                (e.raw_zip_name, e.bytes)
            }
        })
        .collect();
    let borrowed: Vec<(String, &[u8])> = patched
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let nil_bytes = rocx_store::write_zip_deterministic(&borrowed).unwrap();
    let (nil_pkg, _) =
        OoxmlPackage::from_bytes(&nil_bytes, &rocx_contracts::ResourceLimits::DEFAULT).unwrap();
    let nil_session = EditorSession::from_package(nil_pkg, None, SessionConfig::default()).unwrap();
    let nil_loaded = PageBordersDialogState::from_session(&nil_session);
    assert!(!nil_loaded.top, "w:val=\"nil\" must load with top = false");
    assert!(
        !nil_loaded.left,
        "w:val=\"none\" must load with left = false"
    );
    assert!(
        nil_loaded.bottom,
        "w:val=\"single\" must load with bottom = true"
    );
    assert_eq!(nil_loaded.border_style, "single");
}

fn verify_locale_table_formula_preset_catalog() {
    use super::{dropdown_presets_with_custom, locale_table_formula_formats};

    let en_us = locale_table_formula_formats("en-US");
    assert_eq!(en_us[0], ("General".to_owned(), "General".to_owned()));
    assert!(en_us.iter().any(|(v, _)| v == "#,##0.00"));
    assert!(en_us.iter().any(|(v, _)| v == "$#,##0.00"));
    assert!(en_us.iter().any(|(v, _)| v == "0%"));

    let en_gb = locale_table_formula_formats("en-GB");
    assert_eq!(en_gb[0].0, "General");
    assert!(en_gb.iter().any(|(v, _)| v == "£#,##0.00"));

    let de = locale_table_formula_formats("de-DE");
    assert_eq!(de[0], ("General".to_owned(), "Standard".to_owned()));
    assert!(de.iter().any(|(v, _)| v == "#.##0,00"));
    assert!(de.iter().any(|(v, _)| v == "#.##0,00 €"));

    let fr = locale_table_formula_formats("fr-FR");
    assert_eq!(fr[0], ("General".to_owned(), "Général".to_owned()));
    assert!(fr.iter().any(|(v, _)| v == "# ##0,00"));
    assert!(fr.iter().any(|(v, _)| v == "# ##0,00 €"));

    for (tag, expected_currency) in [
        ("es-ES", "#.##0,00 €"),
        ("pl-PL", "# ##0,00 zł"),
        ("pt-BR", "R$ #.##0,00"),
        ("ru-RU", "# ##0,00 ₽"),
        ("tr-TR", "₺#.##0,00"),
        ("id-ID", "Rp#.##0,00"),
        ("ja-JP", "¥#,##0"),
        ("ko-KR", "₩#,##0"),
        ("zh-CN", "¥#,##0.00"),
        ("ar-SA", "#,##0.00 ر.س"),
        ("he-IL", "₪#,##0.00"),
        ("hi-IN", "₹#,##0.00"),
    ] {
        let presets = locale_table_formula_formats(tag);
        assert_eq!(presets[0].0, "General", "tag={tag}");
        assert!(
            presets.iter().any(|(v, _)| v == expected_currency),
            "tag={tag} missing `{expected_currency}` in {presets:?}"
        );
        assert!(presets.iter().any(|(v, _)| v == "0%"), "tag={tag}");
    }

    // Unknown language falls back cleanly to English presets.
    assert_eq!(locale_table_formula_formats("xx-ZZ"), en_us);

    // Dropdown preset helper selects exact preset or appends "Custom" when non-preset.
    let (labels_match, idx_match) =
        dropdown_presets_with_custom(&de, &"#.##0,00 €".to_owned(), "Custom");
    assert_eq!(labels_match.len(), de.len());
    assert_eq!(de[idx_match].0, "#.##0,00 €");

    let (labels_custom, idx_custom) =
        dropdown_presets_with_custom(&de, &"0,000".to_owned(), "Custom");
    assert_eq!(labels_custom.len(), de.len() + 1);
    assert_eq!(idx_custom, de.len());
    assert_eq!(labels_custom[idx_custom], "Custom");
}

fn assert_all_equation_palette_items_compile_and_localize() {
    use rocx_i18n::{Locale, catalog};

    use super::{EquationStructureCategory, EquationSymbolCategory};

    assert_eq!(EquationStructureCategory::ALL.len(), 9);
    assert_eq!(EquationSymbolCategory::ALL.len(), 5);
    let mut alloc = rocx_store::NodeIdAllocator::new();
    for sc in EquationStructureCategory::ALL {
        assert!(!sc.templates().is_empty());
        for tpl in sc.templates() {
            rocx_store::latex_to_omml(tpl.latex, false, &mut alloc)
                .unwrap_or_else(|e| panic!("inline template `{}` failed: {e}", tpl.latex));
            rocx_store::latex_to_omml(tpl.latex, true, &mut alloc)
                .unwrap_or_else(|e| panic!("display template `{}` failed: {e}", tpl.latex));
        }
        for locale in Locale::ALL {
            let lbl = catalog(locale).translate(sc.label_key());
            assert!(!lbl.is_empty() && !lbl.starts_with("??"));
        }
    }
    for sym_cat in EquationSymbolCategory::ALL {
        assert!(!sym_cat.items().is_empty());
        for sym in sym_cat.items() {
            rocx_store::latex_to_omml(sym.latex, false, &mut alloc)
                .unwrap_or_else(|e| panic!("symbol `{}` failed: {e}", sym.latex));
        }
        for locale in Locale::ALL {
            let lbl = catalog(locale).translate(sym_cat.label_key());
            assert!(!lbl.is_empty() && !lbl.starts_with("??"));
        }
    }
}

fn assert_equation_preview_diagnostics(
    st: &mut super::EquationDialogState,
    session: &rocx_commands::EditorSession,
    cat: &rocx_i18n::Catalog,
) {
    st.display = true;
    let tile = st
        .render_preview_tile(session.package(), session.fonts(), false, 320, 110)
        .expect("valid LaTeX preview tile");
    assert_eq!(tile.width_px, 320);
    assert_eq!(tile.height_px, 110);
    assert!(st.preview_error.is_none());
    let (chunks, _) = tile.pixels.as_chunks::<4>();
    assert!(chunks.iter().any(|&px| px != [255, 255, 255, 255]));

    let dark_tile = st
        .render_preview_tile(session.package(), session.fonts(), true, 320, 110)
        .expect("valid dark-canvas LaTeX preview tile");
    let (dark_chunks, _) = dark_tile.pixels.as_chunks::<4>();
    assert!(dark_chunks.iter().any(|&px| px != [30, 30, 30, 255]));

    let mut bad = st.clone();
    bad.source_text = r"\frac{a}{".to_owned();
    assert!(
        bad.render_preview_tile(session.package(), session.fonts(), false, 320, 110)
            .is_err()
    );
    let err = bad.preview_error.as_ref().expect("structured LatexError");
    assert!(!err.message.is_empty());
    assert!(bad.to_command(cat).is_err());
}

fn eq_test_exec(
    session: &mut EditorSession,
    cmd_id: &str,
    params: serde_json::Value,
) -> serde_json::Value {
    session
        .execute_command(CommandRequest::new(
            CommandId::new(cmd_id).expect("cmd id"),
            params,
        ))
        .expect("command ok")
        .data
}

fn collect_eq_test_p_ids(el: &rocx_store::OoxmlElement, out: &mut Vec<rocx_contracts::NodeId>) {
    if el.local_name.as_ref() == "p" {
        out.push(el.id);
    }
    for child in &el.children {
        if let rocx_store::OoxmlNode::Element(sub) = child {
            collect_eq_test_p_ids(sub, out);
        }
    }
}

fn assert_second_equation_selected_at_caret(session: &mut EditorSession) {
    let eq1 = eq_test_exec(
        session,
        "insert.equation",
        json!({ "linearText": "a+1", "display": false }),
    );
    let eq1_id = eq1["equationId"].as_u64().expect("eq1 id");
    let _ = eq_test_exec(session, "edit.insertText", json!({ "text": " + " }));
    let eq2 = eq_test_exec(
        session,
        "insert.equation",
        json!({ "linearText": "b+2", "display": false }),
    );
    let eq2_id = eq2["equationId"].as_u64().expect("eq2 id");
    assert_ne!(eq1_id, eq2_id);

    let opened = super::EquationDialogState::from_session(session, None, Some("equation.edit"));
    assert_eq!(opened.editing_equation_id, Some(eq2_id));
}

mod barcode_dialog_state;
mod font_dialog_validates;
mod master_document_dialog;
mod painted_stroke_patterns;
mod paste_special_dialog;
mod shape_resize_dialog;
