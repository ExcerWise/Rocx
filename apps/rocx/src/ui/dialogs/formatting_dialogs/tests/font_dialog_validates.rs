use super::*;

#[test]
fn font_dialog_validates_bounds_and_builds_commands() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);
    let mut st = FontDialogState::from_session(&session);
    st.family = "Cambria".to_owned();
    st.size_pt_text = "14.5".to_owned();
    st.bold = true;
    st.color_hex = "#1a2b3c".to_owned();
    let cmds = st.validate_and_commands(cat).expect("valid font");
    for req in cmds {
        session.execute_command(req).expect("apply font command");
    }

    let mut bad = st.clone();
    bad.size_pt_text = "5000".to_owned();
    assert!(bad.validate_and_commands(cat).is_err());

    let mut clr = st;
    clr.clear_formatting = true;
    let clr_cmds = clr.validate_and_commands(cat).expect("clear");
    assert_eq!(clr_cmds.len(), 1);
    assert_eq!(clr_cmds[0].command.as_str(), "text.clearFormatting");
}

#[test]
fn paragraph_tabs_borders_and_page_setup_round_trip_commands() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);

    let mut para = ParagraphDialogState::from_session(&session);
    para.alignment = "center".to_owned();
    para.special_indent = SpecialIndentKind::Hanging;
    para.special_by_pt_text = "18 pt".to_owned();
    para.contextual_spacing = true;
    para.composer_mode = rocx_contracts::ParagraphComposerMode::MultiLine;
    for req in para.validate_and_commands(cat).expect("para cmds") {
        session.execute_command(req).expect("exec para");
    }
    assert_eq!(
        rocx_store::read_paragraph_composer(session.package()),
        rocx_contracts::ParagraphComposerMode::MultiLine
    );

    let mut tabs = TabsDialogState::from_session(&session);
    tabs.position_pt_text = "72 pt".to_owned();
    tabs.alignment = "right".to_owned();
    tabs.leader = "dot".to_owned();
    tabs.set_or_add_stop(cat).expect("add tab");
    let tab_cmd = tabs.to_command().expect("tab cmd");
    assert_eq!(tab_cmd.command.as_str(), "paragraph.tabs");
    session.execute_command(tab_cmd).expect("exec tabs");
    let reloaded_tabs = TabsDialogState::from_session(&session);
    assert_eq!(reloaded_tabs.stops.len(), 1);
    assert_eq!(reloaded_tabs.stops[0].position_twips, 1440);

    let mut bdr = BordersShadingDialogState::from_session(&session);
    bdr.top = true;
    bdr.bottom = true;
    bdr.shading_fill_hex = "eef2ff".to_owned();
    for req in bdr.validate_and_commands(cat).expect("borders") {
        session.execute_command(req).expect("exec border");
    }

    let mut ps = PageSetupDialogState::from_session(&session);
    ps.select_preset("a4");
    ps.select_orientation("landscape");
    for req in ps.validate_and_commands(cat).expect("page setup") {
        session.execute_command(req).expect("exec page setup");
    }

    let mut bad_ps = ps;
    bad_ps.margin_left_in_text = "NaN".to_owned();
    assert!(bad_ps.validate_and_commands(cat).is_err());
}

#[test]
fn hyperlink_rejects_unsafe_schemes_and_table_image_prefill() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);

    for unsafe_uri in [
        "javascript:alert(1)",
        "data:text/html,<script>",
        "vbscript:msgbox",
        "file:///etc/passwd",
    ] {
        assert!(
            InsertSpecialDialogsState::validate_hyperlink_url(unsafe_uri, cat).is_err(),
            "must reject {unsafe_uri}"
        );
        let bad = HyperlinkDialogState {
            text: "Bad".to_owned(),
            url: unsafe_uri.to_owned(),
            ..HyperlinkDialogState::default()
        };
        assert!(bad.to_command(cat).is_err());
    }

    let anchor_link = HyperlinkDialogState {
        text: "Jump".to_owned(),
        url: "#SectionOne".to_owned(),
        ..HyperlinkDialogState::default()
    };
    assert_eq!(
        anchor_link.to_command(cat).expect("hash anchor").params["anchor"],
        "SectionOne"
    );

    let good_bm = super::super::BookmarkDialogState {
        name: "SectionOne".to_owned(),
        ..super::super::BookmarkDialogState::default()
    };
    session
        .execute_command(good_bm.add_command(cat).expect("valid bookmark"))
        .expect("exec bm");
    let bad_bm = super::super::BookmarkDialogState {
        name: "123Invalid".to_owned(),
        ..super::super::BookmarkDialogState::default()
    };
    assert!(bad_bm.add_command(cat).is_err());

    let good_link = HyperlinkDialogState {
        text: "Docs".to_owned(),
        url: "https://example.org/spec".to_owned(),
        tooltip: "Open spec".to_owned(),
        ..HyperlinkDialogState::default()
    };
    let link_cmd = good_link.to_command(cat).expect("valid hyperlink");
    session.execute_command(link_cmd).expect("exec link");

    let tbl_ins = InsertTableDialogState {
        rows_text: "2".to_owned(),
        cols_text: "2".to_owned(),
        ..InsertTableDialogState::default()
    };
    session
        .execute_command(tbl_ins.to_command(cat).expect("insert table"))
        .expect("exec insert table");
    let tbl_props = TablePropertiesDialogState::from_session(&session);
    assert!(tbl_props.has_table);
    for req in tbl_props.validate_and_commands(cat).expect("tbl props") {
        session.execute_command(req).expect("exec tbl props");
    }
    let split = SplitCellDialogState::default();
    session
        .execute_command(split.to_command(cat).expect("split"))
        .expect("exec split");

    let eq = EquationDialogState {
        source_text: "a^2 + b^2 = c^2".to_owned(),
        ..EquationDialogState::default()
    };
    session
        .execute_command(eq.to_command(cat).expect("eq"))
        .expect("exec eq");

    let wm = WatermarkDialogState::default();
    session
        .execute_command(wm.to_command(cat).expect("wm"))
        .expect("exec wm");

    let img = ImageDialogState::from_session(&session);
    assert!(img.validate_and_commands(cat).is_ok());

    let mut bad_img = img;
    bad_img.hyperlink = "javascript:void(0)".to_owned();
    assert!(bad_img.validate_and_commands(cat).is_err());
    assert_eq!(json!({}), json!({}));
}

#[test]
fn tabs_clear_inherited_bookmark_delete_and_table_column_widths() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);

    // I1: Snapshot initial tab stops so clearing/removing emits <w:tab w:val="clear"/>.
    let mut add_tabs = TabsDialogState::from_session(&session);
    add_tabs.position_pt_text = "36 pt".to_owned();
    add_tabs.set_or_add_stop(cat).expect("add 36pt");
    add_tabs.position_pt_text = "72 pt".to_owned();
    add_tabs.set_or_add_stop(cat).expect("add 72pt");
    session
        .execute_command(add_tabs.to_command().expect("tab cmd"))
        .expect("exec add tabs");

    let mut edit_tabs = TabsDialogState::from_session(&session);
    assert_eq!(edit_tabs.initial_positions_twips, vec![720, 1440]);
    edit_tabs.selected_index = Some(1);
    edit_tabs.remove_selected();
    let remove_cmd = edit_tabs.to_command().expect("remove cmd");
    assert_eq!(
        remove_cmd.params["inForcePositionsTwips"],
        json!([720, 1440])
    );
    session.execute_command(remove_cmd).expect("exec remove");
    let after_remove = TabsDialogState::from_session(&session);
    assert_eq!(after_remove.stops.len(), 1);
    assert_eq!(after_remove.stops[0].position_twips, 720);

    let mut clear_tabs = after_remove;
    clear_tabs.clear_all();
    session
        .execute_command(clear_tabs.to_command().expect("clear cmd"))
        .expect("exec clear");
    assert!(TabsDialogState::from_session(&session).stops.is_empty());

    // C1: Bookmark delete sends `insert.deleteBookmark` and removes bookmark.
    let mut bm = super::super::BookmarkDialogState {
        name: "KeepMe".to_owned(),
        ..super::super::BookmarkDialogState::default()
    };
    session
        .execute_command(bm.add_command(cat).expect("add KeepMe"))
        .expect("exec KeepMe");
    bm.name = "DropMe".to_owned();
    session
        .execute_command(bm.add_command(cat).expect("add DropMe"))
        .expect("exec DropMe");
    let mut bm_loaded = super::super::BookmarkDialogState::from_session(&session);
    bm_loaded.selected = Some("DropMe".to_owned());
    let del_cmd = bm_loaded.delete_command().expect("delete cmd");
    assert_eq!(del_cmd.command.as_str(), "insert.deleteBookmark");
    session.execute_command(del_cmd).expect("exec delete bm");
    let bm_after = super::super::BookmarkDialogState::from_session(&session);
    assert_eq!(bm_after.existing, vec!["KeepMe".to_owned()]);
    let empty_bm = super::super::BookmarkDialogState::default();
    assert!(empty_bm.delete_command().is_none());

    // I5: Table column widths inspected from w:tblGrid and applied via table.columnWidths.
    assert!(!TablePropertiesDialogState::from_session(&session).has_table);
    let ins_tbl = InsertTableDialogState {
        rows_text: "2".to_owned(),
        cols_text: "2".to_owned(),
        ..InsertTableDialogState::default()
    };
    session
        .execute_command(ins_tbl.to_command(cat).expect("ins cmd"))
        .expect("exec insert table");
    let mut tbl = TablePropertiesDialogState::from_session(&session);
    assert!(tbl.has_table);
    assert_eq!(tbl.column_count, 2);
    assert!(!tbl.column_widths_pt_text.is_empty());
    tbl.column_widths_pt_text = "180 pt, 288 pt".to_owned();
    let cmds = tbl.validate_and_commands(cat).expect("valid col widths");
    let cw_cmd = cmds
        .iter()
        .find(|c| c.command.as_str() == "table.columnWidths")
        .expect("table.columnWidths emitted");
    assert_eq!(cw_cmd.params["widthsTwips"], json!([3600, 5760]));
    for cmd in cmds {
        session.execute_command(cmd).expect("apply table props");
    }
    let reloaded_tbl = TablePropertiesDialogState::from_session(&session);
    assert_eq!(reloaded_tbl.column_widths_pt_text, "2.5 in, 4 in");

    let mut bad_tbl = reloaded_tbl;
    bad_tbl.column_widths_pt_text = "180".to_owned();
    assert!(bad_tbl.validate_and_commands(cat).is_err());
}

#[test]
fn image_dialog_units_aspect_lock_and_hlink_click() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let inserted = session
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "widthEmu": 2_540_000,
                "heightEmu": 1_270_000
            }),
        ))
        .expect("insert image");
    let did = NodeId(inserted.data["drawingId"].as_u64().expect("drawingId"));
    session
        .execute_command(CommandRequest::new(
            CommandId::new("image.metadata").unwrap(),
            json!({
                "drawingId": did.0,
                "altText": "Banner alt",
                "title": "Banner title",
                "hyperlink": "https://example.org/banner"
            }),
        ))
        .expect("image meta");

    let mut sel = session.selection().clone();
    sel.set_selected_drawing(Some(did));
    session.set_selection(sel).expect("select drawing");

    let mut img = ImageDialogState::from_session(&session);
    assert_eq!(img.width_pt_text, "2.78 in");
    assert_eq!(img.height_pt_text, "1.39 in");
    assert_eq!(img.hyperlink, "https://example.org/banner");
    assert_eq!(img.alt_text, "Banner alt");
    assert_eq!(img.title, "Banner title");

    img.set_unit(ImageDimensionUnit::Pt);
    assert_eq!(img.width_pt_text, "200.16 pt");
    assert_eq!(img.height_pt_text, "100.08 pt");

    // Lock aspect ratio updates paired dimension dynamically.
    assert_eq!(
        img.on_width_text_changed("100 pt".to_owned()).as_deref(),
        Some("50 pt")
    );
    assert_eq!(img.height_pt_text, "50 pt");
    assert_eq!(
        img.on_height_text_changed("75 pt".to_owned()).as_deref(),
        Some("150 pt")
    );
    assert_eq!(img.width_pt_text, "150 pt");

    img.lock_aspect_ratio = false;
    assert_eq!(img.on_width_text_changed("288 pt".to_owned()), None);
    assert_eq!(img.height_pt_text, "75 pt");

    // Unit conversion converts to/from In, Cm, Mm, and Px accurately and keeps command units in EMU.
    assert_image_unit_conversions(&mut img, cat);

    // Unsafe <a:hlinkClick> target in rels is never surfaced into hyperlink input.
    let bytes = session.package().to_bytes().expect("zip bytes");
    let raw_zip = rocx_store::read_zip_bounded(&bytes, &ResourceLimits::DEFAULT).expect("zip");
    let mut patched = Vec::new();
    for entry in raw_zip.entries {
        if entry.raw_zip_name == "word/_rels/document.xml.rels" {
            let s = String::from_utf8(entry.bytes)
                .unwrap()
                .replace("https://example.org/banner", "javascript:alert(1)");
            patched.push((entry.raw_zip_name, s.into_bytes()));
        } else {
            patched.push((entry.raw_zip_name, entry.bytes));
        }
    }
    let borrowed: Vec<(String, &[u8])> = patched
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let bad_bytes = rocx_store::write_zip_deterministic(&borrowed).expect("write zip");
    let (bad_pkg, _) =
        OoxmlPackage::from_bytes(&bad_bytes, &ResourceLimits::DEFAULT).expect("reopen pkg");
    let mut bad_sess =
        EditorSession::from_package(bad_pkg, None, SessionConfig::default()).expect("sess");
    let mut bad_sel = bad_sess.selection().clone();
    bad_sel.set_selected_drawing(Some(did));
    bad_sess.set_selection(bad_sel).expect("select bad");
    let safe_img = ImageDialogState::from_session(&bad_sess);
    assert!(safe_img.hyperlink.is_empty());
}

#[test]
fn image_dialog_decorative_flag_roundtrip() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let inserted = session
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "widthEmu": 1_270_000,
                "heightEmu": 1_270_000
            }),
        ))
        .expect("insert image");
    let did = NodeId(inserted.data["drawingId"].as_u64().expect("drawingId"));
    let mut sel = session.selection().clone();
    sel.set_selected_drawing(Some(did));
    session.set_selection(sel).expect("select drawing");

    let mut img = ImageDialogState::from_session(&session);
    assert!(!img.decorative);
    img.decorative = true;
    img.alt_text = "Kept when disabled".to_owned();
    let cmds = img.validate_and_commands(cat).expect("valid cmds");
    let meta_cmd = cmds
        .iter()
        .find(|c| c.command.as_str() == "image.altText")
        .expect("image.altText command");
    assert_eq!(meta_cmd.params["decorative"], json!(true));

    for req in cmds {
        session.execute_command(req).expect("apply image cmds");
    }
    let reloaded = ImageDialogState::from_session(&session);
    assert!(reloaded.decorative);
    assert_eq!(reloaded.alt_text, "Kept when disabled");

    let mut cleared = reloaded;
    cleared.decorative = false;
    for req in cleared.validate_and_commands(cat).expect("clear cmds") {
        session.execute_command(req).expect("apply cleared cmds");
    }
    assert!(!ImageDialogState::from_session(&session).decorative);
}

#[test]
fn formatting_dialogs_error_validation_edges() {
    let s = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);

    let mut font = FontDialogState::from_session(&s);
    font.size_pt_text = "9999".to_owned();
    assert!(font.validate_and_commands(cat).is_err());
    font.size_pt_text = "12".to_owned();
    font.color_hex = "ZZZ".to_owned();
    assert!(font.validate_and_commands(cat).is_err());

    let mut para = ParagraphDialogState::from_session(&s);
    para.space_before_pt_text = "-5".to_owned();
    assert!(para.validate_and_commands(cat).is_err());

    let mut tabs = TabsDialogState::from_session(&s);
    tabs.position_pt_text = "72 pt".to_owned();
    tabs.set_or_add_stop(cat).expect("add 72");
    tabs.set_or_add_stop(cat).expect("update 72");
    assert_eq!(tabs.stops.len(), 1);
    tabs.position_pt_text = "abc".to_owned();
    assert!(tabs.set_or_add_stop(cat).is_err());
    tabs.remove_selected();
    assert!(tabs.stops.is_empty());
    tabs.position_pt_text = "36 pt".to_owned();
    tabs.set_or_add_stop(cat).unwrap();
    tabs.clear_all();
    assert!(tabs.stops.is_empty());
    assert_eq!(
        tabs.to_command().unwrap().command.as_str(),
        "paragraph.tabs"
    );

    let mut bdr = BordersShadingDialogState::from_session(&s);
    bdr.color_hex = "BAD".to_owned();
    assert!(bdr.validate_and_commands(cat).is_err());

    let mut pg = PageSetupDialogState::from_session(&s);
    pg.select_preset("a4");
    pg.select_orientation("landscape");
    let cmds = pg.validate_and_commands(cat).expect("a4 landscape");
    assert_eq!(cmds.len(), 1);
    assert_eq!(cmds[0].command.as_str(), "section.pageSetupExtended");
    pg.width_in_text = "0.1".to_owned();
    assert!(pg.validate_and_commands(cat).is_err());

    let bad_split = SplitCellDialogState {
        rows_text: "0".to_owned(),
        cols_text: "2".to_owned(),
        validation_error: None,
    };
    assert!(bad_split.to_command(cat).is_err());
}

#[test]
fn image_bookmark_watermark_and_insert_dialog_edges() {
    let mut s = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);

    for unit in [
        ImageDimensionUnit::Mm,
        ImageDimensionUnit::Cm,
        ImageDimensionUnit::Pt,
        ImageDimensionUnit::Px,
        ImageDimensionUnit::In,
    ] {
        let round = unit.convert_from_points(unit.to_points(10.0));
        assert!((round - 10.0).abs() < 0.01);
        assert!(unit.min_value() < unit.max_value());
    }

    let mut empty_bm = super::super::BookmarkDialogState::default();
    assert!(!empty_bm.can_add());
    assert!(empty_bm.delete_command().is_none());
    empty_bm.name = "   ".to_owned();
    assert!(!empty_bm.can_add());
    let mut named_bm = super::super::BookmarkDialogState::from_session(&s);
    named_bm.name = "bad name!".to_owned();
    assert!(named_bm.can_add());
    assert!(named_bm.validate_name(cat).is_err());
    named_bm.name = "a".repeat(41);
    assert!(named_bm.validate_name(cat).is_err());
    named_bm.name = "Valid_BM".to_owned();
    assert!(named_bm.can_add());
    assert!(named_bm.delete_command().is_some());

    let bad_eq = EquationDialogState {
        source_text: "   ".to_owned(),
        ..EquationDialogState::default()
    };
    assert!(bad_eq.to_command(cat).is_err());

    let mut wm = WatermarkDialogState {
        kind: "none".to_owned(),
        ..WatermarkDialogState::default()
    };
    assert_eq!(wm.to_command(cat).unwrap().params["spec"], "none");
    wm.kind = "text".to_owned();
    wm.text = "   ".to_owned();
    assert!(wm.to_command(cat).is_err());

    let bad_tbl_ins = InsertTableDialogState {
        rows_text: "0".to_owned(),
        cols_text: "2".to_owned(),
        ..InsertTableDialogState::default()
    };
    assert!(bad_tbl_ins.to_command(cat).is_err());

    assert_eq!(
        InsertSpecialDialogsState::validate_hyperlink_url("   ", cat).unwrap(),
        None
    );
    let empty_link = HyperlinkDialogState::from_session(&s);
    assert!(empty_link.to_command(cat).is_err());
    let _ = &mut s;
}

#[test]
fn metric_defaults_and_prefill_include_unit_names() {
    use crate::measurement::{LengthUnit, MeasurementSystem};

    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");

    assert_eq!(FontDialogState::default().size_pt_text, "11 pt");
    assert!(
        FontDialogState::from_session(&session)
            .size_pt_text
            .ends_with(" pt")
    );

    let para = ParagraphDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
    assert_eq!(para.indent_unit(), LengthUnit::Cm);
    assert_eq!(
        (
            para.left_indent_pt_text.as_str(),
            para.right_indent_pt_text.as_str(),
            para.special_by_pt_text.as_str(),
        ),
        ("0 cm", "0 cm", "1.27 cm")
    );
    assert_eq!(ParagraphDialogState::default().space_after_pt_text, "8 pt");
    assert_eq!(
        (
            para.space_before_pt_text.as_str(),
            para.space_after_pt_text.as_str(),
        ),
        ("0 pt", "0 pt")
    );

    let tabs = TabsDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
    assert_eq!(tabs.position_pt_text, "1.27 cm");

    let mut pg =
        PageSetupDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
    assert_eq!(
        (
            pg.margin_top_in_text.as_str(),
            pg.margin_bottom_in_text.as_str(),
            pg.margin_left_in_text.as_str(),
            pg.margin_right_in_text.as_str(),
        ),
        ("2.54 cm", "2.54 cm", "2.54 cm", "2.54 cm")
    );
    pg.select_preset("a4");
    assert!(pg.width_in_text.ends_with(" cm"));
    assert!(pg.height_in_text.ends_with(" cm"));

    let tbl =
        TablePropertiesDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
    assert_eq!(tbl.table_width_pt_text, "16.51 cm");

    let img = ImageDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
    assert_eq!(img.unit, ImageDimensionUnit::Cm);
    assert_eq!(
        (
            img.width_pt_text.as_str(),
            img.height_pt_text.as_str(),
            img.rotation_deg_text.as_str(),
            img.crop_left_pct_text.as_str(),
        ),
        ("5.08 cm", "5.08 cm", "0°", "0%")
    );
}

#[test]
fn imperial_defaults_and_prefill_include_unit_names() {
    use crate::measurement::{LengthUnit, MeasurementSystem};

    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");

    let para =
        ParagraphDialogState::from_session_with_system(&session, MeasurementSystem::Imperial);
    assert_eq!(para.indent_unit(), LengthUnit::In);
    assert_eq!(
        (
            para.left_indent_pt_text.as_str(),
            para.right_indent_pt_text.as_str(),
            para.special_by_pt_text.as_str(),
        ),
        ("0 in", "0 in", "0.5 in")
    );

    let tabs = TabsDialogState::from_session_with_system(&session, MeasurementSystem::Imperial);
    assert_eq!(tabs.position_pt_text, "0.5 in");

    let mut pg =
        PageSetupDialogState::from_session_with_system(&session, MeasurementSystem::Imperial);
    assert_eq!(
        (
            pg.margin_top_in_text.as_str(),
            pg.margin_bottom_in_text.as_str(),
            pg.margin_left_in_text.as_str(),
            pg.margin_right_in_text.as_str(),
        ),
        ("1 in", "1 in", "1 in", "1 in")
    );
    pg.select_preset("a4");
    assert!(pg.width_in_text.ends_with(" in"));
    assert!(pg.height_in_text.ends_with(" in"));

    let tbl =
        TablePropertiesDialogState::from_session_with_system(&session, MeasurementSystem::Imperial);
    assert_eq!(tbl.table_width_pt_text, "6.5 in");

    let img = ImageDialogState::from_session_with_system(&session, MeasurementSystem::Imperial);
    assert_eq!(img.unit, ImageDimensionUnit::In);
    assert_eq!(
        (img.width_pt_text.as_str(), img.height_pt_text.as_str()),
        ("2 in", "2 in")
    );
}

#[test]
fn dialogs_evaluate_mixed_unit_calculations_and_reject_invalid_expressions() {
    use crate::measurement::MeasurementSystem;

    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);

    let mut font = FontDialogState::from_session(&session);
    font.size_pt_text = "10 pt + 8 px".to_owned();
    let font_cmds = font.validate_and_commands(cat).expect("font calc ok");
    assert_eq!(font_cmds[1].params["sizePt"], json!(16.0));
    for bad in ["10 pt / 0", "5 furlongs", "2 cm * 3 cm"] {
        font.size_pt_text = bad.to_owned();
        assert!(font.validate_and_commands(cat).is_err(), "{bad} must fail");
    }

    let mut para =
        ParagraphDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
    para.space_before_pt_text = "10 mm - 2 pt".to_owned();
    para.space_after_pt_text = "5 * 2 mm + 1pt".to_owned();
    para.left_indent_pt_text = "1 cm + 5 mm".to_owned();
    para.right_indent_pt_text = "1 in / 2 + 0.5 cm".to_owned();
    para.special_indent = SpecialIndentKind::FirstLine;
    para.special_by_pt_text = "1 cm".to_owned();
    para.line_rule = "exact".to_owned();
    para.line_value_text = "12 pt + 4 px".to_owned();
    let para_cmds = para.validate_and_commands(cat).expect("para calc ok");
    let before_pt = para_cmds[1].params["beforePt"].as_f64().expect("beforePt");
    let after_pt = para_cmds[1].params["afterPt"].as_f64().expect("afterPt");
    assert_eq!(para_cmds[1].params["line"], json!(300.0));
    assert!((before_pt - 26.346_456_69).abs() < 1e-4);
    assert!((after_pt - 29.346_456_69).abs() < 1e-4);
    assert_eq!(para_cmds[2].params["leftTwips"], json!(850));
    assert_eq!(para_cmds[2].params["rightTwips"], json!(1003));
    assert_eq!(para_cmds[2].params["firstLineTwips"], json!(567));

    let mut tabs = TabsDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
    tabs.position_pt_text = "5 * 2 mm + 1pt".to_owned();
    tabs.set_or_add_stop(cat).expect("tabs calc ok");
    assert_eq!(tabs.stops[0].position_twips, 587);
    assert!(tabs.position_pt_text.ends_with(" cm"));
    tabs.position_pt_text = "30 in".to_owned();
    assert!(tabs.set_or_add_stop(cat).is_err());

    let mut pg =
        PageSetupDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
    pg.width_in_text = "20 cm + 10 mm".to_owned();
    pg.margin_top_in_text = "1 in / 2 + 0.5 cm".to_owned();
    let pg_cmds = pg.validate_and_commands(cat).expect("page calc ok");
    assert_eq!(pg_cmds.len(), 1);
    assert_eq!(pg_cmds[0].params["pageWidthTwips"], json!(11_906));
    assert_eq!(pg_cmds[0].params["marginTopTwips"], json!(1_003));

    let mut tbl =
        TablePropertiesDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
    tbl.column_count = 2;
    tbl.initial_column_widths_twips = vec![1000, 1000];
    tbl.table_width_pt_text = "5 * 2 cm".to_owned();
    tbl.column_widths_pt_text = "1 in + 2,54 cm; 10 mm * 2".to_owned();
    let tbl_cmds = tbl.validate_and_commands(cat).expect("table calc ok");
    assert_eq!(tbl_cmds[0].params["widthTwips"], json!(5_669));
    assert_eq!(tbl_cmds[3].command.as_str(), "table.columnWidths");
    assert_eq!(tbl_cmds[3].params["widthsTwips"], json!([2880, 1134]));

    let mut img = ImageDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
    img.drawing_id = Some(1);
    img.width_pt_text = "(1 in + 2.54 cm) / 2".to_owned();
    img.height_pt_text = "16 px * 4".to_owned();
    img.rotation_deg_text = "90° / 2".to_owned();
    img.crop_left_pct_text = "10% + 5%".to_owned();
    let img_cmds = img.validate_and_commands(cat).expect("img calc ok");
    assert_eq!(img_cmds[0].params["widthEmu"], json!(914_400));
    assert_eq!(img_cmds[0].params["heightEmu"], json!(609_600));
    assert_eq!(img_cmds[2].params["rotation60k"], json!(2_700_000));
    assert_eq!(img_cmds[3].params["left"], json!(15_000));
}
