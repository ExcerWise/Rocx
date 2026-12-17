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

    let good_bm = super::BookmarkDialogState {
        name: "SectionOne".to_owned(),
        ..super::BookmarkDialogState::default()
    };
    session
        .execute_command(good_bm.add_command(cat).expect("valid bookmark"))
        .expect("exec bm");
    let bad_bm = super::BookmarkDialogState {
        name: "123Invalid".to_owned(),
        ..super::BookmarkDialogState::default()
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
    let mut bm = super::BookmarkDialogState {
        name: "KeepMe".to_owned(),
        ..super::BookmarkDialogState::default()
    };
    session
        .execute_command(bm.add_command(cat).expect("add KeepMe"))
        .expect("exec KeepMe");
    bm.name = "DropMe".to_owned();
    session
        .execute_command(bm.add_command(cat).expect("add DropMe"))
        .expect("exec DropMe");
    let mut bm_loaded = super::BookmarkDialogState::from_session(&session);
    bm_loaded.selected = Some("DropMe".to_owned());
    let del_cmd = bm_loaded.delete_command().expect("delete cmd");
    assert_eq!(del_cmd.command.as_str(), "insert.deleteBookmark");
    session.execute_command(del_cmd).expect("exec delete bm");
    let bm_after = super::BookmarkDialogState::from_session(&session);
    assert_eq!(bm_after.existing, vec!["KeepMe".to_owned()]);
    let empty_bm = super::BookmarkDialogState::default();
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

    let mut empty_bm = super::BookmarkDialogState::default();
    assert!(!empty_bm.can_add());
    assert!(empty_bm.delete_command().is_none());
    empty_bm.name = "   ".to_owned();
    assert!(!empty_bm.can_add());
    let mut named_bm = super::BookmarkDialogState::from_session(&s);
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

#[test]
fn paste_special_dialog_builds_expected_paste_mode_commands() {
    use super::{PasteSpecialDialogState, PasteSpecialMode};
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
            !super::super::dialog_title_for_kind(&ActiveDialog::PasteSpecial, catalog(Locale::En))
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
    use super::{PasteSpecialDialogState, PasteSpecialMode};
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

    let mut host = super::super::DialogHost::default();
    host.font.letter_spacing_text = "1.5 + 0.5".to_owned();
    host.font.position_text = "-2.5 pt".to_owned();
    assert_eq!(
        super::super::normalize_host_field_on_blur(&mut host, "font.letter_spacing")
            .map(|(v, _)| v),
        Some("2 pt".to_owned())
    );
    assert_eq!(
        super::super::normalize_host_field_on_blur(&mut host, "font.position").map(|(v, _)| v),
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
    st.active_tab = super::FontDialogTab::AdvancedTypography;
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
    use super::TableFormulaDialogState;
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

#[test]
fn locale_table_formula_formats_adapts_to_language_and_allows_custom_format() {
    use super::TableFormulaDialogState;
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

#[test]
fn painted_stroke_patterns_and_dialog_preset_helpers_are_distinct() {
    use super::{
        InsertTableBorderPreset, border_style_stroke_pattern, insert_table_border_preset_icon,
        line_stroke_geometry, shape_dash_stroke_pattern, tab_leader_stroke_pattern,
        underline_stroke_pattern,
    };
    use gpui_kit::assets::IconName;
    use rocx_contracts::ShapeStrokeDash;
    use std::collections::BTreeSet;

    // Underline styles: "none" is None (uses Ban icon), the 5 line styles map to 5 distinct patterns.
    assert_eq!(underline_stroke_pattern("none"), None);
    let ul_patterns: Vec<_> = ["single", "double", "thick", "dotted", "dash"]
        .into_iter()
        .map(|s| underline_stroke_pattern(s).expect("line pattern"))
        .collect();
    let ul_set: BTreeSet<_> = ul_patterns.iter().copied().collect();
    assert_eq!(ul_set.len(), 5);

    // Border styles: all 5 map to 5 distinct patterns.
    let bdr_patterns: Vec<_> = ["single", "double", "dashed", "dotted", "thick"]
        .into_iter()
        .map(border_style_stroke_pattern)
        .collect();
    let bdr_set: BTreeSet<_> = bdr_patterns.iter().copied().collect();
    assert_eq!(bdr_set.len(), 5);

    // Tab leaders: "none" is None, dot/hyphen/underscore map to 3 distinct patterns.
    assert_eq!(tab_leader_stroke_pattern("none"), None);
    let ldr_patterns: Vec<_> = ["dot", "hyphen", "underscore"]
        .into_iter()
        .map(|s| tab_leader_stroke_pattern(s).expect("leader pattern"))
        .collect();
    let ldr_set: BTreeSet<_> = ldr_patterns.iter().copied().collect();
    assert_eq!(ldr_set.len(), 3);

    // Shape stroke dashes: all 4 map to 4 distinct patterns.
    let shp_patterns: Vec<_> = [
        ShapeStrokeDash::Solid,
        ShapeStrokeDash::Dash,
        ShapeStrokeDash::Dot,
        ShapeStrokeDash::DashDot,
    ]
    .into_iter()
    .map(shape_dash_stroke_pattern)
    .collect();
    let shp_set: BTreeSet<_> = shp_patterns.iter().copied().collect();
    assert_eq!(shp_set.len(), 4);

    // Every LineStrokePattern variant produces distinct visual geometry.
    let all_patterns = [
        border_style_stroke_pattern("single"),
        border_style_stroke_pattern("double"),
        border_style_stroke_pattern("thick"),
        border_style_stroke_pattern("dashed"),
        border_style_stroke_pattern("dotted"),
        shape_dash_stroke_pattern(ShapeStrokeDash::DashDot),
        tab_leader_stroke_pattern("underscore").unwrap(),
    ];
    let geom_set: BTreeSet<_> = all_patterns
        .into_iter()
        .map(|p| {
            let g = line_stroke_geometry(p);
            format!("{g:?}")
        })
        .collect();
    assert_eq!(geom_set.len(), 7);

    // Insert table border presets map to distinct icons.
    let i_all = insert_table_border_preset_icon(InsertTableBorderPreset::All);
    let i_box = insert_table_border_preset_icon(InsertTableBorderPreset::Box);
    let i_none = insert_table_border_preset_icon(InsertTableBorderPreset::None);
    assert_eq!(i_all, IconName::Grid2x2);
    assert_eq!(i_box, IconName::Square);
    assert_eq!(i_none, IconName::Ban);
    assert_ne!(i_all, i_box);
    assert_ne!(i_box, i_none);
}

#[test]
fn table_sort_and_convert_dialog_states_hydrate_validate_and_emit_commands() {
    use rocx_contracts::{TableSortDirection, TableSortType};
    use rocx_store::{StoryScope, TransactionOptions, TreeDocOp};

    use super::{ConvertSeparatorKind, ConvertTextTableDialogState, TableSortDialogState};

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    let p0 = session.store().body().index().paragraphs()[0];
    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Item\tQty".to_owned(),
                },
                TreeDocOp::SplitParagraph {
                    paragraph_id: p0,
                    offset: "Item\tQty".len(),
                    tail_style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let p1 = session.store().body().index().paragraphs()[1];
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p1,
                offset: 0,
                text: "Book\t3\tExtra".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    session
        .set_selection(
            rocx_commands::DocumentSelection::new(
                StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id: p1,
                    utf16_offset: 12,
                },
            )
            .unwrap(),
        )
        .unwrap();

    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let mut ctt = ConvertTextTableDialogState::from_session(&session, false);
    assert_eq!(ctt.separator_kind, ConvertSeparatorKind::Tab);
    assert_eq!(ctt.detected_rows, 2);
    assert_eq!(ctt.detected_cols, 3);
    ctt.separator_kind = ConvertSeparatorKind::Paragraph;
    ctt.sync_auto_columns_and_preview();
    assert_eq!(ctt.detected_rows, 2);
    assert_eq!(ctt.detected_cols, 1);
    ctt.column_count_text = "2".to_owned();
    ctt.recompute_preview();
    assert_eq!(ctt.detected_rows, 1);
    assert_eq!(ctt.detected_cols, 2);

    ctt.separator_kind = ConvertSeparatorKind::Other;
    ctt.custom_char_text = String::new();
    assert!(ctt.to_command(cat).is_err());
    ctt.custom_char_text = ";".to_owned();
    ctt.separator_kind = ConvertSeparatorKind::Tab;
    ctt.sync_auto_columns_and_preview();
    let conv_cmd = ctt.to_command(cat).expect("valid convertTextToTable cmd");
    assert_eq!(conv_cmd.command.as_str(), "table.convertTextToTable");
    session.execute_command(conv_cmd).expect("convert runs");

    let mut sort_st = TableSortDialogState::from_session(&session);
    assert_eq!(sort_st.column_count, 3);
    sort_st.has_header_row = true;
    sort_st.case_sensitive = true;
    assert_eq!(sort_st.column_label(0, cat), "Item");
    sort_st.add_level();
    sort_st.add_level();
    assert_eq!(sort_st.active_levels, 3);
    sort_st.remove_level();
    assert_eq!(sort_st.active_levels, 2);
    sort_st.keys[1].sort_type = TableSortType::Number;
    sort_st.keys[1].direction = TableSortDirection::Descending;
    let sort_cmd = sort_st.to_command(cat).expect("valid table.sort cmd");
    assert_eq!(sort_cmd.command.as_str(), "table.sort");
    session.execute_command(sort_cmd).expect("sort runs");

    let to_text_st = ConvertTextTableDialogState::from_session(&session, true);
    let to_text_cmd = to_text_st
        .to_command(cat)
        .expect("valid convertTableToText cmd");
    assert_eq!(to_text_cmd.command.as_str(), "table.convertTableToText");
    session
        .execute_command(to_text_cmd)
        .expect("convert back runs");
}

#[test]
fn multilevel_list_dialog_state_presets_levels_preview_and_routing() {
    use gpui_kit::assets::IconName;

    use crate::chrome_router::dialog_for_slot;
    use crate::state::ActiveDialog;
    use crate::ui::dialogs::formatting_dialogs::MultilevelListDialogState;
    use crate::ui::dialogs::steppers_previews::build_multilevel_list_preview_spec;
    use crate::ui::slot_widgets::slot_icon;

    assert_eq!(
        dialog_for_slot("paragraph.multilevelList"),
        Some(ActiveDialog::MultilevelList)
    );
    assert_eq!(slot_icon("paragraph.multilevelList"), IconName::ListTree);
    assert_eq!(
        slot_icon("paragraph.chapterNumbering"),
        IconName::BookOpenText
    );
    assert_eq!(
        slot_icon("paragraph.restartNumbering"),
        IconName::ListRestart
    );
    assert_eq!(slot_icon("paragraph.continueNumbering"), IconName::ListEnd);

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let mut st = MultilevelListDialogState::from_session(&session);
    st.apply_preset("headingChapter");
    assert!(!st.apply_to_selection);
    assert_eq!(st.levels[0].linked_style_id.as_deref(), Some("Heading1"));
    assert_eq!(st.levels[1].linked_style_id.as_deref(), Some("Heading2"));

    st.select_level(1);
    assert_eq!(st.active_level, 1);
    assert_eq!(st.lvl_text_input, "%1.%2");
    st.start_at_text = "3".to_owned();
    st.list_style_name = "My Chapter List".to_owned();

    let preview = build_multilevel_list_preview_spec(&st);
    assert_eq!(preview.active_level, 1);
    assert_eq!(preview.rows[0].marker, "1");
    assert_eq!(preview.rows[1].marker, "1.3");

    let cmd = st.to_command(cat).expect("valid multilevel command");
    assert_eq!(cmd.command.as_str(), "list.multilevel");
    assert_eq!(cmd.params["styleId"], "MyChapterList");
    session.execute_command(cmd).expect("executes cleanly");
}

#[test]
fn multilevel_dialog_reopen_anonymous_vs_named_list_style() {
    use crate::ui::dialogs::formatting_dialogs::MultilevelListDialogState;
    use rocx_store::{StyleKind, list_styles};

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);

    // 1. Apply an anonymous preset (decimalOutline with w:name="Decimal Outline" and no styleId).
    session
        .execute_command(CommandRequest::new(
            CommandId::new("list.multilevel").unwrap(),
            json!({ "preset": "decimalOutline", "applyToSelection": true }),
        ))
        .expect("apply anonymous preset");

    // Reopening on that anonymous list must NOT populate list_style_name or synthesize a numbering style.
    let reopened_anon = MultilevelListDialogState::from_session(&session);
    assert!(
        reopened_anon.list_style_name.is_empty(),
        "anonymous preset reopen must leave list_style_name empty, got {:?}",
        reopened_anon.list_style_name
    );
    let reconfirm_cmd = reopened_anon.to_command(cat).expect("reconfirm anon");
    assert!(
        reconfirm_cmd.params.get("styleId").is_none(),
        "reconfirming anonymous list must not emit styleId"
    );
    session
        .execute_command(reconfirm_cmd)
        .expect("reconfirm executes");
    assert!(
        !list_styles(session.package())
            .iter()
            .any(|s| s.kind == StyleKind::Numbering),
        "reconfirming anonymous list must not create any <w:style w:type=\"numbering\">"
    );

    // 2. Apply a named list style and reopen -> must preserve name and styleId.
    let mut named_st = MultilevelListDialogState::from_session(&session);
    named_st.apply_preset("legal");
    named_st.list_style_name = "Corporate Legal".to_owned();
    let named_cmd = named_st.to_command(cat).expect("named cmd");
    assert_eq!(named_cmd.params["styleId"], "CorporateLegal");
    session
        .execute_command(named_cmd)
        .expect("apply named list");

    let reopened_named = MultilevelListDialogState::from_session(&session);
    assert_eq!(reopened_named.list_style_name, "Corporate Legal");
    let reconfirm_named = reopened_named.to_command(cat).expect("reconfirm named");
    assert_eq!(reconfirm_named.params["styleId"], "CorporateLegal");
}

#[test]
fn caption_tof_and_cross_reference_dialog_states_preview_validate_and_route() {
    use gpui_kit::assets::IconName;

    use crate::chrome_router::dialog_for_slot;
    use crate::state::ActiveDialog;
    use crate::ui::dialogs::formatting_dialogs::{
        CaptionDialogState, CaptionLabelKind, CrossReferenceDialogState, TableOfFiguresDialogState,
    };
    use crate::ui::keytips::ribbon_slot_keytip;
    use crate::ui::slot_widgets::slot_icon;

    assert_eq!(
        dialog_for_slot("insert.caption"),
        Some(ActiveDialog::Caption)
    );
    assert_eq!(
        dialog_for_slot("insert.tableOfFigures"),
        Some(ActiveDialog::TableOfFigures)
    );
    assert_eq!(
        dialog_for_slot("insert.crossReference"),
        Some(ActiveDialog::CrossReference)
    );
    assert_eq!(slot_icon("insert.caption"), IconName::Tag);
    assert_eq!(
        slot_icon("insert.tableOfFigures"),
        IconName::TableOfContents
    );
    assert_eq!(slot_icon("insert.crossReference"), IconName::Link2);
    assert_eq!(slot_icon("fields.updateAll"), IconName::RotateCw);
    assert_eq!(
        ribbon_slot_keytip("references", "insert.caption"),
        Some("C")
    );
    assert_eq!(
        ribbon_slot_keytip("references", "insert.tableOfFigures"),
        Some("G")
    );
    assert_eq!(
        ribbon_slot_keytip("references", "insert.crossReference"),
        Some("R")
    );
    assert_eq!(
        ribbon_slot_keytip("references", "fields.updateAll"),
        Some("U")
    );

    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let tpl = rocx_store::embedded_default_normal_dotx();
    let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    let mut cap = CaptionDialogState::from_session(&mut session);
    cap.caption_text = "Architecture".to_owned();
    assert_eq!(cap.preview_text(), "Figure 1: Architecture");
    cap.include_chapter_number = true;
    assert_eq!(cap.preview_text(), "Figure 1-1: Architecture");
    cap.label_kind = CaptionLabelKind::Custom;
    cap.custom_label = String::new();
    assert!(cap.to_command(cat).is_err());
    cap.custom_label = "Chart".to_owned();
    let cap_cmd = cap.to_command(cat).expect("valid custom caption");
    session.execute_command(cap_cmd).expect("insert caption");

    let mut tof = TableOfFiguresDialogState::from_session(&mut session);
    assert!(tof.available_labels.contains(&"Chart".to_owned()));
    tof.selected_label = "Chart".to_owned();
    tof.include_label_and_number = false;
    let tof_cmd = tof.to_command().expect("valid tof cmd");
    session.execute_command(tof_cmd).expect("insert tof");

    let mut xref = CrossReferenceDialogState::from_session(&mut session);
    xref.set_target_kind("caption", &mut session);
    assert_eq!(xref.targets.len(), 1);
    assert_eq!(xref.selected_index, Some(0));
    assert!(
        xref.valid_insert_as_options()
            .iter()
            .any(|(id, _)| *id == "labelAndNumber")
    );
    xref.insert_as = "labelAndNumber".to_owned();
    let xref_cmd = xref.to_command(cat).expect("valid xref cmd");
    session.execute_command(xref_cmd).expect("insert xref");
    xref.selected_index = None;
    assert!(xref.to_command(cat).is_err());
}

#[test]
fn mark_index_entry_dialog_prefills_validates_and_builds_commands() {
    use crate::ui::dialogs::formatting_dialogs::{IndexEntryOptionMode, MarkIndexEntryDialogState};

    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let tpl = rocx_store::embedded_default_normal_dotx();
    let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Lexical Analysis" }),
        ))
        .unwrap();
    let p0 = session.ordered_selection().start.paragraph_id;
    let part_id = session.package().main_part_id().clone();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.bookmark").unwrap(),
            json!({ "name": "LexRange" }),
        ))
        .unwrap();
    session
        .set_selection(
            rocx_commands::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 7,
                },
            )
            .unwrap(),
        )
        .unwrap();

    let mut xe = MarkIndexEntryDialogState::from_session(&session);
    assert_eq!(xe.main_entry, "Lexical");
    assert!(xe.available_bookmarks.contains(&"LexRange".to_owned()));
    xe.bold_page = true;
    xe.italic_page = true;
    let mark_one = xe.to_command(false, cat).expect("valid single XE cmd");
    assert_eq!(mark_one.command.as_str(), "insert.markIndexEntry");
    assert_eq!(mark_one.params["markAll"], false);
    assert_eq!(mark_one.params["bold"], true);
    session.execute_command(mark_one).expect("execute XE");

    xe.option_mode = IndexEntryOptionMode::CrossReference;
    xe.cross_ref_text = "See ".to_owned();
    assert!(xe.to_command(false, cat).is_err());
    xe.cross_ref_text = "See Tokenizer".to_owned();
    let mark_all_cmd = xe.to_command(true, cat).expect("valid Mark All cmd");
    assert_eq!(mark_all_cmd.params["markAll"], true);
    assert_eq!(mark_all_cmd.params["crossRef"], "See Tokenizer");

    xe.option_mode = IndexEntryOptionMode::BookmarkRange;
    xe.selected_bookmark = None;
    assert!(xe.to_command(false, cat).is_err());
    xe.main_entry = String::new();
    assert!(xe.to_command(false, cat).is_err());
}

#[test]
fn mark_toc_entry_dialog_prefills_validates_and_dispatches_with_undo() {
    use rocx_commands::slot_state;
    use rocx_layout::fields::{FieldKind, parse_field_instruction};

    use crate::chrome_router::dialog_for_slot;
    use crate::state::ActiveDialog;
    use crate::ui::dialogs::formatting_dialogs::MarkTocEntryDialogState;
    use crate::ui::object_navigator::scan_body_field_instructions;

    assert_eq!(
        dialog_for_slot("insert.markTcEntry"),
        Some(ActiveDialog::MarkTocEntry)
    );

    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let tpl = rocx_store::embedded_default_normal_dotx();
    let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    assert!(slot_state(&session, "insert.markTcEntry").enabled);

    // Collapsed caret prefills empty entry_text with identifier "C" and level 1.
    let collapsed = MarkTocEntryDialogState::from_session(&session);
    assert_eq!(collapsed.entry_text, "");
    assert_eq!(collapsed.identifier, "C");
    assert_eq!(collapsed.level, 1);
    assert!(collapsed.to_command(cat).is_err());

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Executive Summary" }),
        ))
        .unwrap();
    let p0 = session.ordered_selection().start.paragraph_id;
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(
            rocx_commands::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 9,
                },
            )
            .unwrap(),
        )
        .unwrap();

    let mut tc = MarkTocEntryDialogState::from_session(&session);
    assert_eq!(tc.entry_text, "Executive");
    tc.step_level(false);
    assert_eq!(tc.level, 1);
    tc.set_level(3);
    assert_eq!(tc.level, 3);
    tc.step_level(true);
    assert_eq!(tc.level, 4);
    tc.set_level(99);
    assert_eq!(tc.level, 9);
    tc.set_level(2);

    tc.identifier = "12".to_owned();
    assert!(tc.to_command(cat).is_err());
    tc.identifier = String::new();
    assert!(tc.to_command(cat).is_err());
    tc.identifier = "f".to_owned();

    let cmd = tc.to_command(cat).expect("valid TC command");
    assert_eq!(cmd.command.as_str(), "insert.markTcEntry");
    assert_eq!(cmd.params["text"], "Executive");
    assert_eq!(cmd.params["level"], 2);
    assert_eq!(cmd.params["identifier"], "F");

    session.execute_command(cmd).expect("execute markTcEntry");
    let instrs = scan_body_field_instructions(session.package().main_part());
    assert!(instrs.iter().any(|(_, i)| matches!(
        parse_field_instruction(i),
        FieldKind::Tc { ref text, level: 2, identifier: Some(ref id), .. }
        if text == "Executive" && id == "F"
    )));

    let undo_change = session.undo().unwrap();
    assert!(undo_change.to_revision > undo_change.from_revision);
    let instrs_after_undo = scan_body_field_instructions(session.package().main_part());
    assert!(instrs_after_undo.is_empty());
}

#[test]
fn insert_index_dialog_routes_icons_keytips_previews_and_validates() {
    use gpui_kit::assets::IconName;

    use crate::chrome_router::dialog_for_slot;
    use crate::native_io::{FileDialogKind, file_filters_for_kind};
    use crate::state::ActiveDialog;
    use crate::ui::dialogs::formatting_dialogs::InsertIndexDialogState;
    use crate::ui::keytips::ribbon_slot_keytip;
    use crate::ui::slot_widgets::slot_icon;

    assert_eq!(
        dialog_for_slot("insert.markIndexEntry"),
        Some(ActiveDialog::MarkIndexEntry)
    );
    assert_eq!(
        dialog_for_slot("insert.index"),
        Some(ActiveDialog::InsertIndex)
    );
    assert_eq!(slot_icon("insert.markIndexEntry"), IconName::BookMarked);
    assert_eq!(slot_icon("insert.index"), IconName::ListTree);
    assert_eq!(slot_icon("index.applyConcordance"), IconName::ScanSearch);
    assert_eq!(
        ribbon_slot_keytip("references", "insert.markIndexEntry"),
        Some("M")
    );
    assert_eq!(ribbon_slot_keytip("references", "insert.index"), Some("X"));
    assert_eq!(
        ribbon_slot_keytip("references", "index.applyConcordance"),
        Some("A")
    );
    assert_eq!(
        file_filters_for_kind(FileDialogKind::Concordance)[0].extensions,
        &["txt", "tsv"]
    );

    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let tpl = rocx_store::embedded_default_normal_dotx();
    let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.markIndexEntry").unwrap(),
            json!({ "mainEntry": "Lexical" }),
        ))
        .unwrap();

    let mut idx = InsertIndexDialogState::from_session(&mut session);
    assert_eq!(idx.columns_clamped(), 2);
    assert!(idx.preview_rows.iter().any(|r| r.is_heading));
    idx.heading_letter = false;
    idx.run_in = true;
    idx.columns_text = "3".to_owned();
    idx.recompute_preview();
    assert!(!idx.preview_rows.iter().any(|r| r.is_heading));
    assert!(idx.preview_rows.iter().any(|r| r.text.contains("Lexical")));

    idx.columns_text = "5".to_owned();
    assert!(idx.to_command(cat).is_err());
    idx.columns_text = "0".to_owned();
    assert!(idx.to_command(cat).is_err());
    idx.columns_text = "3".to_owned();
    let idx_cmd = idx.to_command(cat).expect("valid insert.index");
    assert_eq!(idx_cmd.command.as_str(), "insert.index");
    assert_eq!(idx_cmd.params["columns"], 3);
    assert_eq!(idx_cmd.params["runIn"], true);
    assert_eq!(idx_cmd.params["headingLetter"], false);
    session
        .execute_command(idx_cmd)
        .expect("execute insert.index");
}

#[test]
fn bibliography_dialogs_manage_sources_insert_citation_and_style_dropdown_roundtrip() {
    use gpui_kit::assets::IconName;

    use crate::chrome_router::dialog_for_slot;
    use crate::state::ActiveDialog;
    use crate::ui::dialogs::formatting_dialogs::{
        InsertCitationDialogState, ManageSourcesDialogState,
    };
    use crate::ui::keytips::ribbon_slot_keytip;
    use crate::ui::slot_widgets::slot_icon;

    assert_eq!(
        dialog_for_slot("bibliography.manageSources"),
        Some(ActiveDialog::ManageSources)
    );
    assert_eq!(
        dialog_for_slot("bibliography.insertCitation"),
        Some(ActiveDialog::InsertCitation)
    );
    assert_eq!(
        slot_icon("bibliography.insertCitation"),
        IconName::BookOpenText
    );
    assert_eq!(slot_icon("bibliography.manageSources"), IconName::BookOpen);
    assert_eq!(slot_icon("bibliography.style"), IconName::SwatchBook);
    assert_eq!(
        slot_icon("bibliography.insertBibliography"),
        IconName::TextQuote
    );
    assert_eq!(
        ribbon_slot_keytip("references", "bibliography.insertCitation"),
        Some("I")
    );
    assert_eq!(
        ribbon_slot_keytip("references", "bibliography.manageSources"),
        Some("S")
    );
    assert_eq!(
        ribbon_slot_keytip("references", "bibliography.style"),
        Some("Y")
    );
    assert_eq!(
        ribbon_slot_keytip("references", "bibliography.insertBibliography"),
        Some("B")
    );

    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let tpl = rocx_store::embedded_default_normal_dotx();
    let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    let mut mgr = ManageSourcesDialogState::from_session(&session);
    assert!(mgr.upsert_command(cat).is_err(), "empty tag rejected");

    mgr.tag = "Knuth97".to_owned();
    mgr.source_type = rocx_store::BibSourceType::Book;
    mgr.title = "The Art of Computer Programming".to_owned();
    mgr.author_first = "Donald".to_owned();
    mgr.author_last = "Knuth".to_owned();
    mgr.year = "1997".to_owned();
    mgr.publisher = "Addison-Wesley".to_owned();
    mgr.url = "javascript:alert(1)".to_owned();
    assert!(mgr.upsert_command(cat).is_err(), "unsafe URL rejected");
    mgr.url = "https://example.org/taocp".to_owned();

    let (inline_apa, bib_apa) = mgr.live_previews();
    assert_eq!(inline_apa, "(Knuth, 1997)");
    assert!(bib_apa.contains("Knuth"));

    let up_cmd = mgr.upsert_command(cat).expect("valid upsert");
    session.execute_command(up_cmd).expect("upsert source");
    session
        .execute_command(ManageSourcesDialogState::set_style_command(
            rocx_contracts::CitationStyle::Ieee,
        ))
        .expect("set IEEE style");

    let mut cite = InsertCitationDialogState::from_session(&mut session);
    assert_eq!(cite.sources.len(), 1);
    assert_eq!(cite.selected_tag.as_deref(), Some("Knuth97"));
    cite.pages = "42".to_owned();
    assert_eq!(cite.live_preview(), "[1, p. 42]");

    let cite_cmd = cite.to_command(cat).expect("valid insertCitation");
    session
        .execute_command(cite_cmd)
        .expect("exec insertCitation");

    // Deleting from ManageSources removes the source cleanly.
    mgr.refresh_from_session(&session, Some("Knuth97"));
    assert_eq!(mgr.selected_style, rocx_contracts::CitationStyle::Ieee);
    let del_cmd = mgr.delete_selected_command().expect("delete cmd");
    session.execute_command(del_cmd).expect("exec delete");
    mgr.refresh_from_session(&session, None);
    assert!(mgr.sources.is_empty());
}

#[test]
fn manage_sources_preserves_multi_authors_and_insert_preview_skips_unknown_ieee_tags() {
    use crate::ui::dialogs::cmd_req;
    use crate::ui::dialogs::formatting_dialogs::{
        InsertCitationDialogState, ManageSourcesDialogState,
    };

    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let tpl = rocx_store::embedded_default_normal_dotx();
    let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    let multi_src = rocx_store::BibSource {
        tag: "Team24".to_owned(),
        source_type: rocx_store::BibSourceType::JournalArticle,
        title: "Original Title".to_owned(),
        authors: vec![
            rocx_store::BibAuthor {
                first: "Alice".to_owned(),
                middle: String::new(),
                last: "One".to_owned(),
                corporate: None,
            },
            rocx_store::BibAuthor {
                first: "Bob".to_owned(),
                middle: "M.".to_owned(),
                last: "Two".to_owned(),
                corporate: None,
            },
            rocx_store::BibAuthor {
                first: "Carol".to_owned(),
                middle: String::new(),
                last: "Three".to_owned(),
                corporate: None,
            },
        ],
        year: "2024".to_owned(),
        journal_name: "J. Systems".to_owned(),
        ..rocx_store::BibSource::default()
    };
    session
        .execute_command(cmd_req(
            "bibliography.upsertSource",
            json!({
                "tag": multi_src.tag,
                "sourceType": multi_src.source_type.as_ooxml_str(),
                "title": multi_src.title,
                "authors": [
                    { "first": "Alice", "middle": "", "last": "One" },
                    { "first": "Bob", "middle": "M.", "last": "Two" },
                    { "first": "Carol", "middle": "", "last": "Three" },
                ],
                "year": multi_src.year,
                "journalName": multi_src.journal_name,
            }),
        ))
        .expect("upsert 3-author source");

    let mut mgr = ManageSourcesDialogState::from_session(&session);
    assert_eq!(mgr.selected_tag.as_deref(), Some("Team24"));
    mgr.title = "Edited Title".to_owned();
    mgr.year = "2025".to_owned();
    let save_cmd = mgr.upsert_command(cat).expect("upsert edited source");
    session
        .execute_command(save_cmd)
        .expect("exec edited upsert");

    let bib = rocx_store::read_bibliography_from_package(session.package());
    let saved = bib.sources.get("Team24").expect("Team24 present");
    assert_eq!(saved.title, "Edited Title");
    assert_eq!(saved.year, "2025");
    assert_eq!(
        saved.authors, multi_src.authors,
        "all 3 authors must survive edit in ManageSourcesDialogState"
    );

    // New source form reset must clear any cached trailing authors.
    mgr.clear_form_for_new();
    mgr.tag = "Solo25".to_owned();
    mgr.title = "Solo Paper".to_owned();
    mgr.author_first = "Dan".to_owned();
    mgr.author_last = "Solo".to_owned();
    mgr.year = "2025".to_owned();
    let solo_cmd = mgr.upsert_command(cat).expect("upsert solo");
    session.execute_command(solo_cmd).expect("exec solo");
    let bib2 = rocx_store::read_bibliography_from_package(session.package());
    assert_eq!(bib2.sources["Solo25"].authors.len(), 1);

    // InsertCitationDialogState preview must skip deleted/unknown tags when computing IEEE indices.
    let solo_src = bib2.sources["Solo25"].clone();
    let preview_state = InsertCitationDialogState {
        sources: vec![saved.clone(), solo_src],
        selected_style: rocx_contracts::CitationStyle::Ieee,
        cited_tags: vec!["DeletedTag".to_owned(), "Team24".to_owned()],
        search_query: String::new(),
        selected_tag: Some("Team24".to_owned()),
        pages: String::new(),
        suppress_author: false,
        suppress_year: false,
        suppress_title: false,
        validation_error: None,
    };
    assert_eq!(preview_state.live_preview(), "[1]");
    let mut next_cite = preview_state;
    next_cite.selected_tag = Some("Solo25".to_owned());
    assert_eq!(next_cite.live_preview(), "[2]");
}

#[test]
fn master_document_dialog_state_reorders_unlinks_and_computes_relative_paths() {
    use crate::ui::dialogs::cmd_req;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("rocx_master_dlg_{}_{nanos}", std::process::id()));
    let sub_dir = dir.join("chapters");
    std::fs::create_dir_all(&sub_dir).unwrap();
    let ch1 = sub_dir.join("ch1.docx");
    let ch2 = sub_dir.join("ch2.docx");
    let master = dir.join("book.docx");
    for path in [&ch1, &ch2] {
        let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
        s.execute_command(cmd_req(
            "edit.insertText",
            json!({ "text": "Chapter body" }),
        ))
        .unwrap();
        std::fs::write(path, s.package().to_bytes().unwrap()).unwrap();
    }

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(cmd_req(
            "file.saveAs",
            json!({ "path": master.to_string_lossy() }),
        ))
        .unwrap();
    let rel1 = super::MasterDocumentDialogState::format_picked_chapter_target(&session, &ch1);
    let rel2 = super::MasterDocumentDialogState::format_picked_chapter_target(&session, &ch2);
    assert_eq!(rel1, "chapters/ch1.docx");
    assert_eq!(rel2, "chapters/ch2.docx");

    session
        .execute_command(cmd_req(
            "master.insertSubDocument",
            json!({ "targetPath": rel1 }),
        ))
        .unwrap();
    session
        .execute_command(cmd_req(
            "master.insertSubDocument",
            json!({ "targetPath": rel2 }),
        ))
        .unwrap();

    let mut st = super::MasterDocumentDialogState::from_session(&session);
    assert_eq!(st.subdocs.len(), 2);
    assert!(!st.can_move_up());
    assert!(st.can_move_down());

    let (down_cmd, moved_rid) = st.reorder_step_command(1).expect("move down");
    session.execute_command(down_cmd).unwrap();
    st.refresh_from_session(&session, Some(&moved_rid));
    assert_eq!(st.subdocs[1].target_path, "chapters/ch1.docx");
    assert!(st.can_move_up());

    let rm_cmd = st.remove_link_command().expect("remove link");
    session.execute_command(rm_cmd).unwrap();
    st.refresh_from_session(&session, None);
    assert_eq!(st.subdocs.len(), 1);

    let compile_cmd = st.compile_book_command();
    let out = session.execute_command(compile_cmd).unwrap();
    assert_eq!(out.data["chapterCount"], json!(1));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn master_document_batch_insert_handles_multiple_chapters_partial_errors_and_limit() {
    use crate::ui::dialogs::cmd_req;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir =
        std::env::temp_dir().join(format!("rocx_master_batch_{}_{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ch1 = dir.join("ch1.docx");
    let ch2 = dir.join("ch2.docx");
    let master = dir.join("book.docx");
    for path in [&ch1, &ch2] {
        let s = EditorSession::new_blank(SessionConfig::default()).unwrap();
        std::fs::write(path, s.package().to_bytes().unwrap()).unwrap();
    }
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(cmd_req(
            "file.saveAs",
            json!({ "path": master.to_string_lossy() }),
        ))
        .unwrap();

    let mut st = super::MasterDocumentDialogState::from_session(&session);
    // Batch with 2 valid chapters + 1 invalid extension path (which fails)
    let bad_ext = dir.join("notes.txt");
    let inserted = super::insert_picked_master_subdocs_batch(
        &mut session,
        &mut st,
        &[ch1.clone(), bad_ext, ch2.clone()],
    );
    assert_eq!(inserted, 2);
    assert_eq!(st.subdocs.len(), 2);
    assert!(st.selected_rel_id.is_some());
    assert!(st.status_summary.is_some());
    assert!(st.validation_error.is_some());

    // Empty batch is a safe no-op.
    assert_eq!(
        super::insert_picked_master_subdocs_batch(&mut session, &mut st, &[]),
        0
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn master_document_dialog_supports_parent_relative_uri_cursor_insert_multiselect_lock_and_expand() {
    use rocx_commands::DocumentSelection;
    use rocx_layout::CaretPosition;
    use rocx_store::{StoryScope, list_master_subdocs};

    use crate::ui::dialogs::cmd_req;

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("rocx_master_w3_{}_{nanos}", std::process::id()));
    let vol_dir = dir.join("vol1");
    let shared_dir = dir.join("shared docs");
    std::fs::create_dir_all(&vol_dir).unwrap();
    std::fs::create_dir_all(&shared_dir).unwrap();

    let ch_a = shared_dir.join("Chapter A.docx");
    let ch_b = vol_dir.join("Chapter B.docx");
    let master = vol_dir.join("book.docx");
    for (path, text) in [(&ch_a, "Alpha text"), (&ch_b, "Beta text")] {
        let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
        s.execute_command(cmd_req("edit.insertText", json!({ "text": text })))
            .unwrap();
        std::fs::write(path, s.package().to_bytes().unwrap()).unwrap();
    }

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(cmd_req("edit.insertText", json!({ "text": "Lead" })))
        .unwrap();
    session
        .execute_command(cmd_req("edit.splitParagraph", json!({})))
        .unwrap();
    session
        .execute_command(cmd_req("edit.insertText", json!({ "text": "Tail" })))
        .unwrap();
    session
        .execute_command(cmd_req(
            "file.saveAs",
            json!({ "path": master.to_string_lossy() }),
        ))
        .unwrap();

    // 1. Relative target path computation with `../` + `%20` URI encoding.
    let rel_a = super::MasterDocumentDialogState::format_picked_chapter_target(&session, &ch_a);
    assert_eq!(rel_a, "../shared%20docs/Chapter%20A.docx");
    let rel_b = super::MasterDocumentDialogState::format_picked_chapter_target(&session, &ch_b);
    assert_eq!(rel_b, "Chapter%20B.docx");

    // 2. Capture cursor anchor on first paragraph ("Lead") and batch-insert at cursor.
    let paras = session.store().body().index().paragraphs().to_vec();
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: paras[0],
                utf16_offset: 0,
            },
        ))
        .unwrap();

    let mut st = super::MasterDocumentDialogState::from_session(&session);
    assert_eq!(st.insert_after_block_id, Some(paras[0]));
    let inserted = super::insert_picked_master_subdocs_batch(
        &mut session,
        &mut st,
        &[ch_a.clone(), ch_b.clone()],
    );
    assert_eq!(inserted, 2);
    let listed = list_master_subdocs(session.package());
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].target_path, "../shared%20docs/Chapter%20A.docx");
    assert_eq!(listed[1].target_path, "Chapter%20B.docx");
    // Both subdocuments must appear BEFORE the trailing paragraph ("Tail").
    let body_paras = session.store().body().index().paragraphs().to_vec();
    assert_eq!(body_paras.last().copied(), Some(paras[1]));

    // 3. Multi-select + lock blocks merge until unlocked.
    let rid_a = st.subdocs[0].rel_id.clone();
    let rid_b = st.subdocs[1].rel_id.clone();
    st.select_row(&rid_a, false, false);
    st.select_row(&rid_b, false, true);
    assert_eq!(st.selected_rel_ids.len(), 2);
    assert!(st.can_merge());

    // Lock first subdoc via toggle_lock_command -> can_merge becomes false.
    st.select_row(&rid_a, false, false);
    let lock_cmd = st.toggle_lock_command().expect("lock cmd");
    session.execute_command(lock_cmd).unwrap();
    st.refresh_from_session(&session, Some(&rid_a));
    assert!(st.is_selected_locked());
    st.select_row(&rid_b, true, false);
    assert!(!st.can_merge());

    // 4. Expand All populates expanded metadata (locked + dirty), Collapse All restores collapsed.
    let exp_cmd = st.expand_all_command();
    session.execute_command(exp_cmd).unwrap();
    st.refresh_from_session(&session, None);
    assert!(st.expanded);
    assert_eq!(st.subdocs.len(), 2);
    assert!(st.entry_meta(&rid_a).locked);
    assert!(!st.can_move_up());

    let col_cmd = st.collapse_all_command();
    session.execute_command(col_cmd).unwrap();
    st.refresh_from_session(&session, None);
    assert!(!st.expanded);
    assert_eq!(st.subdocs.len(), 2);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn convert_text_table_dialog_fallback_projects_start_text_and_breaks_at_subdoc() {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, REL_TYPE_SUBDOCUMENT, RELS_NS, StoryScope, WML_NS,
        write_zip_deterministic,
    };

    use super::{ConvertSeparatorKind, ConvertTextTableDialogState};

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
                <w:body>
                    <w:p><w:r><w:t>Alpha</w:t><w:tab/><w:t>Beta</w:t></w:r></w:p>
                    <w:subDoc r:id="rIdSub1"/>
                    <w:p><w:r><w:t>Gamma</w:t><w:tab/><w:t>Delta</w:t></w:r></w:p>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                        <w:tr><w:tc><w:p><w:r><w:t>CellPara</w:t></w:r></w:p></w:tc></w:tr>
                    </w:tbl>
                    <w:p/>
                </w:body>
            </w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdSub1" Type="{REL_TYPE_SUBDOCUMENT}" Target="ch1.docx" TargetMode="External"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    let paras = session.store().body().index().paragraphs().to_vec();
    let p_first = paras[0];
    let p_after_subdoc = paras[1];
    let p_in_cell = paras[2];

    // 1. Selection spanning <w:subDoc/> must break at NodeKind::SubDoc and only include p_first.
    session
        .set_selection(
            rocx_commands::DocumentSelection::new(
                StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p_first,
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p_after_subdoc,
                    utf16_offset: 2,
                },
            )
            .unwrap(),
        )
        .unwrap();
    let subdoc_st = ConvertTextTableDialogState::from_session(&session, false);
    assert_eq!(subdoc_st.paragraph_ids, vec![p_first]);
    assert_eq!(subdoc_st.detected_rows, 1);
    assert_eq!(subdoc_st.detected_cols, 2);

    // 2. Cross-container selection (body -> cell) must project start_id text via fallback.
    session
        .set_selection(
            rocx_commands::DocumentSelection::new(
                StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p_first,
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id: p_in_cell,
                    utf16_offset: 1,
                },
            )
            .unwrap(),
        )
        .unwrap();
    let fallback_st = ConvertTextTableDialogState::from_session(&session, false);
    assert_eq!(fallback_st.paragraph_ids, vec![p_first]);
    assert_eq!(fallback_st.paragraph_texts, vec!["Alpha\tBeta".to_owned()]);
    assert_eq!(fallback_st.separator_kind, ConvertSeparatorKind::Tab);
    assert_eq!(fallback_st.detected_cols, 2);
}

#[test]
fn compress_image_dialog_state_validates_previews_and_builds_command() {
    use image::{ImageBuffer, ImageFormat, Rgba};
    use rocx_contracts::{ImageCompressionFormat, ImageCompressionPreset};

    use super::CompressImageDialogState;

    let mut big_img = ImageBuffer::<Rgba<u8>, Vec<u8>>::new(640, 480);
    for (x, y, px) in big_img.enumerate_pixels_mut() {
        let a = ((x.wrapping_mul(31) ^ y.wrapping_mul(73)) & 0xFF) as u8;
        let b = ((x.wrapping_mul(17) + y.wrapping_mul(41)) & 0xFF) as u8;
        *px = Rgba([a, b, a ^ b, 255]);
    }
    let mut png_cur = std::io::Cursor::new(Vec::new());
    big_img
        .write_to(&mut png_cur, ImageFormat::Png)
        .expect("encode png");
    let png_bytes = png_cur.into_inner();

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("session");
    let out = session
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").expect("id"),
            json!({
                "bytes": png_bytes,
                "contentType": "image/png",
            }),
        ))
        .expect("insert image");
    let did = NodeId(out.data["drawingId"].as_u64().expect("drawing id"));
    let mut sel = session.selection().clone();
    sel.set_selected_drawing(Some(did));
    session.set_selection(sel).expect("select drawing");

    let cat = catalog(Locale::En);
    let mut st = CompressImageDialogState::from_session(&session);
    assert!(st.has_selected_drawing);
    assert!(st.apply_only_to_selected);
    let preview = st.preview.expect("live preview computed");
    assert_eq!(preview.target_count, 1);
    assert!(preview.saved_bytes() > 0);
    let banner = st.format_preview_banner(cat);
    assert!(!banner.contains("{after}"));

    st.preset = ImageCompressionPreset::Custom;
    st.custom_ppi_text = "3000".to_owned();
    assert!(st.validate_and_commands(cat).is_err());

    st.custom_ppi_text = "96".to_owned();
    st.jpeg_quality_text = "5".to_owned();
    assert!(st.validate_and_commands(cat).is_err());

    st.jpeg_quality_text = "72".to_owned();
    st.format = ImageCompressionFormat::Jpeg;
    st.delete_cropped_areas = true;
    st.apply_only_to_selected = false;
    let cmds = st
        .validate_and_commands(cat)
        .expect("valid compress command");
    assert_eq!(cmds.len(), 1);
    assert_eq!(cmds[0].command.as_str(), "image.compress");
    assert_eq!(cmds[0].params["preset"], "custom");
    assert_eq!(cmds[0].params["targetPpi"], 96);
    assert_eq!(cmds[0].params["jpegQuality"], 72);
    assert_eq!(cmds[0].params["format"], "jpeg");
    assert_eq!(cmds[0].params["deleteCroppedAreas"], true);
    assert_eq!(cmds[0].params["applyToAll"], true);

    // JPEG XL format with selectable compression rate presets & live preview differences.
    st.preset = ImageCompressionPreset::Print220;
    st.format = ImageCompressionFormat::Jxl;
    st.apply_jxl_rate(55);
    st.refresh_preview(&session);
    let jxl_compact_preview = st.preview.expect("jxl compact preview");
    assert_eq!(jxl_compact_preview.target_count, 1);

    st.apply_jxl_rate(90);
    st.refresh_preview(&session);
    let jxl_high_preview = st.preview.expect("jxl high preview");
    assert_eq!(jxl_high_preview.target_count, 1);
    assert!(jxl_compact_preview.compressed_bytes < jxl_high_preview.compressed_bytes);

    let jxl_cmds = st
        .validate_and_commands(cat)
        .expect("valid jxl compress command");
    assert_eq!(jxl_cmds[0].params["format"], "jxl");
    assert_eq!(jxl_cmds[0].params["jxlQuality"], 90);

    st.apply_jxl_rate(100);
    let jxl_lossless_cmds = st
        .validate_and_commands(cat)
        .expect("valid jxl lossless command");
    assert_eq!(jxl_lossless_cmds[0].params["format"], "jxl");
    assert_eq!(jxl_lossless_cmds[0].params["jxlQuality"], 100);
}

#[test]
fn shape_dialogs_and_linked_textbox_canvas_badges_round_trip() {
    use std::sync::Arc;

    use rocx_contracts::{ShapePresetKind, ShapeStrokeDash};
    use rocx_layout::{CropRectFraction, DrawingBox, RgbColor};
    use rocx_store::ShapeVerticalAnchor;

    use crate::ui::canvas_interaction::{
        compute_textbox_badge_geometry, extract_visible_textbox_badges,
    };

    use rocx_contracts::{ShapeTemplateCategory, shape_template_catalog};

    use super::{InsertShapeDialogState, SHAPE_PRESET_COLOR_SWATCHES, ShapePropertiesDialogState};

    // 1. All 9 template categories are populated in the JSON+SVG shape template catalog.
    let shape_catalog = shape_template_catalog();
    assert_eq!(ShapeTemplateCategory::ALL.len(), 9);
    for cat_kind in ShapeTemplateCategory::ALL {
        assert!(
            shape_catalog.by_category(cat_kind).next().is_some(),
            "category {cat_kind:?} must contain at least one template"
        );
    }
    assert!(!SHAPE_PRESET_COLOR_SWATCHES.is_empty());

    let cat = catalog(Locale::En);
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("session");

    // 2. InsertShapeDialogState emits valid `insert.shape` command.
    let insert_st = InsertShapeDialogState {
        preset: ShapePresetKind::Star5,
        fill_hex: Some("ED7D31".to_owned()),
        stroke_hex: Some("AE5A21".to_owned()),
        ..Default::default()
    };
    let insert_cmd = insert_st.to_command(cat).expect("valid insert.shape cmd");
    assert_eq!(insert_cmd.command.as_str(), "insert.shape");
    let shp_res = session.execute_command(insert_cmd).expect("insert shape");
    let shape_id = shp_res.data["drawingId"].as_u64().expect("shape id");

    // Insert two text boxes to test linking via ShapePropertiesDialogState.
    let tb1_res = session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.textBox").expect("id"),
                json!({
                    "widthEmu": 1_828_800,
                    "heightEmu": 457_200,
                    "text": "One two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen"
                }),
            ))
            .expect("insert tb1");
    let tb1_id = NodeId(tb1_res.data["drawingId"].as_u64().expect("tb1 id"));

    let tb2_res = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.textBox").expect("id"),
            json!({
                "widthEmu": 1_828_800,
                "heightEmu": 914_400
            }),
        ))
        .expect("insert tb2");
    let tb2_id = NodeId(tb2_res.data["drawingId"].as_u64().expect("tb2 id"));

    // Select tb1 and load ShapePropertiesDialogState.
    let mut sel = session.selection().clone();
    sel.set_selected_drawing(Some(tb1_id));
    session.set_selection(sel).expect("select tb1");

    let mut props_st = ShapePropertiesDialogState::from_session(&session);
    assert_eq!(props_st.drawing_id, Some(tb1_id.0));
    assert!(props_st.is_textbox);
    assert!(
        props_st
            .available_link_targets
            .iter()
            .any(|(id, _)| *id == tb2_id.0 && *id != shape_id)
            || props_st
                .available_link_targets
                .iter()
                .any(|(id, _)| *id == tb2_id.0)
    );
    props_st.preset = ShapePresetKind::RoundRect;
    props_st.fill_hex_text = "DDEBF7".to_owned();
    props_st.stroke_hex_text = "2F5597".to_owned();
    props_st.stroke_width_pt_text = "2 pt".to_owned();
    props_st.stroke_dash = ShapeStrokeDash::DashDot;
    props_st.vertical_anchor = ShapeVerticalAnchor::Center;
    props_st.margin_left_pt_text = "10 pt".to_owned();
    props_st.selected_link_target_id = Some(tb2_id.0);

    let cmds = props_st
        .validate_and_commands(cat)
        .expect("valid shape properties commands");
    assert!(cmds.iter().any(|c| c.command.as_str() == "shape.style"));
    assert!(
        cmds.iter()
            .any(|c| c.command.as_str() == "shape.linkTextBox")
    );
    for cmd in cmds {
        session
            .execute_command(cmd)
            .expect("execute shape property command");
    }

    // Verify unlink emits `shape.unlinkTextBox`.
    let mut props_linked = ShapePropertiesDialogState::from_session(&session);
    assert!(props_linked.linked_txbx_id.is_some());
    assert_eq!(props_linked.linked_txbx_seq, Some(0));
    props_linked.unlink_requested = true;
    let unlink_cmds = props_linked
        .validate_and_commands(cat)
        .expect("valid unlink commands");
    assert!(
        unlink_cmds
            .iter()
            .any(|c| c.command.as_str() == "shape.unlinkTextBox")
    );

    // 3. Linked-textbox badge geometry computes overflow indicator ONLY when `has_overflow` is true.
    let part_id = session.package().main_part_id().clone();
    let rect = kurbo::Rect::new(72.0, 120.0, 216.0, 156.0);
    let plain_box = DrawingBox {
        node_id: NodeId(shape_id),
        part_id: part_id.clone(),
        embed_rel_id: None,
        rect,
        rotation_deg: 0.0,
        flip_h: false,
        flip_v: false,
        opacity: 1.0,
        crop: CropRectFraction::default(),
        vector_path: None,
        fill_color: Some(RgbColor::new(0x4F, 0x81, 0xBD)),
        stroke_color: None,
        stroke_width_pt: 1.0,
        textbox_blocks: Arc::from([]),
        image_effects: None,
        stroke_dash: ShapeStrokeDash::Solid,
        linked_txbx_id: None,
        linked_txbx_seq: None,
        has_overflow: false,
        diagram_shapes: Arc::from([]),
        attachment_card: None,
        shape_fill: None,
        text_warp: None,
        style_extras: None,
    };
    assert!(compute_textbox_badge_geometry(0, &plain_box, rect, 1.0).is_none());

    let linked_no_overflow = DrawingBox {
        node_id: tb1_id,
        linked_txbx_id: Some(7),
        linked_txbx_seq: Some(0),
        has_overflow: false,
        ..plain_box.clone()
    };
    let badge_ok = compute_textbox_badge_geometry(0, &linked_no_overflow, rect, 1.0)
        .expect("linked badge present");
    assert_eq!(badge_ok.linked_txbx_id, Some(7));
    assert_eq!(badge_ok.linked_txbx_seq, Some(0));
    assert!(badge_ok.chain_badge_rect_pt.is_some());
    assert!(badge_ok.overflow_badge_rect_pt.is_none());

    let linked_with_overflow = DrawingBox {
        has_overflow: true,
        ..linked_no_overflow
    };
    let badge_ov = compute_textbox_badge_geometry(0, &linked_with_overflow, rect, 1.0)
        .expect("overflow badge present");
    assert!(badge_ov.chain_badge_rect_pt.is_some());
    assert!(badge_ov.overflow_badge_rect_pt.is_some());

    let layout = session.ensure_layout().expect("layout").clone();
    let badges = extract_visible_textbox_badges(
        &layout,
        &[0],
        &std::collections::BTreeMap::from([(0usize, (0.0, 792.0))]),
        1.0,
    );
    // After linking above, tb1 had overflowing text; verify layout badge extraction works deterministically.
    assert!(
        badges
            .iter()
            .all(|b| { b.chain_badge_rect_pt.is_some() || b.overflow_badge_rect_pt.is_some() })
    );
}

#[test]
fn shape_gallery_presets_resolve_to_localized_i18n_keys() {
    use rocx_contracts::{ShapeTemplateCategory, shape_template_catalog};

    let cat_en = catalog(Locale::En);
    let cat_de = catalog(Locale::De);
    for cat_kind in ShapeTemplateCategory::ALL {
        let key = cat_kind.label_key();
        let en = cat_en.translate(key);
        let de = cat_de.translate(key);
        assert_ne!(en, key, "missing EN translation for `{key}`");
        assert_ne!(de, key, "missing DE translation for `{key}`");
        assert_ne!(en, de, "DE translation for `{key}` must differ from EN");
    }
    for entry in shape_template_catalog().entries() {
        let label_key = entry.label_key.as_str();
        assert!(
            label_key.starts_with("dialogs.insertShape."),
            "template `{}` must use localized i18n key, found `{label_key}`",
            entry.id
        );
        let en = cat_en.translate(label_key);
        let de = cat_de.translate(label_key);
        assert_ne!(en, label_key, "missing EN translation for `{label_key}`");
        assert_ne!(de, label_key, "missing DE translation for `{label_key}`");
        assert_ne!(
            en, de,
            "DE translation for `{label_key}` must differ from EN"
        );
    }
}

#[test]
fn shape_catalog_and_insert_dialog_template_selection() {
    use rocx_contracts::{ShapePresetKind, shape_template_catalog};

    use super::InsertShapeDialogState;

    let catalog_ref = shape_template_catalog();
    let line_arrow = catalog_ref
        .find_by_id("line_arrow")
        .expect("line_arrow template exists");
    let text_box = catalog_ref
        .find_by_id("text_box")
        .expect("text_box template exists");
    let rect = catalog_ref
        .find_by_id("rect")
        .expect("rect template exists");

    let mut st = InsertShapeDialogState::default();
    st.select_template(line_arrow);
    assert_eq!(st.template_id, "line_arrow");
    assert_eq!(st.preset, ShapePresetKind::Line);
    assert!(st.fill_hex.is_none());
    assert!(st.tail_end.is_some());
    assert!(!st.is_textbox);

    st.select_template(text_box);
    assert!(st.is_textbox);
    let cmd_tb = st.to_command(catalog(Locale::En)).expect("textBox command");
    assert_eq!(cmd_tb.command.as_str(), "insert.shape");
    assert_eq!(cmd_tb.params["isTextbox"], serde_json::json!(true));

    st.select_template(rect);
    assert!(!st.is_textbox);
    assert!(st.fill_hex.is_some());
    let cmd_shp = st.to_command(catalog(Locale::En)).expect("shape command");
    assert_eq!(cmd_shp.command.as_str(), "insert.shape");
    assert_eq!(cmd_shp.params["isTextbox"], serde_json::json!(false));
}

#[test]
fn paragraph_six_tab_dirty_tracking_paddings_and_default_tab_stop_roundtrip() {
    use super::{ParagraphDialogState, ParagraphDialogTab};

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);
    let mut st = ParagraphDialogState::from_session(&session);
    assert_eq!(st.active_tab, ParagraphDialogTab::IndentsAndSpacing);
    assert!(!st.font_dirty);
    assert!(!st.borders_dirty);
    assert!(!st.tabs_dirty);
    assert!(!st.paddings_dirty);
    assert!(!st.default_tab_stop_dirty);

    st.paddings_dirty = true;
    st.pad_top_pt_text = "6 pt".to_owned();
    st.pad_left_pt_text = "8 pt".to_owned();
    st.default_tab_stop_dirty = true;
    st.default_tab_stop_text = "24 pt".to_owned();

    let cmds = st.validate_and_commands(cat).expect("valid commands");
    assert!(
        cmds.iter()
            .any(|c| c.command.as_str() == "paragraph.borders")
    );
    assert!(
        cmds.iter()
            .any(|c| c.command.as_str() == "doc.setDefaultTabStop")
    );
    for cmd in cmds {
        session
            .execute_command(cmd)
            .expect("exec paragraph command");
    }

    let reloaded = ParagraphDialogState::from_session(&session);
    assert_eq!(reloaded.pad_top_pt_text, "6 pt");
    assert_eq!(reloaded.pad_left_pt_text, "8 pt");
    assert!(!reloaded.paddings_dirty);
    assert!(!reloaded.default_tab_stop_dirty);
}

#[test]
fn shape_resize_dialog_uses_shape_title_hides_crop_alt_tabs_and_omits_picture_commands() {
    use crate::state::ActiveDialog;
    use crate::ui::dialogs::dialog_title_for_kind;

    use super::{ImageDialogState, ImageDialogTab, image_dialog_visible_tabs};

    let cat_en = catalog(Locale::En);
    assert_ne!(
        dialog_title_for_kind(&ActiveDialog::ShapeResize, cat_en),
        dialog_title_for_kind(&ActiveDialog::ImageResize, cat_en)
    );
    assert_eq!(
        image_dialog_visible_tabs(true),
        &[ImageDialogTab::SizeAndWrap]
    );
    assert_eq!(
        image_dialog_visible_tabs(false),
        &[
            ImageDialogTab::SizeAndWrap,
            ImageDialogTab::Crop,
            ImageDialogTab::Metadata,
        ]
    );

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let res = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.shape").expect("id"),
            json!({ "preset": "rect", "widthEmu": 914_400, "heightEmu": 457_200 }),
        ))
        .expect("insert shape");
    let shape_id = NodeId(res.data["drawingId"].as_u64().expect("shape id"));
    let mut sel = session.selection().clone();
    sel.set_selected_drawing(Some(shape_id));
    session.set_selection(sel).expect("select shape");

    let mut st = ImageDialogState::from_session(&session);
    assert!(st.is_shape);
    st.width_pt_text = "144 pt".to_owned();
    st.height_pt_text = "72 pt".to_owned();
    st.rotation_deg_text = "30°".to_owned();
    st.crop_left_pct_text = "bad-crop".to_owned();
    st.hyperlink = "javascript:alert(1)".to_owned();

    let cmds = st
        .validate_and_commands(cat_en)
        .expect("shape resize ignores picture-only crop/alt fields");
    let cmd_names: Vec<&str> = cmds.iter().map(|c| c.command.as_str()).collect();
    assert_eq!(
        cmd_names,
        vec!["image.resize", "image.wrap", "image.transform"]
    );
    for cmd in cmds {
        session.execute_command(cmd).expect("exec shape resize cmd");
    }
}

#[test]
fn linked_follower_shape_properties_displays_chain_head_text_and_preserves_head_on_style_edit() {
    use super::ShapePropertiesDialogState;

    let cat = catalog(Locale::En);
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let tb1 = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.textBox").expect("id"),
            json!({
                "widthEmu": 1_828_800,
                "heightEmu": 457_200,
                "text": "Chain line one\nChain line two"
            }),
        ))
        .expect("insert tb1");
    let tb1_id = NodeId(tb1.data["drawingId"].as_u64().expect("tb1 id"));

    let tb2 = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.textBox").expect("id"),
            json!({
                "widthEmu": 1_828_800,
                "heightEmu": 457_200
            }),
        ))
        .expect("insert tb2");
    let tb2_id = NodeId(tb2.data["drawingId"].as_u64().expect("tb2 id"));

    session
        .execute_command(CommandRequest::new(
            CommandId::new("shape.linkTextBox").expect("id"),
            json!({ "sourceDrawingId": tb1_id.0, "targetDrawingId": tb2_id.0 }),
        ))
        .expect("link tb1 -> tb2");

    let mut sel = session.selection().clone();
    sel.set_selected_drawing(Some(tb2_id));
    session.set_selection(sel).expect("select follower tb2");

    let mut st = ShapePropertiesDialogState::from_session(&session);
    assert_eq!(st.linked_txbx_seq, Some(1));
    assert_eq!(st.body_text, "Chain line one\nChain line two");
    assert_eq!(st.initial_body_text, "Chain line one\nChain line two");

    st.fill_hex_text = "DDEBF7".to_owned();
    let cmds = st.validate_and_commands(cat).expect("style cmds");
    assert!(cmds[0].params.get("bodyText").is_none());
    for cmd in cmds {
        session.execute_command(cmd).expect("exec style edit");
    }
    let head_after_style = session
        .execute_command(CommandRequest::new(
            CommandId::new("shape.inspect").expect("id"),
            json!({ "drawingId": tb1_id.0 }),
        ))
        .expect("inspect tb1");
    assert_eq!(
        head_after_style.data["bodyText"].as_str(),
        Some("Chain line one\nChain line two")
    );

    let mut st2 = ShapePropertiesDialogState::from_session(&session);
    st2.body_text = "Updated chain text".to_owned();
    for cmd in st2.validate_and_commands(cat).expect("text edit cmds") {
        session.execute_command(cmd).expect("exec text edit");
    }
    let head_after_text = session
        .execute_command(CommandRequest::new(
            CommandId::new("shape.inspect").expect("id"),
            json!({ "drawingId": tb1_id.0 }),
        ))
        .expect("inspect tb1 after edit");
    assert_eq!(
        head_after_text.data["bodyText"].as_str(),
        Some("Updated chain text")
    );
}

#[test]
fn smartart_commands_and_dialog_tree_ops_round_trip() {
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::{CommandId, SmartArtColorPalette, SmartArtLayoutKind};
    use rocx_i18n::{Locale, catalog};

    use super::{SmartArtDialogState, smartart_layout_card_descriptors};
    use crate::chrome_router::dialog_for_slot;
    use crate::state::ActiveDialog;

    assert_eq!(
        dialog_for_slot("insert.smartArt"),
        Some(ActiveDialog::SmartArt)
    );
    let cat = catalog(Locale::En);
    let descriptors = smartart_layout_card_descriptors(cat);
    assert_eq!(descriptors.len(), 11);
    assert!(descriptors.iter().all(|d| !d.label.trim().is_empty()));
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");

    let mut st = SmartArtDialogState::default();
    assert_eq!(st.nodes.len(), 3);
    let first_id = st.nodes[0].id.clone();
    let second_id = st.nodes[1].id.clone();

    // Demote second node under first node, add child, promote, reorder, and delete.
    st.select_node(&second_id);
    assert!(st.demote());
    assert!(st.add_child());
    let grandchild_id = st.nodes[0].children[0].children[0].id.clone();
    assert!(st.promote());
    assert!(st.move_up());
    assert_eq!(st.nodes[0].children[0].id, grandchild_id);
    assert!(st.move_down());
    assert_eq!(st.nodes[0].children[1].id, grandchild_id);

    st.select_node(&first_id);
    assert!(st.add_sibling());
    assert_eq!(st.nodes.len(), 3);
    assert!(st.delete_selected());
    assert_eq!(st.nodes.len(), 2);

    st.layout = SmartArtLayoutKind::BasicPyramid;
    st.palette = SmartArtColorPalette::Accent3;
    let preview = st
        .render_preview_tile(session.package(), session.fonts(), false, 240, 150)
        .expect("vello_cpu live preview");
    assert_eq!(preview.width_px, 240);
    assert_eq!(preview.height_px, 150);
    let (chunks, _) = preview.pixels.as_chunks::<4>();
    assert!(chunks.iter().any(|&px| px != [255, 255, 255, 255]));

    let cmd = st.to_command(cat).expect("valid smartart command");
    assert_eq!(cmd.command.as_str(), "insert.smartArt");
    let out = session.execute_command(cmd).expect("exec insert.smartArt");
    let did = out.data["drawingId"].as_u64().expect("drawingId");

    // Re-open in edit mode from selected drawing and update via smartArt.update.
    let mut edit_st = SmartArtDialogState::from_session(&session);
    assert_eq!(edit_st.editing_drawing_id, Some(did));
    assert_eq!(edit_st.layout, SmartArtLayoutKind::BasicPyramid);
    edit_st.layout = SmartArtLayoutKind::BasicCycle;
    let update_cmd = edit_st.to_command(cat).expect("valid smartart update cmd");
    assert_eq!(update_cmd.command.as_str(), "smartArt.update");
    session.execute_command(update_cmd).expect("exec update");

    let insp = session
        .execute_command(CommandRequest::new(
            CommandId::new("smartArt.inspect").expect("id"),
            json!({ "drawingId": did }),
        ))
        .expect("inspect");
    assert_eq!(insp.data["layout"].as_str(), Some("basicCycle"));
}

#[test]
fn smartart_dialog_state_bounds_and_edge_cases() {
    use rocx_i18n::{Locale, catalog};
    use rocx_store::{MAX_SMARTART_DEPTH, MAX_SMARTART_LABEL_CHARS, MAX_SMARTART_NODES};

    use super::SmartArtDialogState;

    let cat = catalog(Locale::En);
    let mut st = SmartArtDialogState::default();
    // Root node cannot promote or demote from index 0.
    assert!(!st.promote());
    assert!(!st.demote());
    assert!(!st.move_up());

    // Label editing updates selected node text.
    assert!(st.set_selected_label("Updated Root"));
    assert_eq!(st.nodes[0].label, "Updated Root");
    assert!(!st.set_selected_label("Updated Root"));

    // Hierarchy respects MAX_SMARTART_DEPTH.
    for _ in 1..MAX_SMARTART_DEPTH {
        assert!(st.add_child());
    }
    assert!(!st.add_child());

    // Cannot delete down to 0 root nodes.
    while st.nodes.len() > 1 {
        let last_id = st.nodes.last().expect("root").id.clone();
        st.select_node(&last_id);
        assert!(st.delete_selected());
    }
    let first_id = st.nodes[0].id.clone();
    st.select_node(&first_id);
    assert!(!st.delete_selected());

    // Label length above MAX_SMARTART_LABEL_CHARS fails validation cleanly.
    assert!(st.set_selected_label(&"x".repeat(MAX_SMARTART_LABEL_CHARS + 1)));
    assert!(st.to_command(cat).is_err());

    // Node cap at MAX_SMARTART_NODES.
    let mut capped = SmartArtDialogState::default();
    while capped.add_sibling() {}
    assert_eq!(
        super::smartart_total_nodes(&capped.nodes),
        MAX_SMARTART_NODES
    );
    assert!(!capped.add_child());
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

#[test]
fn equation_editor_dialog_palettes_preview_and_edit_round_trip() {
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::CommandId;
    use rocx_i18n::{Locale, catalog};

    use super::{
        EquationDialogState, EquationInputMode, EquationStructureCategory, EquationSymbolCategory,
    };
    use crate::chrome_router::dialog_for_slot;
    use crate::state::ActiveDialog;

    assert_eq!(
        dialog_for_slot("insert.equation"),
        Some(ActiveDialog::Equation)
    );
    assert_eq!(
        dialog_for_slot("equation.edit"),
        Some(ActiveDialog::Equation)
    );
    assert_all_equation_palette_items_compile_and_localize();

    let cat = catalog(Locale::En);
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");

    let mut st = EquationDialogState::default();
    assert_eq!(st.mode, EquationInputMode::Latex);
    assert!(!st.display);

    let frac_snip = EquationStructureCategory::Fractions.templates()[0].latex;
    st.insert_structure_template(frac_snip);
    assert!(st.source_text.contains(frac_snip));

    let alpha_sym = &EquationSymbolCategory::Greek.items()[0];
    st.insert_symbol(alpha_sym.latex, alpha_sym.glyph);
    assert!(st.source_text.contains(alpha_sym.latex));

    assert_equation_preview_diagnostics(&mut st, &session, cat);

    let ins_cmd = st.to_command(cat).expect("insert command");
    assert_eq!(ins_cmd.command.as_str(), "insert.equation");
    let ins_out = session
        .execute_command(ins_cmd)
        .expect("exec insert.equation");
    let eq_id = ins_out.data["equationId"].as_u64().expect("equationId");

    let mut edit_st =
        EquationDialogState::from_session(&mut session, Some(eq_id), Some("equation.edit"));
    assert_eq!(edit_st.editing_equation_id, Some(eq_id));
    assert!(edit_st.display);
    assert!(!edit_st.source_text.trim().is_empty());

    let tpl_st = EquationDialogState::from_session(&mut session, None, Some("equation.integral"));
    assert_eq!(tpl_st.editing_equation_id, Some(eq_id));
    assert_eq!(
        tpl_st.active_structure_cat,
        EquationStructureCategory::Integrals
    );
    assert!(tpl_st.source_text.contains(r"\int_{a}^{b}"));

    let fresh_st = EquationDialogState::from_session(&mut session, None, Some("insert.equation"));
    assert_eq!(fresh_st.editing_equation_id, None);
    assert!(fresh_st.source_text.is_empty());

    edit_st.source_text = r"\int_{0}^{1} x^{2}\,dx".to_owned();
    edit_st.display = false;
    let upd_cmd = edit_st.to_command(cat).expect("update command");
    assert_eq!(upd_cmd.command.as_str(), "equation.update");
    assert_eq!(upd_cmd.params["equationId"].as_u64(), Some(eq_id));
    session
        .execute_command(upd_cmd)
        .expect("exec equation.update");

    let insp = session
        .execute_command(CommandRequest::new(
            CommandId::new("equation.inspect").expect("id"),
            json!({ "equationId": eq_id }),
        ))
        .expect("inspect updated equation");
    assert_eq!(insp.data["display"].as_bool(), Some(false));
    assert!(
        insp.data["latex"]
            .as_str()
            .is_some_and(|l| l.contains("int"))
    );

    edit_st.mode = EquationInputMode::Linear;
    edit_st.source_text = "a+b=c".to_owned();
    let lin_tile = edit_st
        .render_preview_tile(session.package(), session.fonts(), false, 320, 110)
        .expect("linear preview tile");
    assert_eq!(lin_tile.width_px, 320);
    let lin_cmd = edit_st.to_command(cat).expect("linear update command");
    assert_eq!(lin_cmd.command.as_str(), "equation.update");
    assert_eq!(lin_cmd.params["linearText"].as_str(), Some("a+b=c"));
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

#[test]
fn linear_mode_preserves_display_placement_in_preview_and_commands() {
    use rocx_i18n::{Locale, catalog};

    use super::{EquationDialogState, EquationInputMode};

    let cat = catalog(Locale::En);
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut alloc = rocx_store::NodeIdAllocator::new();

    let mut st = EquationDialogState {
        mode: EquationInputMode::Linear,
        display: true,
        source_text: "a+b=c".to_owned(),
        ..Default::default()
    };
    let para_omml = st
        .compile_preview_omml(&mut alloc)
        .expect("display linear omml");
    assert_eq!(para_omml.local_name.as_ref(), "oMathPara");
    let tile = st
        .render_preview_tile(session.package(), session.fonts(), false, 320, 110)
        .expect("display linear tile");
    assert_eq!(tile.width_px, 320);
    assert!(tile.pixels.iter().skip(3).step_by(4).any(|&a| a > 0));

    st.display = false;
    let inline_omml = st
        .compile_preview_omml(&mut alloc)
        .expect("inline linear omml");
    assert_eq!(inline_omml.local_name.as_ref(), "oMath");
    st.display = true;

    let ins_cmd = st.to_command(cat).expect("linear insert cmd");
    assert_eq!(ins_cmd.command.as_str(), "insert.equation");
    assert_eq!(ins_cmd.params["linearText"].as_str(), Some("a+b=c"));
    assert_eq!(ins_cmd.params["display"].as_bool(), Some(true));

    let eq_id = session
        .execute_command(ins_cmd)
        .expect("exec linear insert")
        .data["equationId"]
        .as_u64()
        .expect("eq_id");
    let insp = eq_test_exec(
        &mut session,
        "equation.inspect",
        json!({ "equationId": eq_id }),
    );
    assert_eq!(insp["display"].as_bool(), Some(true));
    assert!(
        insp["ommlXml"]
            .as_str()
            .is_some_and(|x| x.contains("oMathPara"))
    );

    let mut edit_st =
        EquationDialogState::from_session(&mut session, Some(eq_id), Some("equation.edit"));
    assert_eq!(edit_st.editing_equation_id, Some(eq_id));
    assert!(edit_st.display);

    edit_st.mode = EquationInputMode::Linear;
    edit_st.source_text = "x^2+y^2=r^2".to_owned();
    let upd_cmd = edit_st.to_command(cat).expect("linear display update cmd");
    assert_eq!(upd_cmd.command.as_str(), "equation.update");
    assert_eq!(upd_cmd.params["display"].as_bool(), Some(true));
    session
        .execute_command(upd_cmd)
        .expect("exec linear display update");

    let insp_after = eq_test_exec(
        &mut session,
        "equation.inspect",
        json!({ "equationId": eq_id }),
    );
    assert_eq!(insp_after["display"].as_bool(), Some(true));
    assert!(
        insp_after["ommlXml"]
            .as_str()
            .is_some_and(|x| x.contains("oMathPara"))
    );

    edit_st.display = false;
    let inline_upd = edit_st.to_command(cat).expect("linear inline update cmd");
    assert_eq!(inline_upd.params["display"].as_bool(), Some(false));
    session
        .execute_command(inline_upd)
        .expect("exec linear inline update");

    let insp_inline = eq_test_exec(
        &mut session,
        "equation.inspect",
        json!({ "equationId": eq_id }),
    );
    assert_eq!(insp_inline["display"].as_bool(), Some(false));
    assert!(
        insp_inline["ommlXml"]
            .as_str()
            .is_some_and(|x| !x.contains("oMathPara"))
    );
}

#[test]
fn equation_id_near_caret_resolves_second_equation_in_nested_blocks() {
    use rocx_commands::DocumentSelection;
    use rocx_contracts::{NodeId, PartId};
    use rocx_layout::CaretPosition;
    use rocx_store::{NoteKind, StoryScope};

    // 1. Table cell in main body
    let mut s_tbl = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let tbl = eq_test_exec(&mut s_tbl, "table.insert", json!({ "rows": 2, "cols": 2 }));
    let tbl_id = NodeId(tbl["tableId"].as_u64().expect("tableId"));
    let tbl_elem = rocx_store::ops::find_element_in_part(s_tbl.package().main_part(), tbl_id)
        .expect("tbl elem");
    let mut cell_ps = Vec::new();
    collect_eq_test_p_ids(tbl_elem, &mut cell_ps);
    s_tbl
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: s_tbl.package().main_part_id().clone(),
                paragraph_id: cell_ps[0],
                utf16_offset: 0,
            },
        ))
        .expect("select cell p");
    assert_second_equation_selected_at_caret(&mut s_tbl);

    // 2. Header and footer stories
    for kind in ["header", "footer"] {
        let mut s_hf = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let _ = eq_test_exec(
            &mut s_hf,
            "insert.headerFooter",
            json!({
                "action": "enter",
                "kind": kind,
                "type": "default",
                "sectionIndex": 0,
                "createIfMissing": true
            }),
        );
        assert_second_equation_selected_at_caret(&mut s_hf);
    }

    // 3. Footnote and endnote stories
    for (cmd_id, part_path, note_kind) in [
        ("insert.footnote", "word/footnotes.xml", NoteKind::Footnote),
        ("insert.endnote", "word/endnotes.xml", NoteKind::Endnote),
    ] {
        let mut s_note = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let _ = eq_test_exec(&mut s_note, cmd_id, json!({ "text": "Note: " }));
        let part_id = PartId::new(part_path).expect("part id");
        let part = s_note.package().part(&part_id).expect("notes part");
        let mut note_ps = Vec::new();
        collect_eq_test_p_ids(&part.root, &mut note_ps);
        let note_p = *note_ps.last().expect("user note paragraph");
        s_note
            .set_selection(DocumentSelection::collapsed(
                StoryScope::NotesPart { note_kind },
                CaretPosition {
                    part_id,
                    paragraph_id: note_p,
                    utf16_offset: 0,
                },
            ))
            .expect("select note p");
        assert_second_equation_selected_at_caret(&mut s_note);
    }
}

#[test]
fn barcode_dialog_state_preview_validation_and_round_trip() {
    use super::BarcodeDialogState;
    use crate::measurement::MeasurementSystem;
    use rocx_contracts::{BarcodeSymbology, QrErrorCorrection};

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let mut st =
        BarcodeDialogState::from_session_with_system(&session, MeasurementSystem::Imperial);
    assert!(st.editing_drawing_id.is_none());
    assert_eq!(st.symbology, BarcodeSymbology::QrCode);

    // Live preview tile rasterizes offline for every symbology without fonts.
    let mut drops = Vec::new();
    for sym in [
        BarcodeSymbology::QrCode,
        BarcodeSymbology::Code128,
        BarcodeSymbology::Ean13,
        BarcodeSymbology::Code39,
    ] {
        let _ = st.select_symbology(sym);
        st.refresh_preview_image(session.fonts(), false, 220, 200, cat, &mut drops);
        assert!(
            st.preview_error.is_none(),
            "preview error for {sym:?}: {:?}",
            st.preview_error
        );
        assert!(st.preview_image.is_some(), "missing preview for {sym:?}");
    }
    assert_eq!(drops.len(), 3);

    // Bad EAN-13 check digit clears preview and rejects command.
    st.payload = "4006381333930".to_owned();
    let _ = st.select_symbology(BarcodeSymbology::Ean13);
    st.refresh_preview_image(session.fonts(), false, 220, 200, cat, &mut drops);
    assert!(st.preview_image.is_none());
    assert!(st.preview_error.is_some());
    assert!(st.to_command(cat).is_err());

    // Fix payload, confirm insert.barcode, and re-open from session in edit mode.
    st.payload = "4006381333931".to_owned();
    st.transparent_bg = true;
    let cmd = st.to_command(cat).expect("insert.barcode cmd");
    assert_eq!(cmd.command.as_str(), "insert.barcode");
    let out = session.execute_command(cmd).expect("exec insert.barcode");
    let did = out.data["drawingId"].as_u64().expect("drawingId");

    let mut edit_st =
        BarcodeDialogState::from_session_with_system(&session, MeasurementSystem::Metric);
    assert_eq!(edit_st.editing_drawing_id, Some(did));
    assert_eq!(edit_st.symbology, BarcodeSymbology::Ean13);
    assert_eq!(edit_st.payload, "4006381333931");
    assert!(edit_st.transparent_bg);

    edit_st.symbology = BarcodeSymbology::QrCode;
    edit_st.ec_level = QrErrorCorrection::H;
    edit_st.payload = "UPDATED".to_owned();
    edit_st.transparent_bg = false;
    edit_st.bg_hex_text = "F8FAFC".to_owned();
    let upd_cmd = edit_st.to_command(cat).expect("barcode.update cmd");
    assert_eq!(upd_cmd.command.as_str(), "barcode.update");
    let upd_out = session
        .execute_command(upd_cmd)
        .expect("exec barcode.update");
    assert_eq!(upd_out.data["symbology"].as_str(), Some("qrCode"));
    assert_eq!(upd_out.data["ecLevel"].as_str(), Some("H"));
    assert_eq!(upd_out.data["bgHex"].as_str(), Some("F8FAFC"));

    edit_st.replace_preview_image(None, &mut drops);
}

#[test]
fn media_ole_dialog_state_roundtrips_tabs_sandbox_urls_and_commands() {
    use rocx_commands::{EditorSession, SessionConfig, selected_drawing_is_media_or_ole};
    use rocx_i18n::{Locale, catalog};
    use rocx_store::EmbeddedObjectKind;

    use super::{MediaOleDialogState, MediaOleTab};

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);
    let st = MediaOleDialogState::from_session(&session, MediaOleTab::Ole);
    assert!(st.editing_node_id.is_none());
    assert_eq!(st.active_tab, MediaOleTab::Ole);
    assert!(st.display_as_icon);
    assert!(st.to_commands(cat).is_err());

    let mut st_content = MediaOleDialogState::from_session(&session, MediaOleTab::Ole);
    st_content.ole_path = "report.pdf".to_owned();
    st_content.display_as_icon = false;
    let ole_insert_cmds = st_content.to_commands(cat).expect("ole insert command");
    assert_eq!(ole_insert_cmds[0].command.as_str(), "insert.oleObject");
    assert_eq!(ole_insert_cmds[0].params["displayAsIcon"], json!(false));

    let mut media_st = MediaOleDialogState::from_session(&session, MediaOleTab::Media);
    assert_eq!(media_st.active_tab, MediaOleTab::Media);
    media_st.media_path = "clip.mp4".to_owned();
    media_st.display_label = "Launch Video".to_owned();
    media_st.poster_path = "poster.png".to_owned();
    let cmds = media_st.to_commands(cat).expect("media commands");
    assert_eq!(cmds.len(), 1);
    assert_eq!(cmds[0].command.as_str(), "insert.media");
    assert_eq!(cmds[0].params["posterPath"].as_str(), Some("poster.png"));

    let mut online_st = MediaOleDialogState::from_session(&session, MediaOleTab::Online);
    online_st.online_url = "javascript:alert(1)".to_owned();
    assert!(online_st.to_commands(cat).is_err());
    online_st.online_url = "https://example.com/watch?v=123".to_owned();
    online_st.display_label = "Product Keynote".to_owned();
    let online_cmds = online_st.to_commands(cat).expect("online commands");
    assert_eq!(online_cmds[0].command.as_str(), "insert.media");
    let out = session
        .execute_command(online_cmds.into_iter().next().unwrap())
        .expect("exec online media");
    assert!(selected_drawing_is_media_or_ole(&session));
    let mut edit_online = MediaOleDialogState::from_session(&session, MediaOleTab::Ole);
    assert_eq!(edit_online.active_tab, MediaOleTab::Online);
    assert_eq!(
        edit_online.editing_summary.as_ref().map(|s| s.kind),
        Some(EmbeddedObjectKind::OnlineMedia)
    );
    assert_eq!(out.data["kind"].as_str(), Some("onlineMedia"));
    assert!(edit_online.to_commands(cat).expect("inspect ok").is_empty());

    // Editing online URL/label emits media.update (not a duplicate insert.media).
    edit_online.online_url = "https://media.example.org/watch?v=456".to_owned();
    edit_online.display_label = "Keynote Part 2".to_owned();
    let online_upd_cmds = edit_online.to_commands(cat).expect("online update cmd");
    assert_eq!(online_upd_cmds.len(), 1);
    assert_eq!(online_upd_cmds[0].command.as_str(), "media.update");
    session
        .execute_command(online_upd_cmds.into_iter().next().unwrap())
        .expect("exec online media.update");
    assert_eq!(
        rocx_store::list_embedded_objects(session.package()).len(),
        1
    );
}

#[test]
fn media_ole_dialog_state_edits_existing_local_media_and_ole_in_place() {
    use rocx_commands::{EditorSession, SessionConfig, selected_drawing_is_media_or_ole};
    use rocx_i18n::{Locale, catalog};
    use rocx_store::TreeDocOp;

    use super::{MediaOleDialogState, MediaOleTab};

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);
    let p0 = session.ordered_selection().start.paragraph_id;
    let local_ch = session
        .transact_story(
            rocx_store::StoryScope::Body,
            [TreeDocOp::InsertEmbeddedMedia {
                paragraph_id: p0,
                offset: 0,
                spec: rocx_store::EmbeddedMediaSpec::LocalMedia {
                    filename: "clip.mp4".to_owned(),
                    bytes: b"\x00\x00\x00\x18ftypmp42".to_vec(),
                    label: Some("Original Label".to_owned()),
                    width_emu: None,
                    height_emu: None,
                    poster_image: None,
                    anchor: None,
                },
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert local clip");
    let local_id = local_ch.created_nodes[0];
    let mut sel_local = session.selection().clone();
    sel_local.set_selected_drawing(Some(local_id));
    session.set_selection(sel_local).expect("select local clip");
    let mut edit_local = MediaOleDialogState::from_session(&session, MediaOleTab::Ole);
    assert_eq!(edit_local.active_tab, MediaOleTab::Media);
    assert!(
        edit_local
            .to_commands(cat)
            .expect("unchanged local")
            .is_empty()
    );
    edit_local.display_label = "Updated Clip Title".to_owned();
    let local_upd_cmds = edit_local.to_commands(cat).expect("local update cmd");
    assert_eq!(local_upd_cmds.len(), 1);
    assert_eq!(local_upd_cmds[0].command.as_str(), "media.update");
    assert_eq!(
        local_upd_cmds[0].params["label"],
        json!("Updated Clip Title")
    );
    session
        .execute_command(local_upd_cmds.into_iter().next().unwrap())
        .expect("exec local media.update");
    assert_eq!(
        rocx_store::list_embedded_objects(session.package()).len(),
        1
    );

    let ole_ch = session
        .transact_story(
            rocx_store::StoryScope::Body,
            [TreeDocOp::InsertOleObject {
                paragraph_id: p0,
                offset: 0,
                filename: "budget.pdf".to_owned(),
                bytes: b"%PDF-1.7\n".to_vec(),
                prog_id: None,
                display_as_icon: true,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert pdf");
    let ole_id = ole_ch.created_nodes[0];
    let mut sel = session.selection().clone();
    sel.set_selected_drawing(Some(ole_id));
    session.set_selection(sel).expect("select ole");
    assert!(selected_drawing_is_media_or_ole(&session));
    let mut edit_ole = MediaOleDialogState::from_session(&session, MediaOleTab::Media);
    assert_eq!(edit_ole.active_tab, MediaOleTab::Ole);
    assert_eq!(edit_ole.editing_node_id, Some(ole_id.0));
    assert!(edit_ole.display_as_icon);
    assert!(edit_ole.to_commands(cat).expect("unchanged ole").is_empty());
    edit_ole.display_as_icon = false;
    let ole_upd_cmds = edit_ole.to_commands(cat).expect("ole update cmd");
    assert_eq!(ole_upd_cmds.len(), 1);
    assert_eq!(ole_upd_cmds[0].command.as_str(), "media.update");
    assert_eq!(ole_upd_cmds[0].params["displayAsIcon"], json!(false));
}

#[test]
fn content_control_dialog_validation_rules_and_list_items_editor() {
    use super::{
        ContentControlDialogKind, ContentControlDialogState, ContentControlValidationKind,
    };

    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let cat = catalog(Locale::En);

    let mut st = ContentControlDialogState::from_session(&session, None);
    st.kind = ContentControlDialogKind::PlainText;
    st.validation_kind = ContentControlValidationKind::NumberRange;
    st.val_min_text = "100".to_owned();
    st.val_max_text = "10".to_owned();
    assert!(st.live_validation_error().is_some());
    assert!(st.to_commands(cat).is_err());

    st.val_min_text = "10".to_owned();
    st.val_max_text = "100".to_owned();
    st.sample_value = "5".to_owned();
    assert!(st.live_validation_error().is_some());
    st.sample_value = "50".to_owned();
    assert!(st.live_validation_error().is_none());

    st.validation_kind = ContentControlValidationKind::Regex;
    st.val_pattern = "".to_owned();
    assert!(st.live_validation_error().is_some());
    st.val_pattern = "^[A-Z]{3}$".to_owned();
    st.sample_value = "ab".to_owned();
    assert!(st.live_validation_error().is_some());
    st.sample_value = "XYZ".to_owned();
    assert!(st.live_validation_error().is_none());

    st.kind = ContentControlDialogKind::ComboBox;
    assert!(!super::cc_list_update_button_enabled(&st));
    st.item_display_input = "Alpha".to_owned();
    st.item_value_input = "a".to_owned();
    assert!(st.append_new_item());
    assert!(super::cc_list_update_button_enabled(&st));
    st.item_display_input = "Beta".to_owned();
    st.item_value_input = "".to_owned();
    assert!(st.append_new_item());
    assert_eq!(st.items.len(), 2);
    assert_eq!(st.items[1].value, "Beta");
    assert!(st.move_selected_item(-1));
    assert_eq!(st.items[0].display_text, "Beta");
    st.item_display_input = "Beta Updated".to_owned();
    assert!(st.add_or_update_item());
    assert_eq!(st.items[0].display_text, "Beta Updated");
    assert!(st.remove_selected_item());
    assert_eq!(st.items.len(), 1);
    assert!(st.remove_selected_item());
    assert!(!super::cc_list_update_button_enabled(&st));
}

#[test]
fn content_control_dialog_inserts_all_seven_kinds_and_clears_optional_fields() {
    use super::{ContentControlDialogKind, ContentControlDialogState};
    use rocx_store::{ContentControlLock, list_document_content_controls};

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let cat = catalog(Locale::En);

    for (idx, kind) in ContentControlDialogKind::ALL.iter().copied().enumerate() {
        let mut ins = ContentControlDialogState::from_session(&session, None);
        ins.kind = kind;
        ins.alias = format!("Field {idx}");
        ins.tag = format!("tag_{idx}");
        ins.placeholder = "Type here".to_owned();
        ins.tab_index_text = (idx + 1).to_string();
        ins.lock = ContentControlLock::Unlocked;
        if matches!(
            kind,
            ContentControlDialogKind::DropDownList | ContentControlDialogKind::ComboBox
        ) {
            ins.item_display_input = "One".to_owned();
            ins.item_value_input = "1".to_owned();
            ins.append_new_item();
        }
        if kind == ContentControlDialogKind::Date {
            ins.date_format = "dd/MM/yyyy".to_owned();
            ins.date_locale = "en-GB".to_owned();
        }
        for cmd in ins.to_commands(cat).expect("valid insert commands") {
            session.execute_command(cmd).expect("exec insert");
        }
    }
    let all = list_document_content_controls(session.package());
    assert_eq!(all.len(), 7);

    let target_id = all[0].sdt_id;
    let mut edit = ContentControlDialogState::from_session(&session, Some(target_id));
    assert_eq!(edit.alias, "Field 0");
    assert_eq!(edit.tab_index_text, "1");
    edit.alias.clear();
    edit.tag.clear();
    edit.tab_index_text.clear();
    edit.lock = ContentControlLock::SdtLocked;
    for cmd in edit.to_commands(cat).expect("edit commands") {
        session.execute_command(cmd).expect("exec edit");
    }
    let reloaded = list_document_content_controls(session.package());
    let updated = reloaded
        .iter()
        .find(|c| c.sdt_id == target_id)
        .expect("updated target control");
    assert_eq!(updated.lock, ContentControlLock::SdtLocked);
    assert!(updated.alias.is_none());
    assert!(updated.tag.is_none());
    assert!(updated.tab_index.is_none());
}

#[test]
fn content_control_dialog_reads_and_updates_picture_alt_without_re_upload() {
    use rocx_store::list_document_content_controls;

    use super::{ContentControlDialogKind, ContentControlDialogState};

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let cat = catalog(Locale::En);
    let ins = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({ "kind": "picture", "alias": "Avatar", "inline": false }),
        ))
        .expect("insert picture sdt");
    let sdt_id = rocx_contracts::NodeId(ins.data["sdtId"].as_u64().unwrap());

    let png_bytes: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\nIDATx\x9cc\x00\x01\x00\x00\x05\x00\x01\r\n-\xb4\x00\x00\x00\x00IEND\xaeB`\x82";
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.setContentControlValue").unwrap(),
            json!({
                "sdtId": sdt_id.0,
                "kind": "picture",
                "bytes": png_bytes,
                "contentType": "image/png",
                "altText": "Initial Alt"
            }),
        ))
        .expect("populate picture sdt");

    let mut st = ContentControlDialogState::from_session(&session, Some(sdt_id));
    assert_eq!(st.kind, ContentControlDialogKind::Picture);
    assert_eq!(st.picture_alt, "Initial Alt");
    assert!(st.picture_path.is_empty());

    st.picture_alt = "Updated Alt".to_owned();
    let cmds = st.to_commands(cat).expect("picture alt update commands");
    assert!(
        cmds.iter()
            .any(|c| c.command.as_str() == "insert.setContentControlValue"),
        "expected insert.setContentControlValue for standalone picture_alt edit: {cmds:?}"
    );
    for cmd in cmds {
        session.execute_command(cmd).expect("exec alt update");
    }
    let reloaded = ContentControlDialogState::from_session(&session, Some(sdt_id));
    assert_eq!(reloaded.picture_alt, "Updated Alt");
    assert_eq!(
        list_document_content_controls(session.package())
            .iter()
            .find(|c| c.sdt_id == sdt_id)
            .and_then(|c| c.picture_alt.as_deref()),
        Some("Updated Alt")
    );
    assert_eq!(
        session
            .package()
            .raw_parts()
            .keys()
            .filter(|p| p.as_str().starts_with("word/media/"))
            .count(),
        1,
        "standalone picture_alt update must preserve existing media part without re-upload"
    );

    // Clearing picture_alt clears wp:docPr/@descr cleanly without re-picking file.
    let mut cleared = ContentControlDialogState::from_session(&session, Some(sdt_id));
    cleared.picture_alt.clear();
    for cmd in cleared.to_commands(cat).expect("clear picture alt") {
        session.execute_command(cmd).expect("exec clear alt");
    }
    let after_clear = ContentControlDialogState::from_session(&session, Some(sdt_id));
    assert_eq!(after_clear.picture_alt, "");
}

#[test]
fn paragraph_dialog_under_track_changes_skips_unchanged_suppress_auto_hyphens_without_partial_mutations()
 {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Tracked paragraph text" }),
        ))
        .expect("insert text");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.toggleTrackChanges").unwrap(),
            json!({ "enabled": true }),
        ))
        .expect("enable track changes");

    let cat = catalog(Locale::En);
    let mut para = ParagraphDialogState::from_session(&session);
    assert!(
        !para.suppress_auto_hyphens_editable,
        "Don't hyphenate checkbox must be disabled under Track Changes"
    );
    assert!(!para.composer_editable);
    assert_eq!(
        para.initial_suppress_auto_hyphens,
        para.suppress_auto_hyphens
    );
    para.alignment = "center".to_owned();
    para.keep_next = true;
    para.widow_control = false;
    let cmds = para.validate_and_commands(cat).expect("valid para cmds");
    assert!(
        !cmds
            .iter()
            .any(|c| c.command.as_str() == "paragraph.suppressAutoHyphens"),
        "unchanged suppress_auto_hyphens must not emit paragraph.suppressAutoHyphens: {cmds:?}"
    );
    for req in cmds {
        session
            .execute_command(req)
            .expect("paragraph dialog commands must succeed under track changes");
    }
    let reloaded = ParagraphDialogState::from_session(&session);
    assert_eq!(reloaded.alignment, "center");
    assert!(reloaded.keep_next);
    assert!(!reloaded.widow_control);

    // Enforced TrackedChanges documentProtection also disables Don't hyphenate and succeeds.
    let mut prot_session = EditorSession::new_blank(SessionConfig::default()).expect("blank prot");
    prot_session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Protected tracked text" }),
        ))
        .expect("insert");
    prot_session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "trackedChanges", "enforced": true }),
        ))
        .expect("protect trackedChanges");
    let mut prot_para = ParagraphDialogState::from_session(&prot_session);
    assert!(!prot_para.suppress_auto_hyphens_editable);
    prot_para.keep_lines = true;
    let prot_cmds = prot_para
        .validate_and_commands(cat)
        .expect("prot para cmds");
    assert!(
        !prot_cmds
            .iter()
            .any(|c| c.command.as_str() == "paragraph.suppressAutoHyphens")
    );
    for req in prot_cmds {
        prot_session
            .execute_command(req)
            .expect("apply under trackedChanges protection");
    }
    assert!(ParagraphDialogState::from_session(&prot_session).keep_lines);

    // When Track Changes is turned off on a clean session, Don't hyphenate is editable and emits only on change.
    let mut clean_session =
        EditorSession::new_blank(SessionConfig::default()).expect("clean blank");
    let mut unlocked = ParagraphDialogState::from_session(&clean_session);
    assert!(unlocked.suppress_auto_hyphens_editable);
    assert!(!unlocked.suppress_auto_hyphens);
    unlocked.suppress_auto_hyphens = true;
    let toggle_cmds = unlocked.validate_and_commands(cat).expect("toggle cmds");
    assert!(
        toggle_cmds
            .iter()
            .any(|c| c.command.as_str() == "paragraph.suppressAutoHyphens")
    );
    for req in toggle_cmds {
        clean_session.execute_command(req).expect("apply toggle");
    }
    assert!(ParagraphDialogState::from_session(&clean_session).suppress_auto_hyphens);
}

#[test]
fn insert_table_options_and_insert_shape_section_roundtrip() {
    let cat = catalog(Locale::En);
    let mut custom_tbl = InsertTableDialogState::from_system(super::MeasurementSystem::Metric);
    custom_tbl.rows_text = "3".to_owned();
    custom_tbl.cols_text = "4".to_owned();
    custom_tbl.size_mode = super::InsertTableSizeMode::FixedWidth;
    custom_tbl.width_pt_text = "400 pt".to_owned();
    custom_tbl.alignment = "center".to_owned();
    custom_tbl.border_preset = super::InsertTableBorderPreset::Box;
    custom_tbl.border_style = "double".to_owned();
    custom_tbl.border_color_hex = "1F4E79".to_owned();
    let custom_cmds = custom_tbl.to_commands(cat).expect("custom table commands");
    assert_eq!(custom_cmds.len(), 2);
    assert_eq!(custom_cmds[0].command.as_str(), "table.insert");
    assert_eq!(
        custom_cmds[0].params["columnWidthsTwips"],
        json!([2000, 2000, 2000, 2000])
    );
    assert_eq!(custom_cmds[1].command.as_str(), "table.advancedProperties");
    assert_eq!(custom_cmds[1].params["alignment"], "center");
    assert_eq!(custom_cmds[1].params["autoFit"], false);
    assert_eq!(custom_cmds[1].params["widthVal"], 8000);
    assert_eq!(custom_cmds[1].params["widthUnit"], "dxa");
    let mut custom_session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    for cmd in custom_cmds {
        custom_session
            .execute_command(cmd)
            .expect("exec custom table cmd");
    }
    let custom_props = TablePropertiesDialogState::from_session(&custom_session);
    assert_eq!(custom_props.table_alignment, "center");
    assert!(!custom_props.auto_fit);

    // Borderless preset emits "none" for all edges.
    custom_tbl.border_preset = super::InsertTableBorderPreset::None;
    let none_cmds = custom_tbl.to_commands(cat).expect("borderless cmds");
    assert_eq!(none_cmds[1].params["borders"][0]["val"], "none");

    // Invalid width rejects cleanly.
    custom_tbl.width_pt_text = "bad".to_owned();
    assert!(custom_tbl.to_commands(cat).is_err());

    // InsertShapeSection defaults based on whether recent shapes exist.
    assert_eq!(
        super::InsertShapeSection::default_for_recent(false),
        super::InsertShapeSection::Category(super::ShapeTemplateCategory::Lines)
    );
    assert_eq!(
        super::InsertShapeSection::default_for_recent(true),
        super::InsertShapeSection::Recent
    );
}

#[test]
fn table_properties_dialog_advanced_tabs_and_alignments_roundtrip() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let cat = catalog(Locale::En);
    let ins = InsertTableDialogState {
        rows_text: "2".to_owned(),
        cols_text: "2".to_owned(),
        ..InsertTableDialogState::default()
    };
    session
        .execute_command(ins.to_command(cat).expect("ins cmd"))
        .expect("insert table");

    let mut st = TablePropertiesDialogState::from_session(&session);
    assert!(st.has_table);
    assert_eq!(st.row_ids.len(), 2);
    assert!(!st.wrap_around);
    assert!(st.cell_use_default_margins);
    assert!(st.cell_wrap_text);

    // Mark row, column, cell, and advanced table properties dirty and verify commands execute cleanly.
    st.advanced_table_dirty = true;
    st.auto_fit = false;
    st.wrap_around = true;
    st.alt_title = "Quarterly".to_owned();

    st.row_dirty = true;
    st.row_height_enabled = true;
    st.row_height_text = "24 pt".to_owned();
    st.row_height_rule = "exact".to_owned();
    st.row_allow_break = false;
    st.row_h_align = "right".to_owned();
    st.row_v_align = "center".to_owned();

    st.col_dirty = true;
    st.col_width_text = "144 pt".to_owned();
    st.col_h_align = "center".to_owned();

    st.cell_dirty = true;
    st.cell_use_default_margins = false;
    st.cell_mar_top_text = "4 pt".to_owned();
    st.cell_wrap_text = false;
    st.cell_h_align = "both".to_owned();
    st.cell_valign = "bottom".to_owned();

    let cmds = st.validate_and_commands(cat).expect("advanced table cmds");
    assert!(
        cmds.iter()
            .any(|c| c.command.as_str() == "table.advancedProperties")
    );
    assert!(
        cmds.iter()
            .any(|c| c.command.as_str() == "table.rowProperties")
    );
    assert!(
        cmds.iter()
            .any(|c| c.command.as_str() == "table.columnProperties")
    );
    assert!(
        cmds.iter()
            .any(|c| c.command.as_str() == "table.cellProperties")
    );
    for cmd in cmds {
        session
            .execute_command(cmd)
            .expect("exec advanced table cmd");
    }

    let reloaded = TablePropertiesDialogState::from_session(&session);
    assert!(!reloaded.auto_fit);
    assert!(reloaded.wrap_around);
    assert_eq!(reloaded.alt_title, "Quarterly");
    assert!(!reloaded.cell_use_default_margins);
    assert!(!reloaded.cell_wrap_text);
    assert_eq!(reloaded.cell_h_align, "both");
    assert_eq!(reloaded.cell_valign, "bottom");
}

#[test]
fn smartart_layout_cards_and_toc_level_options_work() {
    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    let cards = super::smartart_layout_card_descriptors(cat);
    assert_eq!(cards.len(), 11);
    let mut ids = std::collections::BTreeSet::new();
    for card in &cards {
        assert!(!card.label.is_empty());
        assert!(ids.insert(card.id.as_str()));
    }

    let toc_levels = super::mark_toc_level_options();
    assert_eq!(toc_levels.len(), 9);
    assert_eq!(toc_levels[0], (1, "1".to_owned()));
    assert_eq!(toc_levels[8], (9, "9".to_owned()));
    assert!(super::super::dropdown_scroll_max_height(toc_levels.len()).is_some());
}

#[test]
fn paper_formats_detect_and_default_by_language() {
    use crate::measurement::MeasurementSystem;
    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    assert_eq!(
        super::orientation_icon("portrait"),
        gpui_kit::assets::IconName::RectangleVertical
    );
    assert_eq!(
        super::orientation_icon("landscape"),
        gpui_kit::assets::IconName::RectangleHorizontal
    );

    assert_eq!(
        PageSetupDialogState::default_for_lang("en-US", MeasurementSystem::Imperial).preset,
        "letter"
    );
    assert_eq!(
        PageSetupDialogState::default_for_lang("en", MeasurementSystem::Imperial).preset,
        "letter"
    );
    for lang in [
        "en-GB", "ar", "de-DE", "es-ES", "fr-FR", "he-IL", "hi-IN", "id-ID", "ja-JP", "ko-KR",
        "pl-PL", "pt-BR", "ru-RU", "tr-TR", "zh-CN",
    ] {
        let st = PageSetupDialogState::default_for_lang(lang, MeasurementSystem::Metric);
        assert_eq!(st.preset, "a4", "expected A4 default for {lang}");
    }

    let imperial = PageSetupDialogState::default_for_lang("en-US", MeasurementSystem::Imperial);
    let (ids, labels, selected_idx) = super::paper_format_dropdown_options(&imperial, cat);
    assert_eq!(ids.len(), rocx_store::PAPER_FORMATS.len() + 1);
    assert_eq!(ids[selected_idx], "letter");
    assert!(super::super::dropdown_scroll_max_height(labels.len()).is_some());
    for ((spec, id), label) in rocx_store::PAPER_FORMATS
        .iter()
        .zip(ids.iter())
        .zip(labels.iter())
    {
        assert_eq!(*id, spec.id);
        assert!(!label.starts_with('['));
        assert!(
            label.contains(" × "),
            "missing dimension separator: {label}"
        );
    }

    for locale in rocx_i18n::Locale::ALL {
        let loc_cat = rocx_i18n::catalog(locale);
        let (_, loc_labels, _) = super::paper_format_dropdown_options(&imperial, loc_cat);
        for label in &loc_labels[..rocx_store::PAPER_FORMATS.len()] {
            assert!(
                label.contains(" × "),
                "missing dimension separator in {:?}: {label}",
                locale
            );
            assert_eq!(
                label.matches('(').count(),
                1,
                "expected exactly one '(' in {:?} option label: {label}",
                locale
            );
            assert!(
                !label.contains('（'),
                "unexpected full-width paren in {:?}: {label}",
                locale
            );
        }
    }

    let mut custom = PageSetupDialogState::default_for_lang("en-GB", MeasurementSystem::Metric);
    custom.select_preset("jisB5");
    assert_eq!(custom.preset, "jisB5");
    let cmds = custom.validate_and_commands(cat).expect("jisB5 command");
    assert_eq!(cmds[0].params["pageWidthTwips"], 10_318);
    assert_eq!(cmds[0].params["pageHeightTwips"], 14_570);

    custom.select_preset("custom");
    let (_, _, custom_idx) = super::paper_format_dropdown_options(&custom, cat);
    assert_eq!(ids[custom_idx], "custom");
}

#[test]
fn insert_shape_preset_swatch_active_and_checkmark_contrast() {
    use gpui_kit::AssetSource as _;
    use gpui_kit::assets::IconName;

    let default_st = super::InsertShapeDialogState::default();
    let active_defaults: Vec<&str> = super::SHAPE_PRESET_COLOR_SWATCHES
        .iter()
        .filter(|sw| super::is_shape_color_preset_active(&default_st, sw))
        .map(|sw| sw.id)
        .collect();
    assert_eq!(active_defaults, vec!["blue"]);

    for swatch in super::SHAPE_PRESET_COLOR_SWATCHES {
        let st = super::InsertShapeDialogState {
            fill_hex: swatch.fill_hex.map(str::to_owned),
            stroke_hex: swatch.stroke_hex.map(str::to_owned),
            ..Default::default()
        };
        let matched: Vec<&str> = super::SHAPE_PRESET_COLOR_SWATCHES
            .iter()
            .filter(|sw| super::is_shape_color_preset_active(&st, sw))
            .map(|sw| sw.id)
            .collect();
        assert_eq!(matched, vec![swatch.id]);
    }

    let no_fill = super::InsertShapeDialogState {
        fill_hex: None,
        ..Default::default()
    };
    assert!(
        super::SHAPE_PRESET_COLOR_SWATCHES
            .iter()
            .all(|sw| !super::is_shape_color_preset_active(&no_fill, sw))
    );

    let no_stroke = super::InsertShapeDialogState {
        stroke_hex: None,
        ..Default::default()
    };
    assert!(
        super::SHAPE_PRESET_COLOR_SWATCHES
            .iter()
            .all(|sw| !super::is_shape_color_preset_active(&no_stroke, sw))
    );

    for swatch in super::SHAPE_PRESET_COLOR_SWATCHES {
        let fill_rgb =
            crate::ui::slot_widgets::parse_rgb_hex_u24(swatch.fill_hex.unwrap_or("FFFFFF"));
        let expected = match swatch.id {
            "yellow" | "lightBlue" | "lightGray" => 0x111827,
            _ => 0xFFFFFF,
        };
        assert_eq!(
            super::swatch_checkmark_rgb(fill_rgb),
            expected,
            "unexpected checkmark contrast for swatch {}",
            swatch.id
        );
    }
    assert_eq!(super::swatch_checkmark_rgb(0x000000), 0xFFFFFF);
    assert_eq!(super::swatch_checkmark_rgb(0xFFFFFF), 0x111827);

    let check_path = crate::branding::lucide_icon_15px_path(IconName::Check);
    let bytes = crate::branding::RocxAssets
        .load(&check_path)
        .expect("load check svg")
        .expect("check svg present");
    let svg = std::str::from_utf8(&bytes).expect("utf8 svg");
    assert!(svg.contains("<svg"));
}
