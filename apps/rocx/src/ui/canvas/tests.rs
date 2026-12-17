use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::{CommandId, NodeId};
use rocx_fonts::FontRegistry;
use rocx_i18n::Locale;
use rocx_layout::{BlockBox, CaretPosition, LayoutOptions, TabStopAlignment, layout_document_full};
use serde_json::json;

use super::{
    DocumentViewportGeometry, PAGE_GAP_PT, PAGE_PADDING_TOP_PT, PageDirection, RulerState,
    RulerUnit, page_navigation_key,
};
use crate::profile::{DesktopSettings, ProfilePaths, ProfilePathsDesktopExt as _};
use crate::state::DocumentWindowState;
use crate::ui::canvas_interaction::find_hyperlink_in_element_for_test;

#[test]
fn point_and_window_coordinate_transforms_round_trip_across_zoom_and_scroll() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.insertPageBreak").unwrap(),
            serde_json::json!({}),
        ))
        .unwrap();
    let layout = session.ensure_layout().unwrap();
    assert_eq!(layout.pages.len(), 2);

    let zoom = 1.5;
    let geom = DocumentViewportGeometry::from_layout(layout, 1200.0, zoom, 2.0);
    let p0 = geom.page_screen_rect(0).unwrap();
    let p1 = geom.page_screen_rect(1).unwrap();

    assert!((p0.screen_x_px - (1200.0 - p0.width_pt * zoom) / 2.0).abs() < 1e-6);
    assert!((p0.screen_y_px - PAGE_PADDING_TOP_PT * zoom).abs() < 1e-6);
    assert!(
        ((p1.screen_y_px - (p0.screen_y_px + p0.screen_height_px)) - PAGE_GAP_PT * zoom).abs()
            < 1e-6
    );

    let origin = (22.0, 120.0);
    let scroll = (-35.0, -450.0);
    let expected_page = (1usize, (123.4, 210.5));
    let win_pt = geom
        .page_to_window_point(origin, scroll, expected_page.0, expected_page.1)
        .expect("page point converts to window point");
    let round_trip = geom
        .window_to_page_point(origin, scroll, win_pt)
        .expect("window point maps back to page 1");

    assert_eq!(round_trip.0, expected_page.0);
    assert!((round_trip.1.0 - expected_page.1.0).abs() < 1e-6);
    assert!((round_trip.1.1 - expected_page.1.1).abs() < 1e-6);

    // Click inside the vertical gap between page 0 and page 1 returns None.
    let gap_mid_window = (
        origin.0 + scroll.0 + p0.screen_x_px + 20.0,
        origin.1 + scroll.1 + p0.screen_y_px + p0.screen_height_px + (PAGE_GAP_PT * zoom * 0.5),
    );
    assert!(
        geom.window_to_page_point(origin, scroll, gap_mid_window)
            .is_none()
    );
}

#[test]
fn ruler_units_ticks_and_click_tab_payload() {
    assert_eq!(RulerUnit::for_locale(Locale::En), RulerUnit::Inches);
    assert_eq!(RulerUnit::for_locale(Locale::De), RulerUnit::Centimeters);
    assert_eq!(RulerUnit::for_locale(Locale::Ko), RulerUnit::Centimeters);
    assert!((RulerUnit::Inches.points_per_major_unit() - 72.0).abs() < 1e-9);
    assert!((RulerUnit::Centimeters.points_per_major_unit() - 72.0 / 2.54).abs() < 1e-9);

    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let fonts = FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
    let measurer = rocx_fonts::BorrowedTextMeasurer::new(&fonts);
    let layout = layout_document_full(
        session.package(),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-canvas-test")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let ruler = RulerState::from_state(&state, &layout).expect("blank doc has active ruler");
    assert!(ruler.tab_stops.is_empty());

    // Click 1.0 in inside content left margin -> 1440 twips, dispatch via format.tabs, then toggle off.
    let click_x_pt = ruler.left_margin_pt + 72.0;
    let payload = ruler
        .tab_command_for_ruler_click(click_x_pt)
        .expect("click inside page content adds tab stop");
    let stops = payload["stops"].as_array().unwrap();
    assert_eq!(stops.len(), 1);
    assert_eq!(stops[0]["positionTwips"].as_i64(), Some(1440));
    assert_eq!(stops[0]["alignment"].as_str(), Some("left"));
    assert_eq!(stops[0]["leader"].as_str(), Some("none"));

    let mut cb = crate::chrome_router::NoopChromeCallbacks;
    let act = crate::chrome_router::HostChromeRouter::activate_slot(
        &mut state,
        "format.tabs",
        Some(payload),
        &mut cb,
    );
    assert!(matches!(
        act,
        crate::chrome_router::ChromeActivationResult::Executed { changed: true, .. }
    ));
    let _ = state.session.ensure_layout().unwrap();
    let updated_layout = state.session.cached_layout().unwrap().clone();
    let updated_ruler =
        RulerState::from_state(&state, &updated_layout).expect("updated ruler present");
    assert_eq!(updated_ruler.tab_stops.len(), 1);
    assert!((updated_ruler.tab_stops[0].position_pt - 72.0).abs() < 1e-6);

    let toggle_payload = updated_ruler
        .tab_command_for_ruler_click(click_x_pt)
        .expect("clicking existing stop toggles it off");
    assert!(toggle_payload["stops"].as_array().unwrap().is_empty());
    assert_eq!(
        toggle_payload["inForcePositionsTwips"].as_array().unwrap()[0].as_i64(),
        Some(1440)
    );
    let _ = TabStopAlignment::Left;
}

#[test]
fn ruler_indent_drag_preserves_first_line_and_hanging_in_command_execution() {
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let fonts = FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
    let measurer = rocx_fonts::BorrowedTextMeasurer::new(&fonts);
    let layout = layout_document_full(
        session.package(),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-indent-drag-test")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let ruler = RulerState::from_state(&state, &layout).expect("blank doc has active ruler");

    // Positive first-line drag (+36 pt = +720 twips) must omit hangingTwips and persist w:firstLine="720".
    let pos_params = ruler.indent_command_for_drag(
        super::RulerDragHandle::FirstLineIndent,
        ruler.left_margin_pt + 36.0,
    );
    assert!(pos_params.get("hangingTwips").is_none());
    assert_eq!(pos_params["firstLineTwips"].as_i64(), Some(720));

    state
        .session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("paragraph.indent").unwrap(),
            pos_params,
        ))
        .unwrap();
    let xml_first = String::from_utf8(
        rocx_store::serialize_ooxml_part(state.session.package().main_part()).unwrap(),
    )
    .unwrap();
    assert!(
        xml_first.contains(r#"w:firstLine="720""#) && !xml_first.contains("w:hanging="),
        "expected positive drag to persist w:firstLine without w:hanging, got: {xml_first}"
    );

    // Move left indent to +36 pt first so dragging FirstLineIndent back to +18 pt gives -18 pt (hanging=360).
    state
        .session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("paragraph.indent").unwrap(),
            ruler.indent_command_for_drag(
                super::RulerDragHandle::LeftIndent,
                ruler.left_margin_pt + 36.0,
            ),
        ))
        .unwrap();
    let _ = state.session.ensure_layout().unwrap();
    let mid_layout = state.session.cached_layout().unwrap().clone();
    let mid_ruler = RulerState::from_state(&state, &mid_layout).unwrap();
    let neg_params = mid_ruler.indent_command_for_drag(
        super::RulerDragHandle::FirstLineIndent,
        mid_ruler.left_margin_pt + 18.0,
    );
    assert!(neg_params.get("firstLineTwips").is_none());
    assert_eq!(neg_params["hangingTwips"].as_i64(), Some(360));

    state
        .session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("paragraph.indent").unwrap(),
            neg_params,
        ))
        .unwrap();
    let xml_hanging = String::from_utf8(
        rocx_store::serialize_ooxml_part(state.session.package().main_part()).unwrap(),
    )
    .unwrap();
    assert!(
        xml_hanging.contains(r#"w:hanging="360""#) && !xml_hanging.contains("w:firstLine="),
        "expected negative drag to persist w:hanging without w:firstLine, got: {xml_hanging}"
    );
}

#[test]
fn ruler_hit_test_separates_first_line_and_left_indent_bands_and_initial_right_offset() {
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let fonts = FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
    let measurer = rocx_fonts::BorrowedTextMeasurer::new(&fonts);
    let layout = layout_document_full(
        session.package(),
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .unwrap();
    let state = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-hit-band-test")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let ruler = RulerState::from_state(&state, &layout).unwrap();
    assert_eq!(ruler.first_line_indent_pt, 0.0);
    assert_eq!(ruler.hanging_indent_pt, 0.0);

    let shared_x = ruler.left_margin_pt;
    assert_eq!(
        ruler.hit_test_indent_handle(shared_x, 4.0, 1.0),
        Some(super::RulerDragHandle::FirstLineIndent)
    );
    assert_eq!(
        ruler.hit_test_indent_handle(shared_x, 16.0, 1.0),
        Some(super::RulerDragHandle::LeftIndent)
    );
    assert_eq!(
        ruler.hit_test_indent_handle(ruler.right_indent_marker_pt(), 16.0, 1.0),
        Some(super::RulerDragHandle::RightIndent)
    );
    assert_eq!(
        ruler.hit_test_indent_handle(ruler.right_indent_marker_pt(), 4.0, 1.0),
        None
    );

    let right_ptr_x = ruler.right_indent_marker_pt() - 24.0;
    let offset = ruler.drag_offset_for_pointer(super::RulerDragHandle::RightIndent, right_ptr_x);
    assert!((offset - 24.0).abs() < 1e-6);

    let raw_x = ruler.left_margin_pt + 25.0;
    let snapped_x = ruler.snap_pointer_x_for_grid(raw_x, 18.0, true, false);
    assert!((snapped_x - (ruler.left_margin_pt + 18.0)).abs() < 1e-6);
    assert_eq!(
        ruler.snap_pointer_x_for_grid(raw_x, 18.0, true, true),
        raw_x
    );
    assert_eq!(
        ruler.snap_pointer_x_for_grid(raw_x, 18.0, false, false),
        raw_x
    );

    let printable_end = ruler.page_width_pt - ruler.right_margin_pt;
    let near_right = printable_end - 2.0;
    let clamped_snap = ruler.snap_pointer_x_for_grid(near_right, 32.0, true, false);
    assert!(clamped_snap <= printable_end);
    assert!(clamped_snap >= ruler.left_margin_pt);
    assert!(ruler.tab_command_for_ruler_click(clamped_snap).is_some());
}

#[test]
fn ruler_tab_clicks_preserve_decimal_alignment_and_dot_leaders() {
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-tab-preserve-test")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );

    let mut cb = crate::chrome_router::NoopChromeCallbacks;
    crate::chrome_router::HostChromeRouter::activate_slot(
        &mut state,
        "format.tabs",
        Some(serde_json::json!({
            "stops": [
                { "positionTwips": 2880, "alignment": "decimal", "leader": "dot" },
                { "positionTwips": 4320, "alignment": "num", "leader": "middleDot" }
            ]
        })),
        &mut cb,
    );
    let _ = state.session.ensure_layout().unwrap();
    let layout1 = state.session.cached_layout().unwrap().clone();
    let ruler1 = RulerState::from_state(&state, &layout1).unwrap();

    let click_payload = ruler1
        .tab_command_for_ruler_click(ruler1.left_margin_pt + 72.0)
        .expect("adding tab at 1 inch succeeds");
    let stops = click_payload["stops"].as_array().unwrap();
    assert_eq!(stops.len(), 3);
    assert_eq!(stops[0]["positionTwips"].as_i64(), Some(1440));
    assert_eq!(stops[1]["positionTwips"].as_i64(), Some(2880));
    assert_eq!(stops[1]["alignment"].as_str(), Some("decimal"));
    assert_eq!(stops[1]["leader"].as_str(), Some("dot"));
    assert_eq!(stops[2]["positionTwips"].as_i64(), Some(4320));
    assert_eq!(stops[2]["alignment"].as_str(), Some("num"));
    assert_eq!(stops[2]["leader"].as_str(), Some("middleDot"));

    crate::chrome_router::HostChromeRouter::activate_slot(
        &mut state,
        "format.tabs",
        Some(click_payload),
        &mut cb,
    );
    let _ = state.session.ensure_layout().unwrap();
    let layout2 = state.session.cached_layout().unwrap().clone();
    let ruler2 = RulerState::from_state(&state, &layout2).unwrap();
    assert_eq!(ruler2.tab_stops.len(), 3);
    assert_eq!(ruler2.tab_stops[1].alignment, TabStopAlignment::Decimal);
    assert_eq!(ruler2.tab_stops[1].leader, rocx_layout::TabStopLeader::Dot);
    assert_eq!(ruler2.tab_stops[2].alignment, TabStopAlignment::Num);
    assert_eq!(
        ruler2.tab_stops[2].leader,
        rocx_layout::TabStopLeader::MiddleDot
    );
}

fn verify_ruler_margins_drag_and_clamp(state: &mut DocumentWindowState) {
    let layout = state.session.ensure_layout().unwrap().clone();
    let ruler = RulerState::from_state(state, &layout).expect("ruler present");

    assert_eq!(
        ruler.hit_test_horizontal_handle(ruler.left_margin_pt, 11.0, 1.0),
        Some(super::RulerDragHandle::LeftMargin)
    );
    let right_edge = ruler.page_width_pt - ruler.right_margin_pt;
    assert_eq!(
        ruler.hit_test_horizontal_handle(right_edge, 11.0, 1.0),
        Some(super::RulerDragHandle::RightMargin)
    );
    assert_eq!(
        ruler.hit_test_vertical_handle(ruler.top_margin_pt, 1.0),
        Some(super::RulerDragHandle::TopMargin)
    );
    let bottom_edge = ruler.page_height_pt - ruler.bottom_margin_pt;
    assert_eq!(
        ruler.hit_test_vertical_handle(bottom_edge, 1.0),
        Some(super::RulerDragHandle::BottomMargin)
    );

    let extreme_left = ruler
        .margin_command_for_drag(super::RulerDragHandle::LeftMargin, ruler.page_width_pt)
        .expect("left margin command");
    let max_left_twips =
        ((ruler.page_width_pt - ruler.right_margin_pt - 72.0) * 20.0).round() as i64;
    assert_eq!(extreme_left["leftTwips"].as_i64(), Some(max_left_twips));

    let extreme_right = ruler
        .margin_command_for_drag(super::RulerDragHandle::RightMargin, 0.0)
        .expect("right margin command");
    let max_right_twips =
        ((ruler.page_width_pt - ruler.left_margin_pt - 72.0) * 20.0).round() as i64;
    assert_eq!(extreme_right["rightTwips"].as_i64(), Some(max_right_twips));

    let extreme_top = ruler
        .margin_command_for_drag(super::RulerDragHandle::TopMargin, ruler.page_height_pt)
        .expect("top margin command");
    let max_top_twips =
        ((ruler.page_height_pt - ruler.bottom_margin_pt - 72.0) * 20.0).round() as i64;
    assert_eq!(extreme_top["topTwips"].as_i64(), Some(max_top_twips));

    let extreme_bottom = ruler
        .margin_command_for_drag(super::RulerDragHandle::BottomMargin, 0.0)
        .expect("bottom margin command");
    let max_bottom_twips =
        ((ruler.page_height_pt - ruler.top_margin_pt - 72.0) * 20.0).round() as i64;
    assert_eq!(
        extreme_bottom["bottomTwips"].as_i64(),
        Some(max_bottom_twips)
    );

    let left_cmd = ruler
        .margin_command_for_drag(super::RulerDragHandle::LeftMargin, 108.0)
        .unwrap();
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("section.margins").unwrap(),
            left_cmd,
        ))
        .unwrap();
    let top_cmd = ruler
        .margin_command_for_drag(super::RulerDragHandle::TopMargin, 54.0)
        .unwrap();
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("section.margins").unwrap(),
            top_cmd,
        ))
        .unwrap();
    let after_layout = state.session.ensure_layout().unwrap().clone();
    let after_ruler = RulerState::from_state(state, &after_layout).unwrap();
    assert!((after_ruler.left_margin_pt - 108.0).abs() < 0.2);
    assert!((after_ruler.top_margin_pt - 54.0).abs() < 0.2);
}

fn verify_ruler_columns_drag(state: &mut DocumentWindowState) {
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("section.columns").unwrap(),
            json!({ "count": 2, "spaceTwips": 720, "equalWidth": true, "separator": true }),
        ))
        .unwrap();
    let col_layout = state.session.ensure_layout().unwrap().clone();
    let col_ruler = RulerState::from_state(state, &col_layout).unwrap();
    let cols_info = col_ruler
        .columns
        .as_ref()
        .expect("multi-column info extracted");
    assert_eq!(cols_info.cols.len(), 2);
    let gap_center_pt = (cols_info.cols[0].x1_pt + cols_info.cols[1].x0_pt) * 0.5;
    assert_eq!(
        col_ruler.hit_test_horizontal_handle(gap_center_pt, 11.0, 1.0),
        Some(super::RulerDragHandle::ColumnBoundary { col_index: 0 })
    );
    let col_cmd = col_ruler
        .column_command_for_drag(0, gap_center_pt - 36.0)
        .expect("column command");
    assert_eq!(col_cmd["count"].as_u64(), Some(2));
    assert_eq!(col_cmd["separator"].as_bool(), Some(true));
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("section.columns").unwrap(),
            col_cmd,
        ))
        .unwrap();
    let updated_layout = state.session.ensure_layout().unwrap().clone();
    let updated_ruler = RulerState::from_state(state, &updated_layout).unwrap();
    let updated_cols = updated_ruler.columns.as_ref().unwrap();
    assert!(
        (updated_cols.cols[0].x1_pt - updated_cols.cols[0].x0_pt)
            < (updated_cols.cols[1].x1_pt - updated_cols.cols[1].x0_pt)
    );
}

fn verify_ruler_table_and_tabs_drag(state: &mut DocumentWindowState) {
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("section.columns").unwrap(),
            json!({ "count": 1, "equalWidth": true }),
        ))
        .unwrap();
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("table.insert").unwrap(),
            json!({ "rows": 2, "cols": 2 }),
        ))
        .unwrap();
    let tbl_layout = state.session.ensure_layout().unwrap().clone();
    let tbl_ruler = RulerState::from_state(state, &tbl_layout).unwrap();
    let tbl_cols = tbl_ruler
        .table_columns
        .as_ref()
        .expect("table columns extracted when caret inside table");
    assert_eq!(tbl_cols.col_widths_pt.len(), 2);
    assert_eq!(tbl_ruler.table_rows.len(), 2);
    let tbl_div_x = tbl_cols.left_pt + tbl_cols.col_widths_pt[0];
    assert_eq!(
        tbl_ruler.hit_test_horizontal_handle(tbl_div_x, 11.0, 1.0),
        Some(super::RulerDragHandle::TableColumnBoundary {
            table_id: tbl_cols.table_id,
            col_index: 0,
        })
    );
    let row0 = tbl_ruler.table_rows[0];
    assert_eq!(
        tbl_ruler.hit_test_vertical_handle(row0.bottom_pt, 1.0),
        Some(super::RulerDragHandle::TableRowBoundary {
            row_id: row0.row_id,
        })
    );
    let row_cmd = tbl_ruler
        .table_row_command_for_drag(row0.row_id, row0.top_pt + 4.0)
        .expect("row height command clamps >= 12 pt");
    assert_eq!(row_cmd["heightTwips"].as_i64(), Some(240));
    assert_eq!(row_cmd["rule"].as_str(), Some("exact"));
    let row_cmd_48 = tbl_ruler
        .table_row_command_for_drag(row0.row_id, row0.top_pt + 48.0)
        .unwrap();
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("table.rowHeight").unwrap(),
            row_cmd_48,
        ))
        .unwrap();
    let col_w_cmd = tbl_ruler
        .table_column_command_for_drag(tbl_cols.table_id, 0, tbl_div_x - 36.0)
        .unwrap();
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("table.columnWidths").unwrap(),
            col_w_cmd,
        ))
        .unwrap();

    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.tabs").unwrap(),
            json!({
                "stops": [{ "positionTwips": 1440, "alignment": "decimal", "leader": "dot" }]
            }),
        ))
        .unwrap();
    let tab_layout = state.session.ensure_layout().unwrap().clone();
    let tab_ruler = RulerState::from_state(state, &tab_layout).unwrap();
    let tab_x = tab_ruler.left_margin_pt + 72.0;
    assert_eq!(
        tab_ruler.hit_test_horizontal_handle(tab_x, 16.0, 1.0),
        Some(super::RulerDragHandle::TabStop { index: 0 })
    );
    let snapped_x = tab_ruler.snap_pointer_x_for_handle(
        super::RulerDragHandle::TabStop { index: 0 },
        tab_ruler.left_margin_pt + 100.0,
        18.0,
        true,
        false,
    );
    assert!((snapped_x - (tab_ruler.left_margin_pt + 108.0)).abs() < 1e-6);
    let moved_tab_cmd = tab_ruler
        .tab_command_for_drag(0, snapped_x, false)
        .expect("tab move command");
    let moved_stops = moved_tab_cmd["stops"].as_array().unwrap();
    assert_eq!(moved_stops.len(), 1);
    assert_eq!(moved_stops[0]["positionTwips"].as_i64(), Some(2160));
    assert_eq!(moved_stops[0]["alignment"].as_str(), Some("decimal"));
    assert_eq!(moved_stops[0]["leader"].as_str(), Some("dot"));
}

#[test]
fn horizontal_and_vertical_rulers_drag_margins_columns_and_tabs_atomically() {
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-ruler-full-drag-test")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    verify_ruler_margins_drag_and_clamp(&mut state);
    verify_ruler_columns_drag(&mut state);
    verify_ruler_table_and_tabs_drag(&mut state);

    for ro_mode in [
        rocx_contracts::DocumentViewMode::ReadMode,
        rocx_contracts::DocumentViewMode::PrintPreview,
        rocx_contracts::DocumentViewMode::Outline,
    ] {
        state.session.set_view_mode(ro_mode);
        assert!(super::is_ruler_read_only(&state.session));
    }
    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::PrintLayout);
    assert!(!super::is_ruler_read_only(&state.session));
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "readOnly", "enforcement": true }),
        ))
        .unwrap();
    assert!(super::is_ruler_read_only(&state.session));
}

#[test]
fn ruler_double_click_action_routes_tabs_indents_and_margins() {
    let mut ruler = super::RulerState {
        unit: super::RulerUnit::Centimeters,
        page_index: 0,
        page_width_pt: 595.0,
        page_height_pt: 842.0,
        left_margin_pt: 72.0,
        right_margin_pt: 72.0,
        top_margin_pt: 72.0,
        bottom_margin_pt: 72.0,
        first_line_indent_pt: 0.0,
        hanging_indent_pt: 0.0,
        left_indent_pt: 0.0,
        right_indent_pt: 0.0,
        active_tab_alignment: super::RulerTabAlignment::Left,
        tab_stops: vec![rocx_layout::ResolvedTabStop {
            position_pt: 144.0,
            alignment: rocx_layout::TabStopAlignment::Left,
            leader: rocx_layout::TabStopLeader::None,
        }],
        cleared_tab_positions_twips: Vec::new(),
        columns: None,
        table_columns: None,
        table_rows: Vec::new(),
    };
    assert_eq!(
        ruler.resolve_double_click_action(30.0, 12.0, 1.0, 18.0, false, false),
        super::HorizontalRulerDoubleClickAction::OpenPageSetup
    );
    assert_eq!(
        ruler.resolve_double_click_action(
            ruler.first_line_marker_pt(),
            5.0,
            1.0,
            18.0,
            false,
            false,
        ),
        super::HorizontalRulerDoubleClickAction::OpenParagraphIndents
    );
    assert_eq!(
        ruler.resolve_double_click_action(72.0 + 144.0, 14.0, 1.0, 18.0, false, false),
        super::HorizontalRulerDoubleClickAction::OpenTabsAt { position_pt: 144.0 }
    );
    assert_eq!(
        ruler.resolve_double_click_action(72.0 + 90.0, 14.0, 1.0, 18.0, false, false),
        super::HorizontalRulerDoubleClickAction::OpenTabsAt { position_pt: 90.0 }
    );
    let cleared = ruler.clear_tab_stop_command(0).expect("clear payload");
    assert_eq!(cleared["stops"].as_array().unwrap().len(), 0);
    ruler.left_indent_pt = 36.0;
    assert_eq!(
        ruler.resolve_double_click_action(
            ruler.left_indent_marker_pt(),
            16.0,
            1.0,
            18.0,
            false,
            false,
        ),
        super::HorizontalRulerDoubleClickAction::OpenParagraphIndents
    );
}

#[test]
fn ruler_drag_guide_readouts_and_bounds_safety() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    let state = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-ruler-guide-safety-test")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let mut ruler = RulerState::from_state(&state, &layout).unwrap();
    ruler.page_width_pt = 100.0;
    ruler.page_height_pt = 100.0;
    ruler.left_margin_pt = 50.0;
    ruler.right_margin_pt = 50.0;
    ruler.top_margin_pt = 50.0;
    ruler.bottom_margin_pt = 50.0;
    // Narrow page (< 72pt remaining) + NaN inputs must clamp cleanly without panic.
    assert_eq!(
        ruler
            .margin_command_for_drag(super::RulerDragHandle::LeftMargin, f64::NAN)
            .unwrap()["leftTwips"]
            .as_i64(),
        Some(0)
    );
    assert_eq!(
        ruler
            .margin_command_for_drag(super::RulerDragHandle::TopMargin, f64::INFINITY)
            .unwrap()["topTwips"]
            .as_i64(),
        Some(0)
    );
    let guide_v = ruler.drag_guide_for_state(super::RulerDragState {
        handle: super::RulerDragHandle::LeftMargin,
        pane: crate::state::SplitPaneFocus::Top,
        current_offset_pt: 72.0,
        current_page_pos_pt: 72.0,
        page_screen_left_px: 0.0,
        page_screen_top_px: 0.0,
        start_window_x_px: 0.0,
        start_window_y_px: 0.0,
        delta_y_px: 0.0,
        zoom: 1.0,
    });
    assert_eq!(guide_v.axis, super::RulerGuideAxis::Vertical);
    assert!(!guide_v.is_pull_off_delete);
    assert!(guide_v.readout.as_ref().contains("in") || guide_v.readout.as_ref().contains("cm"));
    let guide_h = ruler.drag_guide_for_state(super::RulerDragState {
        handle: super::RulerDragHandle::TopMargin,
        pane: crate::state::SplitPaneFocus::Top,
        current_offset_pt: 36.0,
        current_page_pos_pt: 36.0,
        page_screen_left_px: 0.0,
        page_screen_top_px: 0.0,
        start_window_x_px: 0.0,
        start_window_y_px: 0.0,
        delta_y_px: 0.0,
        zoom: 1.0,
    });
    assert_eq!(guide_h.axis, super::RulerGuideAxis::Horizontal);
}

#[test]
fn ruler_tab_alignment_cycler_cycles_all_five_alignments_and_drag_off_deletes() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    let mut state = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-ruler-cycler-test")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let mut ruler = RulerState::from_state(&state, &layout).expect("ruler present");

    // Cycle Left -> Center -> Right -> Decimal -> Bar -> Left.
    let expected_cycle = [
        (
            rocx_contracts::RulerTabAlignment::Center,
            "center",
            "ruler.tabCenter",
        ),
        (
            rocx_contracts::RulerTabAlignment::Right,
            "right",
            "ruler.tabRight",
        ),
        (
            rocx_contracts::RulerTabAlignment::Decimal,
            "decimal",
            "ruler.tabDecimal",
        ),
        (
            rocx_contracts::RulerTabAlignment::Bar,
            "bar",
            "ruler.tabBar",
        ),
        (
            rocx_contracts::RulerTabAlignment::Left,
            "left",
            "ruler.tabLeft",
        ),
    ];
    let cat = rocx_i18n::catalog(Locale::En);
    assert_eq!(
        ruler.active_tab_alignment,
        rocx_contracts::RulerTabAlignment::Left
    );
    for (expected_align, wire, key) in expected_cycle {
        let next = ruler.cycle_tab_alignment();
        assert_eq!(next, expected_align);
        assert_eq!(ruler.active_tab_alignment, expected_align);
        assert_eq!(super::ruler_tab_alignment_wire(next), wire);
        assert_eq!(super::ruler_tab_alignment_i18n_key(next), key);
        let tip = super::ruler_tab_alignment_tooltip(cat, next);
        assert!(tip.contains(&cat.translate(key)));
        assert!(tip.contains(&cat.translate("ruler.tabAlignmentTooltip")));
    }

    // Clicking ruler inserts tab stops using the active alignment.
    ruler.cycle_tab_alignment(); // Center
    let center_payload = ruler
        .tab_command_for_ruler_click(ruler.left_margin_pt + 72.0)
        .expect("center tab click payload");
    assert_eq!(
        center_payload["stops"][0]["alignment"].as_str(),
        Some("center")
    );
    let mut cb = crate::chrome_router::NoopChromeCallbacks;
    crate::chrome_router::HostChromeRouter::activate_slot(
        &mut state,
        "format.tabs",
        Some(center_payload),
        &mut cb,
    );
    let _ = state.session.ensure_layout().unwrap();
    let mid_layout = state.session.cached_layout().unwrap().clone();
    let mut ruler2 = RulerState::from_state(&state, &mid_layout).unwrap();
    ruler2.active_tab_alignment = rocx_contracts::RulerTabAlignment::Bar;
    let bar_payload = ruler2
        .tab_command_for_ruler_click(ruler2.left_margin_pt + 144.0)
        .expect("bar tab click payload");
    assert_eq!(bar_payload["stops"].as_array().unwrap().len(), 2);
    assert_eq!(bar_payload["stops"][1]["alignment"].as_str(), Some("bar"));
    crate::chrome_router::HostChromeRouter::activate_slot(
        &mut state,
        "format.tabs",
        Some(bar_payload),
        &mut cb,
    );
    let _ = state.session.ensure_layout().unwrap();
    let two_tab_layout = state.session.cached_layout().unwrap().clone();
    let ruler3 = RulerState::from_state(&state, &two_tab_layout).unwrap();
    assert_eq!(ruler3.tab_stops.len(), 2);

    // Dragging vertically <= 24 px keeps/moves the tab stop; > 24 px removes it atomically.
    let drag_keep = super::RulerDragState {
        handle: super::RulerDragHandle::TabStop { index: 0 },
        pane: crate::state::SplitPaneFocus::Top,
        current_offset_pt: 72.0,
        current_page_pos_pt: ruler3.left_margin_pt + 72.0,
        page_screen_left_px: 0.0,
        page_screen_top_px: 0.0,
        start_window_x_px: 0.0,
        start_window_y_px: 100.0,
        delta_y_px: 20.0,
        zoom: 1.0,
    };
    assert!(!drag_keep.is_pull_off_delete());

    let drag_delete = super::RulerDragState {
        delta_y_px: super::RULER_TAB_PULL_OFF_THRESHOLD_PX + 2.0,
        ..drag_keep
    };
    assert!(drag_delete.is_pull_off_delete());
    let (cmd_name, del_payload) = ruler3
        .command_for_drag(&drag_delete, ruler3.left_margin_pt + 72.0)
        .expect("delete tab command");
    assert_eq!(cmd_name, "paragraph.tabs");
    let remaining = del_payload["stops"].as_array().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0]["positionTwips"].as_i64(), Some(2880));
    assert_eq!(remaining[0]["alignment"].as_str(), Some("bar"));
    assert!(
        del_payload["inForcePositionsTwips"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_i64() == Some(1440))
    );
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new(cmd_name).unwrap(),
            del_payload,
        ))
        .unwrap();
    let _ = state.session.ensure_layout().unwrap();
    let post_del_layout = state.session.cached_layout().unwrap().clone();
    let ruler4 = RulerState::from_state(&state, &post_del_layout).unwrap();
    assert_eq!(ruler4.tab_stops.len(), 1);
    assert_eq!(ruler4.tab_stops[0].alignment, TabStopAlignment::Bar);
}

#[test]
fn click_in_header_switches_story_scope_cleanly() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.headerFooter").unwrap(),
            json!({ "kind": "header", "type": "default" }),
        ))
        .unwrap();
    let main_id = session.package().main_part_id().clone();
    let header_rel_id = session
        .package()
        .relationships()
        .for_owner(Some(&main_id))
        .iter()
        .find(|r| r.rel_type == rocx_store::REL_TYPE_HEADER)
        .expect("header relationship")
        .id
        .clone();
    let header_story = rocx_store::StoryScope::HeaderFooter {
        rel_id: header_rel_id,
    };
    session
        .set_story_and_collapse(header_story.clone())
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Header Text" }),
        ))
        .unwrap();
    session
        .set_story_and_collapse(rocx_store::StoryScope::Body)
        .unwrap();
    let _ = session.ensure_layout().unwrap();
    let layout = session.cached_layout().unwrap().clone();
    let header_box = &layout.pages[0].headers[0];
    let pt = (
        header_box.rect.x0 + 8.0,
        (header_box.rect.y0 + header_box.rect.y1) * 0.5,
    );

    assert!(super::hit_test_and_select_at_page_point(
        &mut session,
        0,
        pt,
        false
    ));
    assert_eq!(session.selection().story(), &header_story);

    let body_para_box = match &layout.pages[0].columns[0].blocks[0] {
        BlockBox::Paragraph(p) => p,
        BlockBox::Table(_) | BlockBox::SubDocument(_) => panic!("expected body paragraph"),
    };
    let body_pt = (
        body_para_box.content_rect.x0 + 4.0,
        body_para_box.content_rect.y0 + 4.0,
    );
    assert!(super::hit_test_and_select_at_page_point(
        &mut session,
        0,
        body_pt,
        false
    ));
    assert_eq!(session.selection().story(), &rocx_store::StoryScope::Body);
}

#[test]
fn drawing_resize_crop_rotate_and_anchor_handles_emit_commands_cleanly() {
    let mut img = image::RgbaImage::new(4, 4);
    for px_mut in img.pixels_mut() {
        *px_mut = image::Rgba([0, 128, 255, 255]);
    }
    let mut png_bytes = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(
            &mut std::io::Cursor::new(&mut png_bytes),
            image::ImageFormat::Png,
        )
        .unwrap();

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let out = session
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytes": png_bytes,
                "contentType": "image/png",
                "widthEmu": 914_400,
                "heightEmu": 914_400,
                "anchor": {
                    "mode": "square",
                    "relativeH": "column",
                    "relativeV": "paragraph",
                    "offsetHEmu": 0,
                    "offsetVEmu": 0
                }
            }),
        ))
        .unwrap();
    let drawing_id = NodeId(out.data["drawingId"].as_u64().unwrap());
    let _ = session.ensure_layout().unwrap();
    let layout = session.cached_layout().unwrap().clone();
    let (_page_idx, rect, is_floating) =
        super::selected_drawing_rect(&layout, drawing_id).expect("drawing in layout");
    assert!(is_floating);

    assert_eq!(
        super::hit_test_drawing_handle(rect, is_floating, (rect.x1, rect.y1), 1.0),
        Some(super::DrawingHandleKind::BottomRight)
    );
    assert_eq!(
        super::hit_test_drawing_handle(
            rect,
            is_floating,
            ((rect.x0 + rect.x1) * 0.5, rect.y0 - 18.0),
            1.0
        ),
        Some(super::DrawingHandleKind::Rotate)
    );

    let preview =
        super::preview_drawing_drag(rect, super::DrawingHandleKind::BottomRight, (36.0, 18.0));
    assert!((preview.width() - (rect.width() + 36.0)).abs() < 0.01);
    assert!((preview.height() - (rect.height() + 18.0)).abs() < 0.01);

    assert!(
        super::commit_drawing_drag(
            &mut session,
            drawing_id,
            super::DrawingHandleKind::BottomRight,
            rect,
            (36.0, 18.0),
        )
        .unwrap()
    );
    let _ = session.ensure_layout().unwrap();
    let layout_after_resize = session.cached_layout().unwrap().clone();
    let (_p_res, rect_after_resize, _) =
        super::selected_drawing_rect(&layout_after_resize, drawing_id).unwrap();
    assert!(
        super::commit_drawing_drag(
            &mut session,
            drawing_id,
            super::DrawingHandleKind::Rotate,
            rect_after_resize,
            (20.0, 0.0),
        )
        .unwrap()
    );
    assert!(
        super::commit_drawing_drag(
            &mut session,
            drawing_id,
            super::DrawingHandleKind::CropLeft,
            rect_after_resize,
            (14.4, 0.0),
        )
        .unwrap()
    );
    assert!(
        super::commit_drawing_drag(
            &mut session,
            drawing_id,
            super::DrawingHandleKind::Anchor,
            rect_after_resize,
            (24.0, 36.0),
        )
        .unwrap()
    );

    let _ = session.ensure_layout().unwrap();
    let layout2 = session.cached_layout().unwrap().clone();
    let (_p2, rect2, _) = super::selected_drawing_rect(&layout2, drawing_id).unwrap();
    assert!(rect2.width() > rect.width() + 20.0);
}

#[test]
fn ctrl_click_hyperlink_sanitizes_urls_and_handles_internal_bookmarks() {
    assert_eq!(
        super::resolve_safe_click_link("https://example.com/docs"),
        Some(super::SafeClickLink::ExternalUrl(
            "https://example.com/docs".to_owned()
        ))
    );
    assert_eq!(
        super::resolve_safe_click_link("mailto:test@example.com"),
        Some(super::SafeClickLink::ExternalUrl(
            "mailto:test@example.com".to_owned()
        ))
    );
    assert_eq!(super::resolve_safe_click_link("javascript:alert(1)"), None);
    assert_eq!(
        super::resolve_safe_click_link("ftp://example.com/file"),
        None
    );
    assert_eq!(
        super::resolve_safe_click_link("#TargetSection"),
        Some(super::SafeClickLink::InternalBookmark(
            "TargetSection".to_owned()
        ))
    );

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Jump " }),
        ))
        .unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.store().body().target_part_id().clone();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.splitParagraph").unwrap(),
            json!({}),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "TargetAnchor" }),
        ))
        .unwrap();
    let p1 = session.store().body().index().paragraphs()[1];
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.bookmark").unwrap(),
            json!({ "name": "sec2", "paragraphId": p1.0, "start": 0, "end": 6 }),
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
                    utf16_offset: 4,
                },
            )
            .unwrap(),
        )
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.hyperlink").unwrap(),
            json!({ "anchor": "sec2" }),
        ))
        .unwrap();
    let _ = session.ensure_layout().unwrap();
    let layout = session.cached_layout().unwrap().clone();
    let line0 = match &layout.pages[0].columns[0].blocks[0] {
        BlockBox::Paragraph(p) => &p.lines[0],
        BlockBox::Table(_) | BlockBox::SubDocument(_) => panic!("expected para"),
    };
    let run0 = &line0.runs[0];
    let link_pt = (run0.x_pt + 2.0, run0.baseline_y_pt - 2.0);
    let clicked = super::click_link_at_page_point(&mut session, 0, link_pt);
    assert_eq!(
        clicked,
        Some(super::SafeClickLink::InternalBookmark("sec2".to_owned()))
    );
    assert_eq!(session.selection().focus().paragraph_id, p1);
}

#[test]
fn context_menu_snapshot_includes_proofing_suggestions_custom_word_and_table_actions() {
    let dir = std::env::temp_dir().join(format!("rocx-ctx-menu-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let profile = ProfilePaths::from_root(dir.clone());
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("table.insert").unwrap(),
            json!({ "rows": 1, "cols": 1 }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "tthe" }),
        ))
        .unwrap();

    let snap = super::build_context_menu_snapshot(&mut session);
    assert!(snap.in_table);
    assert_eq!(snap.spelling_word.as_deref(), Some("tthe"));
    assert!(!snap.suggestions.is_empty());

    let saved_word = crate::profile::add_and_save_custom_word(&profile, "tthe", &mut session)
        .expect("custom word persisted");
    assert_eq!(saved_word, "tthe");
    let dict_disk = std::fs::read_to_string(profile.custom_dictionary_path()).unwrap();
    assert!(dict_disk.contains("tthe"));
    let _ = std::fs::remove_dir_all(&dir);
}

fn build_canvas_test_session_xml(body_inner: &str, settings_inner: &str) -> EditorSession {
    let ct = format!(
        r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
        rocx_store::OPC_CONTENT_TYPES_NS,
        rocx_store::CONTENT_TYPE_RELS,
        rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
        rocx_store::CONTENT_TYPE_STYLES,
        rocx_store::CONTENT_TYPE_SETTINGS,
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_OFFICE_DOCUMENT,
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_STYLES,
        rocx_store::REL_TYPE_SETTINGS,
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{}"><w:body>{body_inner}</w:body></w:document>"#,
        rocx_store::WML_NS,
    );
    let styles = format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS);
    let settings = format!(
        r#"<w:settings xmlns:w="{}">{settings_inner}</w:settings>"#,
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
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) =
        rocx_store::OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .unwrap();
    EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap()
}

#[test]
fn on_key_down_defers_printable_text_to_input_handler_and_gates_accepts_text_input() {
    let plain_a = gpui_kit::Keystroke {
        modifiers: gpui_kit::Modifiers::default(),
        key: "a".to_owned(),
        key_char: Some("a".to_owned()),
    };
    assert_eq!(
        super::classify_canvas_keydown(&plain_a, rocx_commands::KeyPlatform::Windows, false,),
        super::CanvasKeyDownHandling::LetInputHandlerDeliver
    );

    let alt_gr_e = gpui_kit::Keystroke {
        modifiers: gpui_kit::Modifiers {
            control: true,
            alt: true,
            ..gpui_kit::Modifiers::default()
        },
        key: "e".to_owned(),
        key_char: Some("€".to_owned()),
    };
    assert_eq!(
        super::classify_canvas_keydown(&alt_gr_e, rocx_commands::KeyPlatform::Windows, false,),
        super::CanvasKeyDownHandling::LetInputHandlerDeliver
    );

    let ctrl_b = gpui_kit::Keystroke {
        modifiers: gpui_kit::Modifiers {
            control: true,
            ..gpui_kit::Modifiers::default()
        },
        key: "b".to_owned(),
        key_char: None,
    };
    assert!(matches!(
        super::classify_canvas_keydown(&ctrl_b, rocx_commands::KeyPlatform::Windows, false,),
        super::CanvasKeyDownHandling::Handle(crate::keymap_bridge::KeyDispatch::Shortcut(_))
    ));

    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(super::canvas_accepts_text_input(&session));

    let tracked = build_canvas_test_session_xml(
        "<w:p><w:r><w:t>Tracked</w:t></w:r></w:p>",
        "<w:trackRevisions/>",
    );
    assert!(super::canvas_accepts_text_input(&tracked));

    let tracked_prot = build_canvas_test_session_xml(
        "<w:p><w:r><w:t>TrackedProt</w:t></w:r></w:p>",
        r#"<w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
    );
    assert!(super::canvas_accepts_text_input(&tracked_prot));

    for blocked in ["readOnly", "comments", "forms"] {
        let prot = build_canvas_test_session_xml(
            "<w:p><w:r><w:t>Blocked</w:t></w:r></w:p>",
            &format!(r#"<w:documentProtection w:edit="{blocked}" w:enforcement="1"/>"#),
        );
        assert!(
            !super::canvas_accepts_text_input(&prot),
            "{blocked} protection must disable canvas text/IME input"
        );
    }

    let mut forms_mixed = build_canvas_test_session_xml(
        r#"<w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>LockedSec</w:t></w:r></w:p>
               <w:p><w:r><w:t>OpenFormSec</w:t></w:r></w:p>
               <w:sectPr><w:formProt w:val="0"/></w:sectPr>"#,
        r#"<w:documentProtection w:edit="forms" w:enforcement="1"/>"#,
    );
    assert!(!super::canvas_accepts_text_input(&forms_mixed));
    let forms_paras = forms_mixed.store().body().index().paragraphs().to_vec();
    let forms_part = forms_mixed.package().main_part_id().clone();
    forms_mixed
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: forms_part,
                paragraph_id: forms_paras[1],
                utf16_offset: 0,
            },
        ))
        .unwrap();
    assert!(super::canvas_accepts_text_input(&forms_mixed));

    let locked = build_canvas_test_session_xml(
        r#"<w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent></w:sdt>"#,
        "",
    );
    assert!(!super::canvas_accepts_text_input(&locked));
}

#[test]
fn shared_context_menu_snapshot_reflects_post_render_right_click_updates() {
    let cell = std::rc::Rc::new(std::cell::RefCell::new(
        super::CanvasContextMenuSnapshot::default(),
    ));
    let deferred_reader = std::rc::Rc::clone(&cell);
    assert!(deferred_reader.borrow().spelling_word.is_none());

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "tthe" }),
        ))
        .unwrap();
    *cell.borrow_mut() = super::build_context_menu_snapshot(&mut session);

    let observed = deferred_reader.borrow().clone();
    assert_eq!(observed.spelling_word.as_deref(), Some("tthe"));
    assert!(!observed.suggestions.is_empty());
}

fn assert_alt_shift_f9_route(
    modifiers: gpui_kit::Modifiers,
    key: &str,
    expected_route: super::CanvasShortcutRoute,
) -> CommandRequest {
    let ks = gpui_kit::Keystroke {
        modifiers,
        key: key.to_owned(),
        key_char: None,
    };
    let super::CanvasKeyDownHandling::Handle(dispatch) =
        super::classify_canvas_keydown(&ks, rocx_commands::KeyPlatform::Windows, false)
    else {
        panic!("expected shortcut dispatch for `{key}`");
    };
    assert!(!crate::keymap_bridge::is_allowed_read_only_dispatch(
        &dispatch
    ));
    let crate::keymap_bridge::KeyDispatch::Shortcut(req) = dispatch else {
        panic!("expected Shortcut for `{key}`");
    };
    assert_eq!(super::classify_canvas_shortcut_route(&req), expected_route);
    req
}

#[test]
fn alt_shift_x_o_and_f9_dispatch_across_selection_collapsed_explicit_and_readonly() {
    use crate::chrome_router::{ChromeActivationResult, HostChromeRouter, NoopChromeCallbacks};
    use crate::state::ActiveDialog;

    let alt_shift = gpui_kit::Modifiers {
        alt: true,
        shift: true,
        ..gpui_kit::Modifiers::default()
    };
    let _ = assert_alt_shift_f9_route(
        alt_shift,
        "x",
        super::CanvasShortcutRoute::ActivateSlot("insert.markIndexEntry"),
    );
    let _ = assert_alt_shift_f9_route(
        alt_shift,
        "o",
        super::CanvasShortcutRoute::ActivateSlot("insert.markTcEntry"),
    );
    let f9_req = assert_alt_shift_f9_route(
        gpui_kit::Modifiers::default(),
        "f9",
        super::CanvasShortcutRoute::RunCommand,
    );

    // Explicit params must preserve direct command execution instead of opening dialogs.
    let explicit_xe = CommandRequest::new(
        CommandId::new("insert.markIndexEntry").unwrap(),
        json!({ "mainEntry": "Alpha" }),
    );
    let explicit_tc = CommandRequest::new(
        CommandId::new("insert.markTcEntry").unwrap(),
        json!({ "text": "Chapter One", "level": 2, "identifier": "C" }),
    );
    assert_eq!(
        super::classify_canvas_shortcut_route(&explicit_xe),
        super::CanvasShortcutRoute::RunCommand
    );
    assert_eq!(
        super::classify_canvas_shortcut_route(&explicit_tc),
        super::CanvasShortcutRoute::RunCommand
    );
    let check_doc = CommandRequest::new(CommandId::new("proof.checkDocument").unwrap(), json!({}));
    let thesaurus =
        CommandRequest::new(CommandId::new("proof.thesaurusLookup").unwrap(), json!({}));
    let thesaurus_word = CommandRequest::new(
        CommandId::new("proof.thesaurusLookup").unwrap(),
        json!({ "word": "happy" }),
    );
    assert_eq!(
        super::classify_canvas_shortcut_route(&check_doc),
        super::CanvasShortcutRoute::ActivateSlot("tools.spelling")
    );
    assert_eq!(
        super::classify_canvas_shortcut_route(&thesaurus),
        super::CanvasShortcutRoute::ActivateSlot("tools.thesaurus")
    );
    assert_eq!(
        super::classify_canvas_shortcut_route(&thesaurus_word),
        super::CanvasShortcutRoute::RunCommand
    );

    // Collapsed caret: Alt+Shift+X and Alt+Shift+O open their respective dialogs cleanly.
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Selected Heading" }),
        ))
        .unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-m17-shortcut-dispatch")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let mut cb = NoopChromeCallbacks;

    assert_eq!(
        HostChromeRouter::activate_slot(&mut state, "insert.markIndexEntry", None, &mut cb),
        ChromeActivationResult::DialogOpened {
            slot_id: "insert.markIndexEntry",
            dialog: ActiveDialog::MarkIndexEntry,
        }
    );
    assert_eq!(
        HostChromeRouter::activate_slot(&mut state, "insert.markTcEntry", None, &mut cb),
        ChromeActivationResult::DialogOpened {
            slot_id: "insert.markTcEntry",
            dialog: ActiveDialog::MarkTocEntry,
        }
    );

    // Selected text: both slots open dialogs (and F9 updates fields directly).
    let p0 = state.session.ordered_selection().start.paragraph_id;
    let part_id = state.session.package().main_part_id().clone();
    state
        .session
        .set_selection(
            rocx_commands::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 8,
                },
            )
            .unwrap(),
        )
        .unwrap();
    assert_eq!(
        HostChromeRouter::activate_slot(&mut state, "insert.markTcEntry", None, &mut cb),
        ChromeActivationResult::DialogOpened {
            slot_id: "insert.markTcEntry",
            dialog: ActiveDialog::MarkTocEntry,
        }
    );
    assert!(state.session.execute_command(explicit_tc).unwrap().changed);
    assert!(state.session.execute_command(f9_req).is_ok());

    // Tracked changes protection blocks MarkIndexEntry/MarkTocEntry cleanly via track-changes guard.
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "trackedChanges", "enforced": true }),
        ))
        .unwrap();
    assert!(matches!(
        HostChromeRouter::activate_slot(&mut state, "insert.markTcEntry", None, &mut cb),
        ChromeActivationResult::Disabled {
            reason_key: "disabledReason.trackedOnly",
            ..
        }
    ));
    assert!(matches!(
        HostChromeRouter::activate_slot(&mut state, "insert.markIndexEntry", None, &mut cb),
        ChromeActivationResult::Disabled {
            reason_key: "disabledReason.trackedOnly",
            ..
        }
    ));

    // ReadMode / PrintPreview viewer canvas guard blocks Alt+Shift+X, Alt+Shift+O, and F9.
    assert!(!super::is_canvas_read_only(&state.session));
    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::ReadMode);
    assert!(super::is_canvas_read_only(&state.session));
    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::PrintLayout);

    // ReadOnly document protection blocks empty-param slot activation cleanly.
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "readOnly", "enforced": true }),
        ))
        .unwrap();
    assert!(matches!(
        HostChromeRouter::activate_slot(&mut state, "insert.markIndexEntry", None, &mut cb),
        ChromeActivationResult::Disabled {
            reason_key: "disabledReason.viewing",
            ..
        }
    ));
    assert!(matches!(
        HostChromeRouter::activate_slot(&mut state, "insert.markTcEntry", None, &mut cb),
        ChromeActivationResult::Disabled {
            reason_key: "disabledReason.viewing",
            ..
        }
    ));
}

#[test]
fn alt_equals_windows_routes_insert_equation_to_slot_while_explicit_runs_command() {
    use crate::chrome_router::{ChromeActivationResult, HostChromeRouter, NoopChromeCallbacks};
    use crate::state::ActiveDialog;

    let alt = gpui_kit::Modifiers {
        alt: true,
        ..gpui_kit::Modifiers::default()
    };
    let req = assert_alt_shift_f9_route(
        alt,
        "=",
        super::CanvasShortcutRoute::ActivateSlot("insert.equation"),
    );
    assert_eq!(req.command.as_str(), "insert.equation");

    let explicit = CommandRequest::new(
        CommandId::new("insert.equation").unwrap(),
        json!({ "latex": "x^2" }),
    );
    assert_eq!(
        super::classify_canvas_shortcut_route(&explicit),
        super::CanvasShortcutRoute::RunCommand
    );

    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-alt-eq-dialog-route")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let mut cb = NoopChromeCallbacks;
    assert_eq!(
        HostChromeRouter::activate_slot(&mut state, "insert.equation", None, &mut cb),
        ChromeActivationResult::DialogOpened {
            slot_id: "insert.equation",
            dialog: ActiveDialog::Equation,
        }
    );
    assert!(super::should_select_sdt_control_on_canvas_click("checkbox"));
    assert!(super::should_select_sdt_control_on_canvas_click(
        "plainText"
    ));
    assert!(!super::should_select_sdt_control_on_canvas_click(
        "legacyCheckBox"
    ));
    assert!(!super::should_select_sdt_control_on_canvas_click(
        "legacyDropDown"
    ));
    assert!(!super::should_select_sdt_control_on_canvas_click(
        "legacyTextInput"
    ));
}

#[test]
fn drawing_drag_delta_uses_mouse_down_start_point_without_teleport() {
    let rect = kurbo::Rect::new(100.0, 120.0, 220.0, 200.0);
    // Click interior of floating image during anchor drag and move by (+1, +1) pt.
    let interior_start = (142.0, 165.0);
    let delta = super::compute_drawing_drag_delta(interior_start, (143.0, 166.0));
    assert_eq!(delta, (1.0, 1.0));
    let preview = super::preview_drawing_drag(rect, super::DrawingHandleKind::Anchor, delta);
    assert!((preview.x0 - 101.0).abs() < 1e-6);
    assert!((preview.y0 - 121.0).abs() < 1e-6);

    // Click CropLeft handle (inset +10pt from rect.x0) and move (+6, 0) pt.
    let crop_start = (110.0, 160.0);
    let crop_delta = super::compute_drawing_drag_delta(crop_start, (116.0, 160.0));
    assert_eq!(crop_delta, (6.0, 0.0));
}

#[test]
fn cross_story_drawing_click_switches_story_scope_between_body_and_header() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let body_img = session
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "widthEmu": 914_400,
                "heightEmu": 914_400
            }),
        ))
        .unwrap();
    let body_drawing_id = rocx_contracts::NodeId(body_img.data["drawingId"].as_u64().unwrap());

    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.headerFooter").unwrap(),
            json!({ "kind": "header", "type": "default" }),
        ))
        .unwrap();
    let hdr_part = session
        .package()
        .parts()
        .keys()
        .find(|p| p.as_str().contains("header"))
        .unwrap()
        .clone();
    let hdr_story = super::part_id_to_story_scope(session.package(), &hdr_part).unwrap();
    let hdr_p0 = {
        let part = session.package().part(&hdr_part).unwrap();
        part.root
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| e.kind == rocx_store::NodeKind::Paragraph)
            .expect("header paragraph")
            .id
    };
    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            hdr_story,
            rocx_layout::CaretPosition {
                part_id: hdr_part.clone(),
                paragraph_id: hdr_p0,
                utf16_offset: 0,
            },
        ))
        .unwrap();
    let hdr_img = session
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "widthEmu": 457_200,
                "heightEmu": 457_200
            }),
        ))
        .unwrap();
    let hdr_drawing_id = rocx_contracts::NodeId(hdr_img.data["drawingId"].as_u64().unwrap());

    // Move caret back into Body.
    let body_part = session.package().main_part_id().clone();
    let body_p0 = session.store().body().index().paragraphs()[0];
    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: body_part.clone(),
                paragraph_id: body_p0,
                utf16_offset: 0,
            },
        ))
        .unwrap();

    let _ = session.ensure_layout().unwrap();
    let layout = session.cached_layout().unwrap().clone();
    let (_hp, hdr_rect, _) = super::selected_drawing_rect(&layout, hdr_drawing_id).unwrap();
    let hdr_hit =
        super::hit_test_drawing_at_page_point(&layout, 0, (hdr_rect.x0 + 4.0, hdr_rect.y0 + 4.0))
            .expect("hit header drawing");
    assert_eq!(hdr_hit.drawing_id, hdr_drawing_id);
    assert_eq!(hdr_hit.part_id, hdr_part);

    assert!(super::select_drawing_at_hit(&mut session, &hdr_hit));
    assert!(matches!(
        session.selection().story(),
        rocx_store::StoryScope::HeaderFooter { .. }
    ));
    assert_eq!(session.selection().focus().part_id, hdr_part);
    assert_eq!(session.selection().selected_drawing(), Some(hdr_drawing_id));

    let (_bp, body_rect, _) = super::selected_drawing_rect(&layout, body_drawing_id).unwrap();
    let body_hit =
        super::hit_test_drawing_at_page_point(&layout, 0, (body_rect.x0 + 4.0, body_rect.y0 + 4.0))
            .expect("hit body drawing");
    assert!(super::select_drawing_at_hit(&mut session, &body_hit));
    assert_eq!(session.selection().story(), &rocx_store::StoryScope::Body);
    assert_eq!(session.selection().focus().part_id, body_part);
    assert_eq!(
        session.selection().selected_drawing(),
        Some(body_drawing_id)
    );
}

#[test]
fn crop_preserves_other_edges_and_floating_top_left_resize_repositions_atomically() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let img = session
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "widthEmu": 1_270_000,
                "heightEmu": 1_270_000,
                "anchor": {
                    "mode": "square",
                    "relativeFromH": "page",
                    "offsetXEmu": 1_270_000,
                    "relativeFromV": "page",
                    "offsetYEmu": 1_270_000
                }
            }),
        ))
        .unwrap();
    let drawing_id = rocx_contracts::NodeId(img.data["drawingId"].as_u64().unwrap());

    session
        .execute_command(CommandRequest::new(
            CommandId::new("image.crop").unwrap(),
            json!({
                "drawingId": drawing_id.0,
                "left": 0,
                "top": 10_000,
                "right": 20_000,
                "bottom": 15_000
            }),
        ))
        .unwrap();
    let _ = session.ensure_layout().unwrap();
    let layout0 = session.cached_layout().unwrap().clone();
    let (_, rect0, is_floating) = super::selected_drawing_rect(&layout0, drawing_id).unwrap();
    assert!(is_floating);

    assert!(
        super::commit_drawing_drag(
            &mut session,
            drawing_id,
            super::DrawingHandleKind::CropLeft,
            rect0,
            (rect0.width() * 0.25, 0.0),
        )
        .unwrap()
    );
    let part_main = session
        .package()
        .part(session.package().main_part_id())
        .unwrap();
    let drawing_el = rocx_store::ops::find_element_in_part(part_main, drawing_id).unwrap();
    fn find_src_rect_attrs(el: &rocx_store::OoxmlElement) -> Option<(i32, i32, i32, i32)> {
        if el.kind == rocx_store::NodeKind::PictureSrcRect || el.local_name.as_ref() == "srcRect" {
            let get = |k: &str| {
                el.attributes
                    .iter()
                    .find(|a| a.local_name.as_ref() == k)
                    .and_then(|a| a.value.parse::<i32>().ok())
                    .unwrap_or(0)
            };
            return Some((get("l"), get("t"), get("r"), get("b")));
        }
        for ch in &el.children {
            if let Some(ce) = ch.as_element()
                && let Some(found) = find_src_rect_attrs(ce)
            {
                return Some(found);
            }
        }
        None
    }
    let (l, t, r, b) = find_src_rect_attrs(drawing_el).expect("srcRect present");
    assert!(l > 0);
    assert_eq!(t, 10_000);
    assert_eq!(r, 20_000);
    assert_eq!(b, 15_000);

    let _ = session.ensure_layout().unwrap();
    let layout_crop = session.cached_layout().unwrap().clone();
    let (_, rect_after_crop, _) = super::selected_drawing_rect(&layout_crop, drawing_id).unwrap();
    assert!((rect_after_crop.width() - rect0.width() * 0.75).abs() < 0.5);
    assert!((rect_after_crop.height() - rect0.height()).abs() < 0.5);
    assert!((rect_after_crop.x0 - (rect0.x0 + rect0.width() * 0.25)).abs() < 0.5);
    assert!((rect_after_crop.x1 - rect0.x1).abs() < 0.5);

    // TopLeft drag by (+20, +15) moves origin to (rect_after_crop.x0 + 20, rect_after_crop.y0 + 15) and keeps bottom-right fixed.
    assert!(
        super::commit_drawing_drag(
            &mut session,
            drawing_id,
            super::DrawingHandleKind::TopLeft,
            rect_after_crop,
            (20.0, 15.0),
        )
        .unwrap()
    );
    let _ = session.ensure_layout().unwrap();
    let layout1 = session.cached_layout().unwrap().clone();
    let (_, rect1, _) = super::selected_drawing_rect(&layout1, drawing_id).unwrap();
    assert!((rect1.x0 - (rect_after_crop.x0 + 20.0)).abs() < 0.5);
    assert!((rect1.y0 - (rect_after_crop.y0 + 15.0)).abs() < 0.5);
    assert!((rect1.x1 - rect_after_crop.x1).abs() < 0.5);
    assert!((rect1.y1 - rect_after_crop.y1).abs() < 0.5);

    // First undo restores post-crop bounds; second undo restores pre-crop bounds.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
    let _ = session.ensure_layout().unwrap();
    let layout2 = session.cached_layout().unwrap().clone();
    let (_, rect2, _) = super::selected_drawing_rect(&layout2, drawing_id).unwrap();
    assert!((rect2.x0 - rect_after_crop.x0).abs() < 0.5);
    assert!((rect2.y0 - rect_after_crop.y0).abs() < 0.5);
    assert!((rect2.width() - rect_after_crop.width()).abs() < 0.5);

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
    let _ = session.ensure_layout().unwrap();
    let layout3 = session.cached_layout().unwrap().clone();
    let (_, rect3, _) = super::selected_drawing_rect(&layout3, drawing_id).unwrap();
    assert!((rect3.x0 - rect0.x0).abs() < 0.5);
    assert!((rect3.y0 - rect0.y0).abs() < 0.5);
    assert!((rect3.width() - rect0.width()).abs() < 0.5);
}

#[test]
fn nested_hyperlink_context_menu_lookup_aligns_with_final_markup_utf16_offsets() {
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
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId9" Type="{}" Target="https://example.com/a" TargetMode="External"/><Relationship Id="rId10" Type="{}" Target="https://example.com/b" TargetMode="External"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_STYLES,
        rocx_store::REL_TYPE_HYPERLINK,
        rocx_store::REL_TYPE_HYPERLINK,
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body><w:p><w:del><w:r><w:delText>SKIP</w:delText></w:r></w:del><w:r><w:t>ab</w:t><w:noBreakHyphen/><w:sym w:font="Wingdings" w:char="F04A"/></w:r><w:ins><w:hyperlink r:id="rId9"><w:r><w:t>LINK</w:t></w:r></w:hyperlink></w:ins><w:sdt><w:sdtContent><w:hyperlink r:id="rId10"><w:r><w:t>SDT</w:t></w:r></w:hyperlink></w:sdtContent></w:sdt></w:p></w:body></w:document>"#,
        rocx_store::WML_NS,
    );
    let styles = format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS);
    let bytes = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) =
        rocx_store::OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    let p0 = session.store().body().index().paragraphs()[0];
    let p_el = rocx_store::ops::find_element_in_part(session.package().part(&part_id).unwrap(), p0)
        .unwrap()
        .clone();
    let final_text = rocx_store::project_final_paragraph_text(&p_el);
    // `ab` (2) + noBreakHyphen (1) + sym (1) + `LINK` (4) + `SDT` (3) = 11 UTF-16 units (`SKIP` excluded).
    assert_eq!(final_text.encode_utf16().count(), 11);

    // Offset 2 is before hyperlink; offset 5 is inside `<w:ins><w:hyperlink>`; offset 10 is inside `<w:sdt><w:hyperlink>`.
    assert_eq!(find_hyperlink_in_element_for_test(&p_el, 2), None);
    let id1 = find_hyperlink_in_element_for_test(&p_el, 5).expect("ins hyperlink");
    let id2 = find_hyperlink_in_element_for_test(&p_el, 10).expect("sdt hyperlink");
    assert_ne!(id1, id2);

    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id,
                paragraph_id: p0,
                utf16_offset: 5,
            },
        ))
        .unwrap();
    let snap = super::build_context_menu_snapshot(&mut session);
    assert!(snap.has_hyperlink);
    assert_eq!(snap.hyperlink_id, Some(id1));
}

struct FailingClipboard {
    kind: u8,
}

impl crate::native_io::OsClipboardBackend for FailingClipboard {
    fn read_payload(
        &mut self,
    ) -> Result<rocx_commands::ClipboardPayload, crate::native_io::NativeIoError> {
        match self.kind {
            0 => Err(crate::native_io::NativeIoError::PayloadTooLarge(
                "too big".to_owned(),
            )),
            1 => Err(crate::native_io::NativeIoError::InvalidImage(
                "corrupt png".to_owned(),
            )),
            _ => Err(crate::native_io::NativeIoError::ClipboardUnavailable(
                "no display".to_owned(),
            )),
        }
    }

    fn write_payload(
        &mut self,
        _payload: &rocx_commands::ClipboardPayload,
    ) -> Result<(), crate::native_io::NativeIoError> {
        Ok(())
    }
}

#[test]
fn paste_preparation_aborts_on_oversized_or_invalid_clipboard_without_falling_back_to_stale_session()
 {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session.set_last_clipboard(Some(rocx_commands::ClipboardPayload {
        plain_text: Some("STALE".to_owned()),
        word_html: None,
        ooxml_fragment: None,
        png_bytes: None,
    }));

    for kind in [0u8, 1u8] {
        let mut req = CommandRequest::new(CommandId::new("edit.paste").unwrap(), json!({}));
        let mut banner = None;
        let mut clip = FailingClipboard { kind };
        let status = super::prepare_paste_with_backend(&session, &mut req, &mut clip, &mut banner);
        assert_eq!(status, super::PastePrepareResult::Abort);
        assert!(banner.is_some());
    }

    let mut req = CommandRequest::new(CommandId::new("edit.paste").unwrap(), json!({}));
    let mut banner = None;
    let mut unavailable = FailingClipboard { kind: 2 };
    let status =
        super::prepare_paste_with_backend(&session, &mut req, &mut unavailable, &mut banner);
    assert_eq!(status, super::PastePrepareResult::FallbackHost);
    assert!(banner.is_none());
}

#[test]
fn ruler_with_cached_style_cascade_matches_standalone_builder() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-ruler-cascade-{nanos}"));
    let profile = ProfilePaths::from_root(root.clone());
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.indent").unwrap(),
            json!({ "leftTwips": 720, "firstLineTwips": 360 }),
        ))
        .unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    let state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let pkg = state.session.package();
    let theme = rocx_layout::ThemeCatalog::from_package(pkg);
    let compat = rocx_layout::CompatibilityProfile::from_package(pkg);
    let cascade = rocx_layout::StyleCascade::from_package(pkg, &theme, &compat);
    assert_eq!(
        RulerState::from_state(&state, &layout),
        RulerState::from_state_with_cascade(&state, &layout, &cascade)
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn gutter_pointer_drag_projection_keeps_rotate_anchor_and_text_select_moving() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Hello Gutter Drag" }),
        ))
        .unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    let geom = DocumentViewportGeometry::from_layout(&layout, 1000.0, 1.0, 1.0);
    let page0 = geom.page_screen_rect(0).unwrap();

    // Rotate handle dragged above page top edge into the gray gutter (`y < 0`) stays unclamped.
    let rotate_drag = super::CanvasPointerDrag::Drawing {
        drawing_id: rocx_contracts::NodeId(10),
        page_index: 0,
        handle: super::DrawingHandleKind::Rotate,
        initial_rect: kurbo::Rect::new(40.0, 4.0, 140.0, 84.0),
        start_page_pt: (90.0, -14.0),
        current_delta_pt: (0.0, 0.0),
        is_floating: true,
    };
    let gutter_top_pt = (page0.screen_x_px + 95.0, page0.screen_y_px - 24.0);
    assert!(
        geom.window_to_page_point((0.0, 0.0), (0.0, 0.0), gutter_top_pt)
            .is_none()
    );
    let (rot_page, rot_pt) =
        super::project_drag_target_point(&geom, (0.0, 0.0), &rotate_drag, gutter_top_pt)
            .expect("rotate drag in gutter must project");
    assert_eq!(rot_page, 0);
    assert!(rot_pt.1 < 0.0);
    assert_eq!(
        super::compute_drawing_drag_delta((90.0, -14.0), rot_pt),
        (5.0, -10.0)
    );

    // Anchor handle dragged left of left margin into gray gutter (`x < 0`) stays unclamped.
    let anchor_drag = super::CanvasPointerDrag::Drawing {
        drawing_id: rocx_contracts::NodeId(11),
        page_index: 0,
        handle: super::DrawingHandleKind::Anchor,
        initial_rect: kurbo::Rect::new(6.0, 40.0, 106.0, 140.0),
        start_page_pt: (-8.0, 40.0),
        current_delta_pt: (0.0, 0.0),
        is_floating: true,
    };
    let gutter_left_pt = (page0.screen_x_px - 20.0, page0.screen_y_px + 60.0);
    assert!(
        geom.window_to_page_point((0.0, 0.0), (0.0, 0.0), gutter_left_pt)
            .is_none()
    );
    let (anc_page, anc_pt) =
        super::project_drag_target_point(&geom, (0.0, 0.0), &anchor_drag, gutter_left_pt)
            .expect("anchor drag in gutter must project");
    assert_eq!(anc_page, 0);
    assert!(anc_pt.0 < 0.0);

    // TextSelect drag beyond right gutter clamps to page edge and extends selection.
    let p0 = session.store().body().index().paragraphs()[0];
    let anchor = rocx_layout::CaretPosition {
        part_id: session.package().main_part_id().clone(),
        paragraph_id: p0,
        utf16_offset: 0,
    };
    let text_drag = super::CanvasPointerDrag::TextSelect {
        anchor: anchor.clone(),
    };
    let gutter_right_pt = (
        page0.screen_x_px + page0.screen_width_px + 80.0,
        page0.screen_y_px + 80.0,
    );
    assert!(
        geom.window_to_page_point((0.0, 0.0), (0.0, 0.0), gutter_right_pt)
            .is_none()
    );
    let (sel_page, sel_pt) =
        super::project_drag_target_point(&geom, (0.0, 0.0), &text_drag, gutter_right_pt)
            .expect("text select beyond margin must project");
    assert_eq!(sel_page, 0);
    assert!((sel_pt.0 - page0.width_pt).abs() < 1e-6);
    assert!(super::extend_selection_during_drag(
        &mut session,
        &anchor,
        sel_page,
        sel_pt
    ));
    assert!(!session.selection().is_collapsed());
}

#[test]
fn gpui_fallback_injects_empty_plain_text_and_gutter_click_cancels_ime() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Hello" }),
        ))
        .unwrap();
    session.set_last_clipboard(Some(rocx_commands::ClipboardPayload {
        plain_text: Some("STALE_INTERNAL".to_owned()),
        word_html: None,
        ooxml_fragment: None,
        png_bytes: None,
    }));
    let state = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-canvas-fallback")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    // None or empty OS clipboard injects `plainText: ""` so stale internal clipboard is ignored.
    for empty_opt in [None, Some(String::new())] {
        let mut req = CommandRequest::new(CommandId::new("edit.paste").unwrap(), json!({}));
        super::apply_gpui_text_fallback(&state, &mut req, empty_opt);
        assert_eq!(req.params["plainText"], json!(""));
    }

    // Matching text preserves rich `last_clipboard` (leaves `plainText` unset).
    let mut same_req = CommandRequest::new(CommandId::new("edit.paste").unwrap(), json!({}));
    super::apply_gpui_text_fallback(&state, &mut same_req, Some("STALE_INTERNAL".to_owned()));
    assert!(same_req.params.get("plainText").is_none());

    // Different external text injects the new string.
    let mut ext_req = CommandRequest::new(CommandId::new("edit.paste").unwrap(), json!({}));
    super::apply_gpui_text_fallback(&state, &mut ext_req, Some("EXTERNAL".to_owned()));
    assert_eq!(ext_req.params["plainText"], json!("EXTERNAL"));

    // Gutter click cancels active IME composition cleanly; pure selection move preserves paint cache.
    let mut ime_session = state.session;
    let _ = crate::ime_bridge::DocumentImeController::replace_and_mark_text_in_range(
        &mut ime_session,
        None,
        "か",
        None,
    )
    .unwrap();
    assert!(ime_session.ime().is_active());
    assert!(super::cancel_ime_for_gutter_click(&mut ime_session));
    assert!(!ime_session.ime().is_active());

    let rev_before = ime_session.snapshot().revision;
    assert!(
        crate::ime_bridge::DocumentImeController::set_selected_text_range(&mut ime_session, 0..2)
    );
    assert_eq!(ime_session.snapshot().revision, rev_before);
    let mut caret_cache = crate::ui::status_bar::CaretFormattingCache::default();
    let (_, fmt) = caret_cache.sync(&ime_session);
    assert!(!fmt.font_family.is_empty());
}

#[test]
fn margin_comment_balloons_stack_without_overlap_mirror_for_rtl_and_hide_in_no_markup() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertPageBreak").unwrap(),
            json!({}),
        ))
        .unwrap();
    let part_id = session.package().main_part_id().clone();
    let para_id = session.store().body().index().paragraphs()[0];
    let layout = session.ensure_layout().unwrap();
    assert_eq!(layout.pages.len(), 2);

    let geometry = DocumentViewportGeometry::from_layout(layout, 1200.0, 1.0, 1.0);

    let make_thread = |id: &str, author: &str, text: &str, color: u8| rocx_review::CommentThread {
        root: rocx_review::CommentEntry {
            id: id.to_owned(),
            para_id: None,
            author: author.to_owned(),
            initials: None,
            date: None,
            text: text.to_owned(),
            ..rocx_review::CommentEntry::default()
        },
        replies: Vec::new(),
        done: false,
        anchored_part: Some(part_id.clone()),
        anchor_page: None,
        anchor_y_pt: None,
        author_color: rocx_contracts::AuthorColorIndex(color),
    };
    let threads = vec![
        make_thread("1", "Alice", "First comment on page 0", 0),
        make_thread("2", "Bob", "Second comment on page 0", 1),
        make_thread("3", "Carol", "Third comment on page 0", 2),
        make_thread("4", "Alice", "Fourth comment on page 1", 0),
    ];
    let anchors = vec![
        (
            0,
            rocx_layout::PageCommentAnchor {
                comment_id: "1".to_owned(),
                part_id: part_id.clone(),
                paragraph_id: para_id,
                anchor_y_pt: 72.0,
            },
        ),
        (
            0,
            rocx_layout::PageCommentAnchor {
                comment_id: "2".to_owned(),
                part_id: part_id.clone(),
                paragraph_id: para_id,
                anchor_y_pt: 72.0,
            },
        ),
        (
            0,
            rocx_layout::PageCommentAnchor {
                comment_id: "3".to_owned(),
                part_id: part_id.clone(),
                paragraph_id: para_id,
                anchor_y_pt: 72.0,
            },
        ),
        (
            1,
            rocx_layout::PageCommentAnchor {
                comment_id: "4".to_owned(),
                part_id: part_id.clone(),
                paragraph_id: para_id,
                anchor_y_pt: 72.0,
            },
        ),
    ];

    let default_filter = rocx_contracts::MarkupFilter::default();
    let ltr: Vec<super::CanvasCommentBalloon> = super::layout_margin_comment_balloons(
        &threads,
        &anchors,
        &geometry,
        rocx_contracts::MarkupViewMode::AllMarkup,
        &default_filter,
        Some("2"),
        false,
    );
    assert_eq!(ltr.len(), 4);
    assert!(!ltr[0].active);
    assert!(ltr[1].active);
    for pair in ltr.windows(2) {
        assert!(
            pair[0].card_y_px + pair[0].card_height_px + 4.0 <= pair[1].card_y_px,
            "overlapping balloons: {:?} vs {:?}",
            pair[0],
            pair[1]
        );
    }
    for balloon in &ltr {
        let page = geometry.page_screen_rect(balloon.page_index).unwrap();
        assert!(balloon.card_x_px > page.screen_x_px + page.screen_width_px);
        assert!(balloon.card_x_px + balloon.card_width_px <= geometry.total_width_px);
    }

    let rtl = super::layout_margin_comment_balloons(
        &threads,
        &anchors,
        &geometry,
        rocx_contracts::MarkupViewMode::SimpleMarkup,
        &default_filter,
        None,
        true,
    );
    assert_eq!(rtl.len(), 4);
    for balloon in &rtl {
        let page = geometry.page_screen_rect(balloon.page_index).unwrap();
        assert!(balloon.card_x_px + balloon.card_width_px < page.screen_x_px);
        assert!(balloon.card_x_px >= 0.0);
    }

    assert!(
        super::layout_margin_comment_balloons(
            &threads,
            &anchors,
            &geometry,
            rocx_contracts::MarkupViewMode::NoMarkup,
            &default_filter,
            None,
            false,
        )
        .is_empty()
    );
    assert!(
        super::layout_margin_comment_balloons(
            &threads,
            &anchors,
            &geometry,
            rocx_contracts::MarkupViewMode::Original,
            &default_filter,
            None,
            false,
        )
        .is_empty()
    );
    let hide_comments = rocx_contracts::MarkupFilter {
        show_comments: false,
        ..rocx_contracts::MarkupFilter::default()
    };
    assert!(
        super::layout_margin_comment_balloons(
            &threads,
            &anchors,
            &geometry,
            rocx_contracts::MarkupViewMode::AllMarkup,
            &hide_comments,
            None,
            false,
        )
        .is_empty()
    );

    let narrow_geom = DocumentViewportGeometry::from_layout(layout, 660.0, 1.0, 1.0);
    assert!(
        super::layout_margin_comment_balloons(
            &threads,
            &anchors,
            &narrow_geom,
            rocx_contracts::MarkupViewMode::AllMarkup,
            &default_filter,
            None,
            false,
        )
        .is_empty()
    );

    let mut hide_bob = rocx_contracts::MarkupFilter::default();
    hide_bob.hidden_authors.insert("Bob".to_owned());
    let filtered = super::layout_margin_comment_balloons(
        &threads,
        &anchors,
        &geometry,
        rocx_contracts::MarkupViewMode::AllMarkup,
        &hide_bob,
        None,
        false,
    );
    assert_eq!(filtered.len(), 3);
    assert!(filtered.iter().all(|b| b.author != "Bob"));
}

#[test]
fn context_menu_snapshot_exposes_review_comment_and_accept_reject_actions() {
    let mut normal = build_canvas_test_session_xml(
        r#"<w:p><w:r><w:t xml:space="preserve">Plain </w:t></w:r><w:ins w:id="1" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t>Tracked</w:t></w:r></w:ins></w:p>"#,
        "",
    );
    normal.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
    let para_id = normal.store().body().index().paragraphs()[0];
    let part_id = normal.package().main_part_id().clone();

    normal
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: para_id,
                utf16_offset: 2,
            },
        ))
        .unwrap();
    let snap_plain = super::build_context_menu_snapshot(&mut normal);
    assert!(snap_plain.can_add_comment);
    assert_eq!(snap_plain.active_revision_group_id, None);
    assert!(!snap_plain.can_accept_change);
    assert!(!snap_plain.can_reject_change);

    normal
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: para_id,
                utf16_offset: 8,
            },
        ))
        .unwrap();
    let snap_tracked = super::build_context_menu_snapshot(&mut normal);
    assert!(snap_tracked.can_add_comment);
    assert!(snap_tracked.active_revision_group_id.is_some());
    assert!(snap_tracked.can_accept_change);
    assert!(snap_tracked.can_reject_change);

    let mut comments_only = build_canvas_test_session_xml(
        r#"<w:p><w:r><w:t>CommentAllowed</w:t></w:r></w:p>"#,
        r#"<w:documentProtection w:edit="comments" w:enforcement="1"/>"#,
    );
    let snap_comments = super::build_context_menu_snapshot(&mut comments_only);
    assert!(snap_comments.can_add_comment);
    assert_eq!(snap_comments.active_revision_group_id, None);

    let mut read_only = build_canvas_test_session_xml(
        r#"<w:p><w:r><w:t>ReadOnly</w:t></w:r></w:p>"#,
        r#"<w:documentProtection w:edit="readOnly" w:enforcement="1"/>"#,
    );
    let snap_ro = super::build_context_menu_snapshot(&mut read_only);
    assert!(!snap_ro.can_add_comment);

    let mut tracked_only = build_canvas_test_session_xml(
        r#"<w:p><w:ins w:id="1" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t>TrackedProt</w:t></w:r></w:ins></w:p>"#,
        r#"<w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
    );
    tracked_only.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
    let snap_tc = super::build_context_menu_snapshot(&mut tracked_only);
    assert!(snap_tc.can_add_comment);
    assert!(snap_tc.active_revision_group_id.is_some());
    assert!(!snap_tc.can_accept_change);
    assert!(!snap_tc.can_reject_change);

    // Locked content control revision surfaces group id but disables accept/reject.
    let mut locked_rev = build_canvas_test_session_xml(
        r#"<w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:del w:id="9" w:author="Bob" w:date="2026-11-22T10:00:00Z"><w:r><w:delText>LockedDel</w:delText></w:r></w:del></w:p></w:sdtContent></w:sdt>"#,
        "",
    );
    locked_rev.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
    let snap_locked = super::build_context_menu_snapshot(&mut locked_rev);
    assert!(snap_locked.active_revision_group_id.is_some());
    assert!(!snap_locked.can_accept_change);
    assert!(!snap_locked.can_reject_change);

    // Default NoMarkup session still exposes tracked insertion under caret and resolves via groupId.
    let mut no_markup_ins = build_canvas_test_session_xml(
        r#"<w:p><w:ins w:id="5" w:author="Alice"><w:r><w:t>InsText</w:t></w:r></w:ins></w:p>"#,
        "",
    );
    let snap_nm = super::build_context_menu_snapshot(&mut no_markup_ins);
    let gid = snap_nm
        .active_revision_group_id
        .expect("tracked insertion detected at caret");
    assert!(snap_nm.can_accept_change);
    assert!(snap_nm.can_reject_change);
    let accepted = no_markup_ins
        .execute_command(CommandRequest::new(
            CommandId::new("review.acceptChange").unwrap(),
            json!({ "groupId": gid }),
        ))
        .expect("accept by groupId");
    assert!(accepted.changed);
    let snap_after = super::build_context_menu_snapshot(&mut no_markup_ins);
    assert_eq!(snap_after.active_revision_group_id, None);
}

#[test]
fn a11y_snapshot_cache_invalidates_on_markup_mode_and_filter_changes_at_same_revision() {
    let mut session = build_canvas_test_session_xml(
        r#"<w:p><w:r><w:t xml:space="preserve">Keep </w:t></w:r><w:del w:id="1" w:author="Bob" w:date="2026-11-22T10:00:00Z"><w:r><w:delText xml:space="preserve">old </w:delText></w:r></w:del><w:ins w:id="2" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t>new</w:t></w:r></w:ins></w:p>"#,
        "",
    );
    let rev = session.snapshot().revision;
    let cache = std::cell::RefCell::new(None);
    let visible_pages = [0usize];

    session.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
    let geom_all = {
        let layout = session.ensure_layout().expect("all markup layout");
        DocumentViewportGeometry::from_layout(layout, 1024.0, 1.0, 1.0)
    };
    let all_snap = super::resolve_a11y_snapshot_for_session(
        &cache,
        &session,
        &visible_pages,
        &geom_all,
        1.0,
        (0.0, 0.0),
    );
    assert_eq!(all_snap.runs[0].utf8_text, "Keep old new");

    // Switching to Original invalidates cached layout; resolving before re-layout must clear
    // the stale cached snapshot and wait cleanly for the fresh layout.
    session.set_markup_mode(rocx_contracts::MarkupViewMode::Original);
    let dirty_snap = super::resolve_a11y_snapshot_for_session(
        &cache,
        &session,
        &visible_pages,
        &geom_all,
        1.0,
        (0.0, 0.0),
    );
    assert!(dirty_snap.runs.is_empty());
    assert!(cache.borrow().is_none());

    // Resolving Original after layout at identical revision and same-page geometry rebuilds cache.
    let geom_orig = {
        let layout = session.ensure_layout().expect("original layout");
        DocumentViewportGeometry::from_layout(layout, 1024.0, 1.0, 1.0)
    };
    assert_eq!(session.snapshot().revision, rev);
    assert_eq!(geom_orig.pages.len(), geom_all.pages.len());
    let orig_snap = super::resolve_a11y_snapshot_for_session(
        &cache,
        &session,
        &visible_pages,
        &geom_orig,
        1.0,
        (0.0, 0.0),
    );
    assert_eq!(orig_snap.runs[0].utf8_text, "Keep old ");
    assert!(cache.borrow().is_some());

    // Switching back to AllMarkup and hiding Bob's deletion must also invalidate cache.
    session.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
    let mut filter = rocx_contracts::MarkupFilter::default();
    filter.hidden_authors.insert("Bob".to_owned());
    session.set_markup_filter(filter);
    let geom_filtered = {
        let layout = session.ensure_layout().expect("filtered layout");
        DocumentViewportGeometry::from_layout(layout, 1024.0, 1.0, 1.0)
    };
    let filtered_snap = super::resolve_a11y_snapshot_for_session(
        &cache,
        &session,
        &visible_pages,
        &geom_filtered,
        1.0,
        (0.0, 0.0),
    );
    assert_eq!(filtered_snap.runs[0].utf8_text, "Keep new");

    // Changing only origin must hit the cache and shift bounds by the delta.
    let shifted_snap = super::resolve_a11y_snapshot_for_session(
        &cache,
        &session,
        &visible_pages,
        &geom_filtered,
        1.0,
        (20.0, -40.0),
    );
    assert_eq!(
        shifted_snap.runs[0].bounds_px.unwrap().origin.x,
        filtered_snap.runs[0].bounds_px.unwrap().origin.x + gpui_kit::px(20.0)
    );
    assert_eq!(
        shifted_snap.runs[0].bounds_px.unwrap().origin.y,
        filtered_snap.runs[0].bounds_px.unwrap().origin.y + gpui_kit::px(-40.0)
    );
    let (_, cached_origin, _) = cache.borrow().clone().unwrap();
    assert_eq!(cached_origin, (0.0, 0.0));
}

#[test]
fn page_navigation_key_maps_unmodified_and_shift_page_keys_only() {
    let key = |modifiers: gpui_kit::Modifiers, name: &str| gpui_kit::Keystroke {
        modifiers,
        key: name.to_owned(),
        key_char: None,
    };
    assert_eq!(
        page_navigation_key(&key(gpui_kit::Modifiers::default(), "pagedown")),
        Some((PageDirection::Down, false))
    );
    assert_eq!(
        page_navigation_key(&key(gpui_kit::Modifiers::shift(), "pageup")),
        Some((PageDirection::Up, true))
    );
    assert_eq!(
        page_navigation_key(&key(gpui_kit::Modifiers::control(), "pagedown")),
        None
    );
    assert_eq!(
        page_navigation_key(&key(gpui_kit::Modifiers::alt(), "pageup")),
        None
    );
    assert_eq!(
        page_navigation_key(&key(gpui_kit::Modifiers::default(), "a")),
        None
    );
}

fn build_n_page_letter_layout(page_count: usize) -> rocx_layout::DocumentLayout {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    for idx in 1..page_count {
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": format!("Page {idx}") }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertPageBreak").unwrap(),
                json!({}),
            ))
            .unwrap();
    }
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": format!("Page {page_count}") }),
        ))
        .unwrap();
    session.ensure_layout().unwrap().clone()
}

#[test]
fn multi_page_geometry_places_pages_side_by_side_and_hit_tests_2d_rows() {
    let layout = build_n_page_letter_layout(5);
    assert_eq!(layout.pages.len(), 5);

    let zoom = 0.75;
    let vp_w = 1200.0;
    let ltr_cfg = super::ViewportLayoutConfig {
        spread_mode: rocx_contracts::PageSpreadMode::MultiPage,
        hide_whitespace: false,
        is_rtl: false,
        forced_columns: None,
    };
    let geom = DocumentViewportGeometry::from_layout_with_config(&layout, vp_w, zoom, 1.0, ltr_cfg);
    assert_eq!(geom.pages.len(), 5);

    let p0 = geom.page_screen_rect(0).unwrap();
    let p1 = geom.page_screen_rect(1).unwrap();
    let p2 = geom.page_screen_rect(2).unwrap();
    let p3 = geom.page_screen_rect(3).unwrap();
    let p4 = geom.page_screen_rect(4).unwrap();

    // 2-column centered rows: (0,1), (2,3), (4).
    assert!((p0.screen_y_px - p1.screen_y_px).abs() < 1e-6);
    assert!(p0.screen_x_px < p1.screen_x_px);
    assert!((p2.screen_y_px - p3.screen_y_px).abs() < 1e-6);
    assert!(p2.screen_y_px > p0.screen_y_px + p0.screen_height_px);
    assert!((p2.screen_x_px - p0.screen_x_px).abs() < 1e-6);
    assert!((p3.screen_x_px - p1.screen_x_px).abs() < 1e-6);
    assert!(p4.screen_y_px > p2.screen_y_px + p2.screen_height_px);
    assert!((p4.screen_x_px - (vp_w - p4.screen_width_px) * 0.5).abs() < 1e-6);
    // Symmetric centering for Row 0.
    let left_margin = p0.screen_x_px;
    let right_margin = vp_w - (p1.screen_x_px + p1.screen_width_px);
    assert!((left_margin - right_margin).abs() < 1e-6);

    let origin = (10.0, 20.0);
    let scroll = (-15.0, -30.0);
    // Hit both left and right columns at the exact same screen Y.
    for (expected_idx, page_pt) in [(0usize, (120.0, 250.0)), (1usize, (310.0, 250.0))] {
        let wpt = geom
            .page_to_window_point(origin, scroll, expected_idx, page_pt)
            .unwrap();
        let hit = geom.window_to_page_point(origin, scroll, wpt).unwrap();
        assert_eq!(hit.0, expected_idx);
        assert!((hit.1.0 - page_pt.0).abs() < 1e-6);
        assert!((hit.1.1 - page_pt.1).abs() < 1e-6);
    }

    // Gap between left and right columns returns None from exact hit-test, and nearest picks closer column.
    let gap_mid_x = (p0.screen_x_px + p0.screen_width_px + p1.screen_x_px) * 0.5;
    let row0_y = origin.1 + scroll.1 + p0.screen_y_px + 100.0;
    assert!(
        geom.window_to_page_point(origin, scroll, (origin.0 + scroll.0 + gap_mid_x, row0_y))
            .is_none()
    );
    let near_right = geom
        .window_to_nearest_page_point(
            origin,
            scroll,
            (origin.0 + scroll.0 + gap_mid_x + 2.0, row0_y),
        )
        .unwrap();
    assert_eq!(near_right.0, 1);
    assert!(near_right.1.0.abs() < 1e-6);

    let near_outer_right = geom
        .window_to_nearest_page_point(
            origin,
            scroll,
            (
                origin.0 + scroll.0 + p1.screen_x_px + p1.screen_width_px + 30.0,
                row0_y,
            ),
        )
        .unwrap();
    assert_eq!(near_outer_right.0, 1);
    assert!((near_outer_right.1.0 - p1.width_pt).abs() < 1e-6);

    // RTL flips column order inside each row (page 1 on left, page 0 on right).
    let rtl_cfg = super::ViewportLayoutConfig {
        is_rtl: true,
        ..ltr_cfg
    };
    let rtl_geom =
        DocumentViewportGeometry::from_layout_with_config(&layout, vp_w, zoom, 1.0, rtl_cfg);
    let rp0 = rtl_geom.page_screen_rect(0).unwrap();
    let rp1 = rtl_geom.page_screen_rect(1).unwrap();
    assert!(rp1.screen_x_px < rp0.screen_x_px);
    let rtl_left_gutter = (
        origin.0 + scroll.0 + rp1.screen_x_px - 20.0,
        origin.1 + scroll.1 + rp1.screen_y_px + 80.0,
    );
    let rtl_near = rtl_geom
        .window_to_nearest_page_point(origin, scroll, rtl_left_gutter)
        .unwrap();
    assert_eq!(rtl_near.0, 1);
}

#[test]
fn book_view_geometry_offsets_cover_page_and_pairs_facing_spreads() {
    let layout = build_n_page_letter_layout(5);
    let zoom = 0.75;
    let vp_w = 1200.0;

    let ltr_cfg = super::ViewportLayoutConfig {
        spread_mode: rocx_contracts::PageSpreadMode::BookView,
        hide_whitespace: false,
        is_rtl: false,
        forced_columns: None,
    };
    let geom = DocumentViewportGeometry::from_layout_with_config(&layout, vp_w, zoom, 1.0, ltr_cfg);
    let p0 = geom.page_screen_rect(0).unwrap();
    let p1 = geom.page_screen_rect(1).unwrap();
    let p2 = geom.page_screen_rect(2).unwrap();
    let p3 = geom.page_screen_rect(3).unwrap();
    let p4 = geom.page_screen_rect(4).unwrap();

    // Cover page 0 occupies the right slot of Row 0, aligned with right pages 2 and 4.
    assert!(!p0.is_book_left && p0.is_book_right);
    assert!(p1.is_book_left && !p1.is_book_right);
    assert!(!p2.is_book_left && p2.is_book_right);
    assert!(p3.is_book_left && !p3.is_book_right);
    assert!(!p4.is_book_left && p4.is_book_right);
    assert!((p0.screen_x_px - p2.screen_x_px).abs() < 1e-6);
    assert!((p2.screen_x_px - p4.screen_x_px).abs() < 1e-6);
    assert!((p1.screen_y_px - p2.screen_y_px).abs() < 1e-6);
    assert!((p3.screen_y_px - p4.screen_y_px).abs() < 1e-6);

    // Facing pairs abut across the spine gap.
    let spine_gap_12 = p2.screen_x_px - (p1.screen_x_px + p1.screen_width_px);
    let spine_gap_34 = p4.screen_x_px - (p3.screen_x_px + p3.screen_width_px);
    assert!((spine_gap_12 - super::BOOK_SPINE_GAP_PX).abs() < 1e-6);
    assert!((spine_gap_34 - super::BOOK_SPINE_GAP_PX).abs() < 1e-6);
    assert!(spine_gap_12 < PAGE_GAP_PT * zoom);

    let origin = (15.0, 25.0);
    let scroll = (-10.0, -40.0);
    for idx in 0..5 {
        let pt = (140.0 + (idx as f64) * 20.0, 220.0);
        let wpt = geom.page_to_window_point(origin, scroll, idx, pt).unwrap();
        let hit = geom.window_to_page_point(origin, scroll, wpt).unwrap();
        assert_eq!(hit.0, idx);
        assert!((hit.1.0 - pt.0).abs() < 1e-6);
        assert!((hit.1.1 - pt.1).abs() < 1e-6);
    }

    // RTL places cover page 0 in the left slot and reverses facing pairs (2 left, 1 right; 4 left, 3 right).
    let rtl_cfg = super::ViewportLayoutConfig {
        is_rtl: true,
        ..ltr_cfg
    };
    let rtl_geom =
        DocumentViewportGeometry::from_layout_with_config(&layout, vp_w, zoom, 1.0, rtl_cfg);
    let rp0 = rtl_geom.page_screen_rect(0).unwrap();
    let rp1 = rtl_geom.page_screen_rect(1).unwrap();
    let rp2 = rtl_geom.page_screen_rect(2).unwrap();
    assert!(rp0.is_book_left && !rp0.is_book_right);
    assert!(rp2.is_book_left && !rp2.is_book_right);
    assert!(!rp1.is_book_left && rp1.is_book_right);
    assert!((rp0.screen_x_px - rp2.screen_x_px).abs() < 1e-6);
    assert!(
        ((rp1.screen_x_px - (rp2.screen_x_px + rp2.screen_width_px)) - super::BOOK_SPINE_GAP_PX)
            .abs()
            < 1e-6
    );
}

#[test]
fn hide_whitespace_clips_vertical_margins_and_preserves_page_coordinate_mapping() {
    let layout = build_n_page_letter_layout(2);
    let zoom = 1.25;
    let normal_geom = DocumentViewportGeometry::from_layout(&layout, 1000.0, zoom, 1.0);
    let hide_cfg = super::ViewportLayoutConfig {
        spread_mode: rocx_contracts::PageSpreadMode::SinglePage,
        hide_whitespace: true,
        is_rtl: false,
        forced_columns: None,
    };
    let hide_geom =
        DocumentViewportGeometry::from_layout_with_config(&layout, 1000.0, zoom, 1.0, hide_cfg);

    let p0 = hide_geom.page_screen_rect(0).unwrap();
    let p1 = hide_geom.page_screen_rect(1).unwrap();
    let c0 = layout.pages[0].content_rect;
    let c1 = layout.pages[1].content_rect;

    assert!((p0.visible_y_min_pt - c0.y0).abs() < 1e-6);
    assert!((p0.visible_y_max_pt - c0.y1).abs() < 1e-6);
    assert!(p0.visible_y_min_pt > 0.0);
    assert!(p0.visible_y_max_pt < p0.height_pt);
    assert!(
        (p0.screen_height_px - (p0.visible_y_max_pt - p0.visible_y_min_pt) * zoom).abs() < 1e-6
    );
    // Page gap collapsed cleanly between p0 and p1.
    assert!((p1.screen_y_px - (p0.screen_y_px + p0.screen_height_px)).abs() < 1e-6);
    assert!(hide_geom.total_height_px < normal_geom.total_height_px);

    let origin = (22.0, 80.0);
    let scroll = (0.0, -50.0);
    let target_0 = (140.0, c0.y0 + 36.0);
    let win_0 = hide_geom
        .page_to_window_point(origin, scroll, 0, target_0)
        .unwrap();
    let hit_0 = hide_geom
        .window_to_page_point(origin, scroll, win_0)
        .unwrap();
    assert_eq!(hit_0.0, 0);
    assert!((hit_0.1.0 - target_0.0).abs() < 1e-6);
    assert!((hit_0.1.1 - target_0.1).abs() < 1e-6);

    let target_1 = (180.0, c1.y1 - 24.0);
    let win_1 = hide_geom
        .page_to_window_point(origin, scroll, 1, target_1)
        .unwrap();
    let hit_1 = hide_geom
        .window_to_page_point(origin, scroll, win_1)
        .unwrap();
    assert_eq!(hit_1.0, 1);
    assert!((hit_1.1.0 - target_1.0).abs() < 1e-6);
    assert!((hit_1.1.1 - target_1.1).abs() < 1e-6);

    // Hide Whitespace is inactive in MultiPage mode.
    let multi_hide = DocumentViewportGeometry::from_layout_with_config(
        &layout,
        1200.0,
        0.75,
        1.0,
        super::ViewportLayoutConfig {
            spread_mode: rocx_contracts::PageSpreadMode::MultiPage,
            hide_whitespace: true,
            is_rtl: false,
            forced_columns: None,
        },
    );
    let mp0 = multi_hide.page_screen_rect(0).unwrap();
    assert!((mp0.visible_y_min_pt - 0.0).abs() < 1e-6);
    assert!((mp0.visible_y_max_pt - mp0.height_pt).abs() < 1e-6);
}

#[test]
fn book_view_even_starting_page_number_pairs_without_cover() {
    let base_even = build_n_page_letter_layout(4);
    let even_pages: Vec<std::sync::Arc<rocx_layout::PageLayout>> = base_even
        .pages
        .iter()
        .enumerate()
        .map(|(idx, p)| {
            let mut cloned = (**p).clone();
            cloned.display_page_number = (idx as u32) + 2;
            std::sync::Arc::new(cloned)
        })
        .collect();
    let layout_even = rocx_layout::DocumentLayout {
        pages: std::sync::Arc::from(even_pages),
        ..base_even
    };
    let book_even = DocumentViewportGeometry::from_layout_with_config(
        &layout_even,
        1200.0,
        0.75,
        1.0,
        super::ViewportLayoutConfig {
            spread_mode: rocx_contracts::PageSpreadMode::BookView,
            hide_whitespace: false,
            is_rtl: false,
            forced_columns: None,
        },
    );
    let p0 = book_even.page_screen_rect(0).unwrap();
    let p1 = book_even.page_screen_rect(1).unwrap();
    let p2 = book_even.page_screen_rect(2).unwrap();
    let p3 = book_even.page_screen_rect(3).unwrap();
    assert!(p0.is_book_left && p1.is_book_right);
    assert!((p0.screen_y_px - p1.screen_y_px).abs() < 1e-6);
    assert!(p2.is_book_left && p3.is_book_right);
    assert!((p2.screen_y_px - p3.screen_y_px).abs() < 1e-6);
    assert_eq!(super::compute_book_spine_seams(&book_even).len(), 2);
}

#[test]
fn viewport_layout_edge_cases_cover_forced_columns_seams_hairlines_balloons_and_a11y_key() {
    // Empty layout & non-finite zoom/width fallback cleanly.
    let layout_5 = build_n_page_letter_layout(5);
    let mut empty = layout_5.clone();
    empty.pages = std::sync::Arc::from([]);
    let empty_geom = DocumentViewportGeometry::from_layout_with_config(
        &empty,
        f64::NAN,
        -2.0,
        1.0,
        super::ViewportLayoutConfig::default(),
    );
    assert!(empty_geom.pages.is_empty());
    assert!((empty_geom.total_width_px - 800.0).abs() < 1e-6);
    assert!((empty_geom.zoom - 1.0).abs() < 1e-6);
    assert!(
        empty_geom
            .window_to_page_point((0.0, 0.0), (0.0, 0.0), (10.0, 10.0))
            .is_none()
    );
    assert!(
        empty_geom
            .window_to_nearest_page_point((0.0, 0.0), (0.0, 0.0), (10.0, 10.0))
            .is_none()
    );

    // Forced 3-column grid arranges 5 pages into rows (0,1,2) and (3,4).
    let grid_3 = DocumentViewportGeometry::from_layout_with_config(
        &layout_5,
        1200.0,
        0.5,
        1.0,
        super::ViewportLayoutConfig {
            spread_mode: rocx_contracts::PageSpreadMode::MultiPage,
            hide_whitespace: false,
            is_rtl: false,
            forced_columns: Some(3),
        },
    );
    assert!(
        (grid_3.page_screen_rect(0).unwrap().screen_y_px
            - grid_3.page_screen_rect(2).unwrap().screen_y_px)
            .abs()
            < 1e-6
    );
    assert!(
        grid_3.page_screen_rect(3).unwrap().screen_y_px
            > grid_3.page_screen_rect(0).unwrap().screen_y_px
    );

    // Book View spine seams & 2-page trailing verso orphan.
    let book_5 = DocumentViewportGeometry::from_layout_with_config(
        &layout_5,
        1200.0,
        0.75,
        1.0,
        super::ViewportLayoutConfig {
            spread_mode: rocx_contracts::PageSpreadMode::BookView,
            hide_whitespace: false,
            is_rtl: false,
            forced_columns: None,
        },
    );
    let seams = super::compute_book_spine_seams(&book_5);
    assert_eq!(seams.len(), 2);
    assert!((seams[0].width() - super::BOOK_SPINE_GAP_PX).abs() < 1e-6);

    let layout_2 = build_n_page_letter_layout(2);
    let book_2_rtl = DocumentViewportGeometry::from_layout_with_config(
        &layout_2,
        1200.0,
        0.75,
        1.0,
        super::ViewportLayoutConfig {
            spread_mode: rocx_contracts::PageSpreadMode::BookView,
            hide_whitespace: false,
            is_rtl: true,
            forced_columns: None,
        },
    );
    assert!(book_2_rtl.page_screen_rect(0).unwrap().is_book_left);
    assert!(book_2_rtl.page_screen_rect(1).unwrap().is_book_right);
    assert!(super::compute_book_spine_seams(&book_2_rtl).is_empty());

    // Hide Whitespace 2px page-break hairline & overlay vertical band clipping.
    let hide_2 = DocumentViewportGeometry::from_layout_with_config(
        &layout_2,
        1000.0,
        1.0,
        1.0,
        super::ViewportLayoutConfig {
            spread_mode: rocx_contracts::PageSpreadMode::SinglePage,
            hide_whitespace: true,
            is_rtl: false,
            forced_columns: None,
        },
    );
    let hairlines = super::compute_hide_whitespace_hairlines(&hide_2);
    assert_eq!(hairlines.len(), 1);
    assert!((hairlines[0].height() - 2.0).abs() < 1e-6);
    let hp0 = hide_2.page_screen_rect(0).unwrap();
    assert!(
        super::clip_rect_to_visible_band(hp0, kurbo::Rect::new(10.0, 0.0, 50.0, 30.0)).is_none()
    );
    let clipped_sel =
        super::clip_rect_to_visible_band(hp0, kurbo::Rect::new(10.0, 50.0, 50.0, 120.0))
            .expect("overlapping band clips cleanly");
    assert!((clipped_sel.y0 - hp0.visible_y_min_pt).abs() < 1e-6);
    assert!((clipped_sel.y1 - 120.0).abs() < 1e-6);

    // Book View comment balloons on left-column page move to unobstructed outer left margin.
    let threads = vec![rocx_review::CommentThread {
        root: rocx_review::CommentEntry {
            id: "c1".to_owned(),
            para_id: None,
            author: "Alice".to_owned(),
            initials: None,
            date: None,
            text: "Left spread comment".to_owned(),
            ..rocx_review::CommentEntry::default()
        },
        replies: Vec::new(),
        done: false,
        anchored_part: None,
        anchor_page: None,
        anchor_y_pt: None,
        author_color: rocx_contracts::AuthorColorIndex(0),
    }];
    let anchors = vec![(
        1usize,
        rocx_layout::PageCommentAnchor {
            comment_id: "c1".to_owned(),
            part_id: rocx_contracts::PartId::new("word/document.xml").unwrap(),
            paragraph_id: NodeId(1),
            anchor_y_pt: 150.0,
        },
    )];
    let wide_book = DocumentViewportGeometry::from_layout_with_config(
        &layout_5,
        1600.0,
        0.75,
        1.0,
        super::ViewportLayoutConfig {
            spread_mode: rocx_contracts::PageSpreadMode::BookView,
            hide_whitespace: false,
            is_rtl: false,
            forced_columns: None,
        },
    );
    let balloons = super::layout_margin_comment_balloons(
        &threads,
        &anchors,
        &wide_book,
        rocx_contracts::MarkupViewMode::AllMarkup,
        &rocx_contracts::MarkupFilter::default(),
        None,
        false,
    );
    assert_eq!(balloons.len(), 1);
    let bp1 = wide_book.page_screen_rect(1).unwrap();
    assert!(balloons[0].card_x_px + balloons[0].card_width_px <= bp1.screen_x_px);

    // A11y cache invalidates when viewport config changes on identical session/layout/revision.
    let mut s_mut = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let l1 = s_mut.ensure_layout().unwrap().clone();
    let a11y_cache = std::cell::RefCell::new(None);
    let g_single = DocumentViewportGeometry::from_layout(&l1, 1000.0, 1.0, 1.0);
    let g_hide = DocumentViewportGeometry::from_layout_with_config(
        &l1,
        1000.0,
        1.0,
        1.0,
        super::ViewportLayoutConfig {
            spread_mode: rocx_contracts::PageSpreadMode::SinglePage,
            hide_whitespace: true,
            is_rtl: false,
            forced_columns: None,
        },
    );
    let snap_a = super::resolve_a11y_snapshot_for_session(
        &a11y_cache,
        &s_mut,
        &[0],
        &g_single,
        1.0,
        (0.0, 0.0),
    );
    let snap_b = super::resolve_a11y_snapshot_for_session(
        &a11y_cache,
        &s_mut,
        &[0],
        &g_hide,
        1.0,
        (0.0, 0.0),
    );
    assert!(
        snap_b.runs[0].bounds_px.unwrap().origin.y < snap_a.runs[0].bounds_px.unwrap().origin.y
    );
}

#[test]
fn web_and_draft_viewport_geometry_suppresses_sheet_shadow_and_pads_web_flush() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "View mode geometry check" }),
        ))
        .unwrap();

    let print_layout = session.ensure_layout().unwrap().clone();
    let geom_print = DocumentViewportGeometry::from_layout(&print_layout, 1000.0, 1.0, 1.0);
    assert!(geom_print.shows_sheet_shadow());

    session.set_view_mode(rocx_contracts::DocumentViewMode::WebLayout);
    session.set_viewport_width_pt(Some(800.0));
    let web_layout = session.ensure_layout().unwrap().clone();
    let geom_web = DocumentViewportGeometry::from_layout(&web_layout, 800.0, 1.0, 1.0);
    assert!(!geom_web.shows_sheet_shadow());
    assert_eq!(geom_web.pages.len(), 1);
    assert!((geom_web.pages[0].screen_x_px - 0.0).abs() < 1e-6);
    assert!((geom_web.pages[0].screen_y_px - 0.0).abs() < 1e-6);

    session.set_view_mode(rocx_contracts::DocumentViewMode::Draft);
    let draft_layout = session.ensure_layout().unwrap().clone();
    let geom_draft = DocumentViewportGeometry::from_layout(&draft_layout, 1000.0, 1.0, 1.0);
    assert!(!geom_draft.shows_sheet_shadow());
    assert_eq!(geom_draft.pages.len(), 1);
    let p0 = geom_draft.pages[0];
    let mapped = geom_draft
        .window_to_page_point(
            (0.0, 0.0),
            (0.0, 0.0),
            (p0.screen_x_px + 80.0, p0.screen_y_px + 30.0),
        )
        .expect("hit draft sheet");
    assert_eq!(mapped.0, 0);

    for spread_mode in [
        rocx_contracts::PageSpreadMode::BookView,
        rocx_contracts::PageSpreadMode::SinglePage,
    ] {
        let hostile_cfg = super::ViewportLayoutConfig {
            spread_mode,
            hide_whitespace: true,
            is_rtl: false,
            forced_columns: None,
        };
        let geom_web_cfg = DocumentViewportGeometry::from_layout_with_config(
            &web_layout,
            800.0,
            1.0,
            1.0,
            hostile_cfg,
        );
        assert!(!geom_web_cfg.is_hide_whitespace_active());
        assert!(!geom_web_cfg.shows_sheet_shadow());
        assert!(!geom_web_cfg.pages[0].is_book_left && !geom_web_cfg.pages[0].is_book_right);
        assert!((geom_web_cfg.pages[0].screen_x_px - 0.0).abs() < 1e-6);
        assert!((geom_web_cfg.pages[0].screen_y_px - 0.0).abs() < 1e-6);
        assert!((geom_web_cfg.pages[0].visible_y_min_pt - 0.0).abs() < 1e-6);
        assert!(
            (geom_web_cfg.pages[0].visible_y_max_pt - web_layout.pages[0].height_pt).abs() < 1e-6
        );

        let geom_draft_cfg = DocumentViewportGeometry::from_layout_with_config(
            &draft_layout,
            1000.0,
            1.0,
            1.0,
            hostile_cfg,
        );
        assert!(!geom_draft_cfg.is_hide_whitespace_active());
        assert!(!geom_draft_cfg.shows_sheet_shadow());
        assert!(!geom_draft_cfg.pages[0].is_book_left && !geom_draft_cfg.pages[0].is_book_right);
        assert!(
            (geom_draft_cfg.pages[0].screen_x_px - geom_draft.pages[0].screen_x_px).abs() < 1e-6
        );
        assert!((geom_draft_cfg.pages[0].visible_y_min_pt - 0.0).abs() < 1e-6);
        assert!(
            (geom_draft_cfg.pages[0].visible_y_max_pt - draft_layout.pages[0].height_pt).abs()
                < 1e-6
        );
    }
}

#[test]
fn right_click_hit_respects_is_canvas_read_only_in_read_mode_and_print_preview() {
    let mut img = image::RgbaImage::new(4, 4);
    for px_mut in img.pixels_mut() {
        *px_mut = image::Rgba([0, 128, 255, 255]);
    }
    let mut png_bytes = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(
            &mut std::io::Cursor::new(&mut png_bytes),
            image::ImageFormat::Png,
        )
        .unwrap();

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let out = session
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytes": png_bytes,
                "contentType": "image/png",
                "widthEmu": 914_400,
                "heightEmu": 914_400,
                "anchor": {
                    "mode": "square",
                    "relativeH": "column",
                    "relativeV": "paragraph",
                    "offsetHEmu": 0,
                    "offsetVEmu": 0
                }
            }),
        ))
        .unwrap();
    let drawing_id = NodeId(out.data["drawingId"].as_u64().unwrap());
    let layout = session.ensure_layout().unwrap().clone();
    let (page_idx, rect, _) = super::selected_drawing_rect(&layout, drawing_id).unwrap();
    let center = ((rect.x0 + rect.x1) * 0.5, (rect.y0 + rect.y1) * 0.5);

    // Clear drawing selection first.
    let mut cleared_sel = session.selection().clone();
    cleared_sel.set_selected_drawing(None);
    session.set_selection(cleared_sel).unwrap();
    assert_eq!(session.selection().selected_drawing(), None);

    // In ReadMode and PrintPreview, right-click on the drawing must NOT select the drawing.
    for ro_mode in [
        rocx_contracts::DocumentViewMode::ReadMode,
        rocx_contracts::DocumentViewMode::PrintPreview,
    ] {
        session.set_view_mode(ro_mode);
        super::apply_right_click_hit(&mut session, page_idx, center);
        assert_eq!(
            session.selection().selected_drawing(),
            None,
            "right-click must not select drawing in {ro_mode:?}"
        );
    }

    // Back in editable PrintLayout, right-click selects the drawing normally.
    session.set_view_mode(rocx_contracts::DocumentViewMode::PrintLayout);
    super::apply_right_click_hit(&mut session, page_idx, center);
    assert_eq!(session.selection().selected_drawing(), Some(drawing_id));

    // Enforced ReadOnly document protection also prevents right-click drawing selection.
    let mut cleared_again = session.selection().clone();
    cleared_again.set_selected_drawing(None);
    session.set_selection(cleared_again).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "readOnly", "enforced": true }),
        ))
        .unwrap();
    super::apply_right_click_hit(&mut session, page_idx, center);
    assert_eq!(session.selection().selected_drawing(), None);
}

#[test]
fn hide_whitespace_visible_y_band_handles_non_positive_nan_and_inverted_margins() {
    let base_layout = build_n_page_letter_layout(1);
    let mut page = (*base_layout.pages[0]).clone();

    for bad_height in [0.0, -10.0, f64::NAN, f64::INFINITY] {
        page.height_pt = bad_height;
        let band_hide = super::compute_visible_y_band(&page, true);
        assert!(band_hide.0.is_finite() && band_hide.1.is_finite());
        assert!(band_hide.1 >= band_hide.0);
        let band_full = super::compute_visible_y_band(&page, false);
        assert!(band_full.0.is_finite() && band_full.1.is_finite());
        assert!(band_full.1 >= band_full.0);
    }

    page.height_pt = 792.0;
    page.content_rect = kurbo::Rect::new(72.0, 600.0, 540.0, 100.0);
    assert_eq!(super::compute_visible_y_band(&page, true), (0.0, 792.0));
}

#[test]
fn hide_whitespace_drawing_overlay_band_mask_clips_to_page_band_seam() {
    let layout = build_n_page_letter_layout(2);
    let normal_geom = DocumentViewportGeometry::from_layout(&layout, 1000.0, 1.0, 1.0);
    let hide_geom = DocumentViewportGeometry::from_layout_with_config(
        &layout,
        1000.0,
        1.0,
        1.0,
        super::ViewportLayoutConfig {
            spread_mode: rocx_contracts::PageSpreadMode::SinglePage,
            hide_whitespace: true,
            is_rtl: false,
            forced_columns: None,
        },
    );
    let canvas_bounds = gpui_kit::Bounds {
        origin: gpui_kit::point(gpui_kit::px(10.0), gpui_kit::px(20.0)),
        size: gpui_kit::size(gpui_kit::px(1000.0), gpui_kit::px(2000.0)),
    };
    let viewport_clip = canvas_bounds;

    assert!(
        super::drawing_overlay_band_mask(&normal_geom, canvas_bounds, viewport_clip, 0).is_none()
    );

    let mask0 = super::drawing_overlay_band_mask(&hide_geom, canvas_bounds, viewport_clip, 0)
        .expect("hide whitespace must produce band mask for page 0");
    let mask1 = super::drawing_overlay_band_mask(&hide_geom, canvas_bounds, viewport_clip, 1)
        .expect("hide whitespace must produce band mask for page 1");
    let p0 = hide_geom.page_screen_rect(0).unwrap();
    let p1 = hide_geom.page_screen_rect(1).unwrap();

    assert!(
        (f32::from(mask0.origin.y) - (20.0 + p0.screen_y_px as f32)).abs() < 1e-3,
        "page 0 clip top"
    );
    assert!(
        (f32::from(mask0.size.height) - p0.screen_height_px as f32).abs() < 1e-3,
        "page 0 clip height"
    );
    assert!(
        (f32::from(mask1.origin.y) - (20.0 + p1.screen_y_px as f32)).abs() < 1e-3,
        "page 1 clip top"
    );
    assert!(
        mask0.intersect(&mask1).is_empty(),
        "adjacent page bands must never overlap at collapsed page seam"
    );

    let page1_only_clip = mask1;
    let offscreen_mask0 =
        super::drawing_overlay_band_mask(&hide_geom, canvas_bounds, page1_only_clip, 0)
            .expect("offscreen page 0 still returns intersected clip");
    assert!(offscreen_mask0.is_empty());

    // A Rotate handle sitting above page 1's collapsed top margin must not intersect page 0's band mask.
    let top_edge_drawing = kurbo::Rect::new(
        100.0,
        p1.visible_y_min_pt,
        220.0,
        p1.visible_y_min_pt + 80.0,
    );
    let handles = super::drawing_handle_positions(top_edge_drawing, true, hide_geom.zoom);
    let rotate_pt = handles
        .iter()
        .find(|(k, _)| matches!(k, super::DrawingHandleKind::Rotate))
        .map(|(_, pt)| *pt)
        .expect("rotate handle");
    let rotate_cy = gpui_kit::px(
        20.0 + (p1.screen_y_px + (rotate_pt.1 - p1.visible_y_min_pt) * hide_geom.zoom) as f32,
    );
    let rotate_bounds = gpui_kit::Bounds {
        origin: gpui_kit::point(gpui_kit::px(150.0), rotate_cy - gpui_kit::px(3.5)),
        size: gpui_kit::size(gpui_kit::px(7.0), gpui_kit::px(7.0)),
    };
    assert!(rotate_bounds.intersect(&mask1).is_empty());
    assert!(
        super::drawing_overlay_band_mask(&hide_geom, canvas_bounds, viewport_clip, 99).is_none()
    );
}

#[test]
fn split_view_document_canvas_element_ids_are_distinct_per_pane() {
    assert_eq!(
        super::document_canvas_element_id(crate::state::SplitPaneFocus::Top),
        "docx-canvas-surface"
    );
    assert_eq!(
        super::document_canvas_element_id(crate::state::SplitPaneFocus::Bottom),
        "docx-canvas-surface-bottom"
    );
}

#[test]
fn crop_mode_overlay_uncropped_frame_and_band_mask_clamp() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session.set_hide_whitespace(true);
    session.ensure_layout().unwrap();
    let layout = session.cached_layout().unwrap();
    let cfg = super::ViewportLayoutConfig {
        hide_whitespace: true,
        ..super::ViewportLayoutConfig::default()
    };
    let geom =
        super::DocumentViewportGeometry::from_layout_with_config(layout, 1000.0, 1.0, 1.0, cfg);
    let p0 = geom.page_screen_rect(0).expect("page 0");
    let canvas_bounds = gpui_kit::Bounds {
        origin: gpui_kit::point(gpui_kit::px(0.0), gpui_kit::px(20.0)),
        size: gpui_kit::size(gpui_kit::px(1000.0), gpui_kit::px(700.0)),
    };
    let band = super::drawing_overlay_band_mask(&geom, canvas_bounds, canvas_bounds, 0)
        .expect("hide whitespace band mask");
    assert!(!band.is_empty());

    let visible_rect = kurbo::Rect::new(
        120.0,
        p0.visible_y_min_pt + 20.0,
        200.0,
        p0.visible_y_min_pt + 80.0,
    );
    let crop = rocx_layout::CropRectFraction {
        left: 0.25,
        top: 0.2,
        right: 0.25,
        bottom: 0.2,
    };
    let uncropped = super::expanded_uncropped_drawing_rect(visible_rect, crop);
    assert!((uncropped.width() - 160.0).abs() < 0.1);
    assert!((uncropped.height() - 100.0).abs() < 0.1);
    assert!((uncropped.x0 - 80.0).abs() < 0.1);

    let handles = super::drawing_handle_positions_for_mode(visible_rect, true, 1.0, true);
    assert_eq!(handles.len(), 8);
    for (kind, (hx, hy)) in handles {
        let bars = super::crop_bracket_bars(kind, hx as f32, hy as f32);
        assert!(bars[0].2 > 0.0 && bars[0].3 > 0.0);
        assert!(bars[1].2 > 0.0 && bars[1].3 > 0.0);
    }
}

#[test]
fn table_canvas_handles_work_across_book_view_and_split_view_and_hover_state() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Page one intro" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertPageBreak").unwrap(),
            json!({}),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("table.insert").unwrap(),
            json!({ "rows": 2, "cols": 2 }),
        ))
        .unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    assert!(layout.pages.len() >= 2);

    let book_cfg = super::ViewportLayoutConfig {
        spread_mode: rocx_contracts::PageSpreadMode::BookView,
        ..super::ViewportLayoutConfig::default()
    };
    let geom = super::DocumentViewportGeometry::from_layout_with_config(
        &layout, 1400.0, 1.0, 1.0, book_cfg,
    );
    let p1_rect = geom.page_screen_rect(1).expect("book view page 1");
    let band_by_page: std::collections::BTreeMap<usize, (f64, f64)> = geom
        .pages
        .iter()
        .map(|p| (p.page_index, (p.visible_y_min_pt, p.visible_y_max_pt)))
        .collect();

    // Split top pane viewing page 0 -> no table on page 0.
    let top_handles = crate::ui::table_handles::extract_visible_table_handles(
        &session,
        &layout,
        &[0],
        &band_by_page,
        geom.zoom,
        None,
    );
    assert!(top_handles.is_empty());

    // Split bottom pane / BookView viewing page 1 -> table handles extracted on page 1.
    let bot_handles = crate::ui::table_handles::extract_visible_table_handles(
        &session,
        &layout,
        &[1],
        &band_by_page,
        geom.zoom,
        None,
    );
    assert_eq!(bot_handles.len(), 1);
    let h = &bot_handles[0];
    let active_id = crate::ui::table_handles::active_table_id_in_layout(
        &layout,
        session.ordered_selection().start.paragraph_id,
    );
    assert_eq!(active_id, Some(h.table_id));

    // Hover near left edge row gap -> reveals InsertRow pill.
    let row1_y = h.row_borders[0].bottom_pt;
    let hovered_row = crate::ui::table_handles::hovered_table_and_inserter(
        &bot_handles,
        1,
        (h.table_rect.x0 - 4.0, row1_y),
        1.0,
    );
    assert_eq!(
        hovered_row,
        Some((
            h.table_id,
            Some(crate::ui::table_handles::TableHandleKind::InsertRow {
                table_id: h.table_id,
                row_index: 1,
            })
        ))
    );

    // Hover near top edge col gap -> reveals InsertColumn pill.
    let col1_x = h.col_borders[0].x_pt;
    let hovered_col = crate::ui::table_handles::hovered_table_and_inserter(
        &bot_handles,
        1,
        (col1_x, h.table_rect.y0 - 4.0),
        1.0,
    );
    assert_eq!(
        hovered_col,
        Some((
            h.table_id,
            Some(crate::ui::table_handles::TableHandleKind::InsertColumn {
                table_id: h.table_id,
                col_index: 1,
            })
        ))
    );

    // Window coordinate round-trip onto BookView page 1 hits the Select-All grip.
    let grip_page_pt = (
        (h.select_all_rect_pt.x0 + h.select_all_rect_pt.x1) * 0.5,
        (h.select_all_rect_pt.y0 + h.select_all_rect_pt.y1) * 0.5,
    );
    let win_pt = (
        p1_rect.screen_x_px + grip_page_pt.0 * geom.zoom,
        p1_rect.screen_y_px + (grip_page_pt.1 - p1_rect.visible_y_min_pt) * geom.zoom,
    );
    let mapped = geom.window_to_page_point((0.0, 0.0), (0.0, 0.0), win_pt);
    assert_eq!(mapped.map(|(idx, _)| idx), Some(1));
    let (_, mapped_pt) = mapped.unwrap();
    assert_eq!(
        crate::ui::table_handles::hit_test_table_handle(
            &bot_handles,
            1,
            mapped_pt,
            geom.zoom,
            false
        ),
        Some(crate::ui::table_handles::TableHandleKind::SelectAll {
            table_id: h.table_id
        })
    );
}

fn select_first_paragraph_span(
    session: &mut EditorSession,
    main_id: &rocx_contracts::PartId,
    pid: NodeId,
    start: u32,
    end: u32,
) {
    let sel = rocx_commands::DocumentSelection::new(
        rocx_store::StoryScope::Body,
        CaretPosition {
            part_id: main_id.clone(),
            paragraph_id: pid,
            utf16_offset: start,
        },
        CaretPosition {
            part_id: main_id.clone(),
            paragraph_id: pid,
            utf16_offset: end,
        },
    )
    .unwrap();
    session.set_selection(sel).unwrap();
}

fn first_paragraph_text(session: &EditorSession, pid: NodeId) -> String {
    let part = session.package().main_part();
    let elem = rocx_store::ops::find_element_in_part(part, pid).unwrap();
    session.project_paragraph_text(elem)
}

fn run_text_move_drag_step(
    session: &mut EditorSession,
    geom: &super::DocumentViewportGeometry,
    start_page_pt: (f64, f64),
    start_win_pt: (f64, f64),
    end_win_pt: (f64, f64),
    copy_mode: bool,
) -> super::TextMoveOutcome {
    let mut drag = super::try_arm_text_move_drag(session, 0, start_page_pt, start_win_pt, false)
        .expect("arm text drag");
    super::update_text_move_drag(&mut drag, session, geom, (0.0, 0.0), end_win_pt, copy_mode);
    assert!(drag.activated);
    assert_eq!(drag.copy_mode, copy_mode);
    super::finish_text_move_drag(drag, session, geom, (0.0, 0.0), Some(end_win_pt), copy_mode)
        .unwrap()
}

fn assert_text_move_blocked_in_read_only(
    session: &mut EditorSession,
    main_id: &rocx_contracts::PartId,
    pid: NodeId,
    inside_pt: (f64, f64),
    inside_win: (f64, f64),
) {
    for mode in [
        rocx_contracts::DocumentViewMode::ReadMode,
        rocx_contracts::DocumentViewMode::PrintPreview,
    ] {
        session.set_view_mode(mode);
        select_first_paragraph_span(session, main_id, pid, 0, 6);
        assert!(super::try_arm_text_move_drag(session, 0, inside_pt, inside_win, false).is_none());
    }
    session.set_view_mode(rocx_contracts::DocumentViewMode::PrintLayout);
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "readOnly", "enforced": true }),
        ))
        .unwrap();
    select_first_paragraph_span(session, main_id, pid, 0, 6);
    assert!(super::try_arm_text_move_drag(session, 0, inside_pt, inside_win, false).is_none());
}

#[test]
fn canvas_text_drag_move_and_copy_commit_atomically_and_reject_self_drop() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Hello brave world" }),
        ))
        .unwrap();
    let pid = session.store().body().index().paragraphs()[0];
    let main_id = session.package().main_part_id().clone();

    select_first_paragraph_span(&mut session, &main_id, pid, 0, 6);
    let layout = session.ensure_layout().unwrap().clone();
    let geom = super::DocumentViewportGeometry::from_layout(&layout, 1000.0, 1.0, 1.0);
    let sel_rect = session.selection().selection_rects(&layout)[0];
    let inside_pt = (
        (sel_rect.rect.x0 + sel_rect.rect.x1) * 0.5,
        (sel_rect.rect.y0 + sel_rect.rect.y1) * 0.5,
    );
    let inside_win = geom
        .page_to_window_point((0.0, 0.0), (0.0, 0.0), sel_rect.page_index, inside_pt)
        .unwrap();
    let end_pos = CaretPosition {
        part_id: main_id.clone(),
        paragraph_id: pid,
        utf16_offset: 17,
    };
    let end_caret = rocx_layout::caret_at(&layout, &end_pos).unwrap();
    let dest_pt = (
        end_caret.x_pt + 2.0,
        end_caret.top_pt + end_caret.height_pt * 0.5,
    );
    let dest_win = geom
        .page_to_window_point((0.0, 0.0), (0.0, 0.0), end_caret.page_index, dest_pt)
        .unwrap();

    assert!(super::try_arm_text_move_drag(&mut session, 0, dest_pt, dest_win, false).is_none());

    let mut click_drag =
        super::try_arm_text_move_drag(&mut session, 0, inside_pt, inside_win, false)
            .expect("arm text move inside selection");
    let jitter_win = (inside_win.0 + 2.5, inside_win.1 + 1.0);
    super::update_text_move_drag(
        &mut click_drag,
        &mut session,
        &geom,
        (0.0, 0.0),
        jitter_win,
        false,
    );
    assert!(!click_drag.activated);
    let click_outcome = super::finish_text_move_drag(
        click_drag,
        &mut session,
        &geom,
        (0.0, 0.0),
        Some(jitter_win),
        false,
    )
    .unwrap();
    assert_eq!(click_outcome, super::TextMoveOutcome::CollapsedClick);
    assert!(session.selection().is_collapsed());
    assert_eq!(first_paragraph_text(&session, pid), "Hello brave world");

    select_first_paragraph_span(&mut session, &main_id, pid, 0, 6);
    let rev_before_self = session.snapshot().revision;
    let self_win = (inside_win.0 + 6.0, inside_win.1);
    let self_outcome =
        run_text_move_drag_step(&mut session, &geom, inside_pt, inside_win, self_win, false);
    assert_eq!(self_outcome, super::TextMoveOutcome::NoOp);
    assert_eq!(session.snapshot().revision, rev_before_self);
    assert_eq!(first_paragraph_text(&session, pid), "Hello brave world");

    select_first_paragraph_span(&mut session, &main_id, pid, 0, 6);
    assert_eq!(
        run_text_move_drag_step(&mut session, &geom, inside_pt, inside_win, dest_win, false),
        super::TextMoveOutcome::Moved
    );
    assert_eq!(first_paragraph_text(&session, pid), "brave worldHello ");

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert_eq!(first_paragraph_text(&session, pid), "Hello brave world");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.redo").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert_eq!(first_paragraph_text(&session, pid), "brave worldHello ");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();

    select_first_paragraph_span(&mut session, &main_id, pid, 0, 6);
    assert_eq!(
        run_text_move_drag_step(&mut session, &geom, inside_pt, inside_win, dest_win, true),
        super::TextMoveOutcome::Copied
    );
    assert_eq!(
        first_paragraph_text(&session, pid),
        "Hello brave worldHello "
    );
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert_eq!(first_paragraph_text(&session, pid), "Hello brave world");

    assert_text_move_blocked_in_read_only(&mut session, &main_id, pid, inside_pt, inside_win);
}

fn create_drop_test_fixtures(
    read_dir: &std::path::Path,
    outside_dir: &std::path::Path,
) -> (Vec<std::path::PathBuf>, bool) {
    let png_bytes: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x04, 0x00, 0x00, 0x00, 0xB5,
        0x1C, 0x0C, 0x02, 0x00, 0x00, 0x00, 0x0B, 0x49, 0x44, 0x41, 0x54, 0x78, 0xDA, 0x63, 0x64,
        0x60, 0x00, 0x00, 0x00, 0x06, 0x00, 0x02, 0x30, 0x81, 0xD0, 0x2F, 0x00, 0x00, 0x00, 0x00,
        0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let sub_dir = read_dir.join("folder");
    std::fs::create_dir_all(&sub_dir).unwrap();
    let png_path = read_dir.join("pic.png");
    let svg_path = read_dir.join("icon.svg");
    let tiff_path = read_dir.join("scan.TIFF");
    let docx_path = read_dir.join("doc.docx");
    let md_path = read_dir.join("notes.md");
    let odt_path = read_dir.join("report.odt");
    let pdf_path = read_dir.join("paper.pdf");
    let bad_ext_path = read_dir.join("unknown.xyz");
    let huge_path = read_dir.join("huge.png");
    let outside_doc = outside_dir.join("secret.docx");

    std::fs::write(&png_path, png_bytes).unwrap();
    std::fs::write(
        &svg_path,
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"/>"#,
    )
    .unwrap();
    std::fs::write(&tiff_path, b"II*\x00").unwrap();
    std::fs::write(
        &docx_path,
        rocx_store::OoxmlPackage::new_blank().to_bytes().unwrap(),
    )
    .unwrap();
    std::fs::write(&md_path, b"# Title\n").unwrap();
    std::fs::write(&odt_path, b"odt-stub").unwrap();
    std::fs::write(&pdf_path, b"%PDF-1.4\n").unwrap();
    std::fs::write(&bad_ext_path, b"not-supported").unwrap();
    let huge_file = std::fs::File::create(&huge_path).unwrap();
    huge_file
        .set_len(super::MAX_EXTERNAL_DROP_FILE_BYTES + 1)
        .unwrap();
    drop(huge_file);
    std::fs::write(&outside_doc, b"outside").unwrap();

    let mut inputs = vec![
        png_path.clone(),
        svg_path,
        tiff_path,
        docx_path,
        md_path,
        odt_path,
        pdf_path,
        bad_ext_path,
        sub_dir,
        huge_path,
        outside_doc,
    ];
    let symlink_path = read_dir.join("link.png");
    #[cfg(unix)]
    let symlink_created = std::os::unix::fs::symlink(&png_path, &symlink_path).is_ok();
    #[cfg(windows)]
    let symlink_created = std::os::windows::fs::symlink_file(&png_path, &symlink_path).is_ok();
    if symlink_created {
        inputs.push(symlink_path);
    }
    (inputs, symlink_created)
}

fn assert_drop_execution_paths(
    root: &std::path::Path,
    read_dir: &std::path::Path,
    outside_dir: &std::path::Path,
    sandbox: rocx_commands::PathSandbox,
) {
    let profile = ProfilePaths::from_root(root.join("profile"));
    let settings = profile.ensure_initialized().unwrap();
    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox,
        ..SessionConfig::default()
    })
    .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Keep me intact" }),
        ))
        .unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let rev_before = state.session.snapshot().revision;
    let rej_outcome = crate::ui::execute_dropped_paths_on_state(
        &mut state,
        &[
            read_dir.join("unknown.xyz"),
            outside_dir.join("secret.docx"),
        ],
        None,
    );
    assert_eq!(rej_outcome, crate::ui::DroppedPathsExecOutcome::NoOp);
    assert_eq!(state.session.snapshot().revision, rev_before);
    assert!(state.chrome.last_status_banner.is_some());

    let png_path = read_dir.join("pic.png");
    for blocked_mode in [
        rocx_contracts::DocumentViewMode::ReadMode,
        rocx_contracts::DocumentViewMode::PrintPreview,
        rocx_contracts::DocumentViewMode::Outline,
    ] {
        state.session.set_view_mode(blocked_mode);
        let ro_outcome = crate::ui::execute_dropped_paths_on_state(
            &mut state,
            std::slice::from_ref(&png_path),
            None,
        );
        assert_eq!(ro_outcome, crate::ui::DroppedPathsExecOutcome::NoOp);
        assert_eq!(state.session.snapshot().revision, rev_before);
        assert!(state.chrome.last_status_banner.is_some());
    }

    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::PrintLayout);
    let lay_drop = state.session.ensure_layout().unwrap().clone();
    let drop_caret = state.session.selection().caret_rect(&lay_drop).unwrap();
    let drop_hit = Some((
        drop_caret.page_index,
        (
            drop_caret.x_pt,
            drop_caret.top_pt + drop_caret.height_pt * 0.5,
        ),
    ));
    let img_outcome = crate::ui::execute_dropped_paths_on_state(
        &mut state,
        &[png_path, read_dir.join("icon.svg")],
        drop_hit,
    );
    assert_eq!(
        img_outcome,
        crate::ui::DroppedPathsExecOutcome::InsertedImages
    );
    assert!(state.session.snapshot().revision > rev_before);
    assert!(state.chrome.last_status_banner.is_none());

    state.chrome.last_status_banner = Some("stale pre-drop notice".to_owned());
    let doc_only = crate::ui::execute_dropped_paths_on_state(
        &mut state,
        std::slice::from_ref(&read_dir.join("doc.docx")),
        None,
    );
    assert!(matches!(
        doc_only,
        crate::ui::DroppedPathsExecOutcome::OpenDocument {
            rejected_banner: None,
            ..
        }
    ));
    assert!(state.chrome.last_status_banner.is_none());

    let doc_mixed = crate::ui::execute_dropped_paths_on_state(
        &mut state,
        &[read_dir.join("doc.docx"), read_dir.join("unknown.xyz")],
        None,
    );
    assert!(matches!(
        doc_mixed,
        crate::ui::DroppedPathsExecOutcome::OpenDocument {
            rejected_banner: Some(_),
            ..
        }
    ));
    assert!(state.is_dirty());

    // Blocked / failed image drop preserves existing non-collapsed selection rather than moving caret.
    let pid = state.session.store().body().index().paragraphs()[0];
    let main_id = state.session.package().main_part_id().clone();
    select_first_paragraph_span(&mut state.session, &main_id, pid, 0, 4);
    let before_sel = state.session.selection().clone();
    let limited_sandbox = state.session.sandbox().clone();
    let mut tc_state = state;
    tc_state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("review.toggleTrackChanges").unwrap(),
            json!({ "enabled": true }),
        ))
        .unwrap();
    let tc_outcome = crate::ui::execute_dropped_paths_on_state(
        &mut tc_state,
        std::slice::from_ref(&read_dir.join("pic.png")),
        drop_hit,
    );
    assert_eq!(tc_outcome, crate::ui::DroppedPathsExecOutcome::NoOp);
    assert_eq!(tc_state.session.selection(), &before_sel);
    assert!(tc_state.chrome.last_status_banner.is_some());

    let limited_profile = ProfilePaths::from_root(root.join("limited-profile"));
    let limited_settings = limited_profile.ensure_initialized().unwrap();
    let mut limited_session = EditorSession::new_blank(SessionConfig {
        sandbox: limited_sandbox,
        resource_limits: rocx_contracts::ResourceLimits {
            max_part_bytes: 4096,
            ..rocx_contracts::ResourceLimits::DEFAULT
        },
        ..SessionConfig::default()
    })
    .unwrap();
    limited_session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Keep selection intact" }),
        ))
        .unwrap();
    let lim_pid = limited_session.store().body().index().paragraphs()[0];
    let lim_main = limited_session.package().main_part_id().clone();
    select_first_paragraph_span(&mut limited_session, &lim_main, lim_pid, 0, 4);
    let lim_before_sel = limited_session.selection().clone();
    let mut limited_state = DocumentWindowState::from_startup(
        limited_session,
        limited_profile,
        limited_settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let oversized_png = read_dir.join("oversized.png");
    std::fs::write(&oversized_png, vec![0u8; 5000]).unwrap();
    let oversized_outcome = crate::ui::execute_dropped_paths_on_state(
        &mut limited_state,
        std::slice::from_ref(&oversized_png),
        drop_hit,
    );
    assert_eq!(oversized_outcome, crate::ui::DroppedPathsExecOutcome::NoOp);
    assert_eq!(limited_state.session.selection(), &lim_before_sel);
    assert!(limited_state.chrome.last_status_banner.is_some());
}

#[test]
fn external_file_drop_classifier_enforces_sandbox_symlinks_and_routes_images_vs_docs() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-drop-test-{nanos}"));
    let read_dir = root.join("read");
    let outside_dir = root.join("outside");
    std::fs::create_dir_all(&read_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let (inputs, symlink_created) = create_drop_test_fixtures(&read_dir, &outside_dir);
    let sandbox =
        rocx_commands::PathSandbox::confined(vec![read_dir.clone()], vec![read_dir.clone()]);
    let plan = super::classify_dropped_paths(&inputs, &sandbox);

    assert_eq!(plan.images.len(), 3);
    assert_eq!(plan.documents.len(), 4);
    for name in ["pic.png", "icon.svg", "scan.TIFF"] {
        assert!(
            plan.images
                .contains(&std::fs::canonicalize(read_dir.join(name)).unwrap())
        );
    }
    for name in ["doc.docx", "notes.md", "report.odt", "paper.pdf"] {
        assert!(
            plan.documents
                .contains(&std::fs::canonicalize(read_dir.join(name)).unwrap())
        );
    }
    let expected_reasons = [
        (
            read_dir.join("unknown.xyz"),
            super::DroppedPathRejectionReason::UnsupportedExtension,
        ),
        (
            read_dir.join("folder"),
            super::DroppedPathRejectionReason::NotRegularFile,
        ),
        (
            outside_dir.join("secret.docx"),
            super::DroppedPathRejectionReason::SandboxBlocked,
        ),
    ];
    for (path, reason) in expected_reasons {
        assert!(
            plan.rejected
                .iter()
                .any(|r| r.path == path && r.reason == reason)
        );
    }
    assert!(plan.rejected.iter().any(|r| {
        r.path == read_dir.join("huge.png")
            && matches!(
                r.reason,
                super::DroppedPathRejectionReason::FileTooLarge { .. }
            )
    }));
    if symlink_created {
        assert!(plan.rejected.iter().any(|r| {
            r.path == read_dir.join("link.png")
                && r.reason == super::DroppedPathRejectionReason::SymlinkRejected
        }));
    }

    assert!(!super::format_rejected_drops_banner(&plan.rejected[..1], Locale::De).is_empty());
    assert!(!super::format_rejected_drops_banner(&plan.rejected, Locale::Ar).is_empty());

    assert_drop_execution_paths(&root, &read_dir, &outside_dir, sandbox);
    let _ = std::fs::remove_dir_all(&root);
}

fn build_forms_protected_test_session() -> EditorSession {
    let wml_ns = rocx_store::WML_NS;
    let opc_ns = rocx_store::OPC_RELS_NS;
    let doc_rel = rocx_store::REL_TYPE_OFFICE_DOCUMENT;
    let set_rel = rocx_store::REL_TYPE_SETTINGS;
    let sty_rel = rocx_store::REL_TYPE_STYLES;
    let doc_xml = format!(
        r#"<w:document xmlns:w="{wml_ns}"><w:body>
                <w:p><w:pPr><w:sectPr><w:formProt w:val="0"/></w:sectPr></w:pPr><w:r><w:t>Open</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>LockedForm</w:t></w:r></w:p>
                <w:p><w:r><w:t>TailOpen</w:t></w:r></w:p>
                <w:sectPr><w:formProt w:val="0"/></w:sectPr>
            </w:body></w:document>"#
    );
    let settings_xml = format!(
        r#"<w:settings xmlns:w="{wml_ns}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    let ct_xml = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/></Types>"#;
    let root_rels = format!(
        r#"<Relationships xmlns="{opc_ns}"><Relationship Id="rId1" Type="{doc_rel}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{opc_ns}"><Relationship Id="r1" Type="{sty_rel}" Target="styles.xml"/><Relationship Id="r2" Type="{set_rel}" Target="settings.xml"/></Relationships>"#
    );
    let forms_zip = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct_xml.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        (
            "word/styles.xml".to_owned(),
            format!(r#"<w:styles xmlns:w="{wml_ns}"/>"#).as_bytes(),
        ),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ])
    .unwrap();
    let pkg =
        rocx_store::OoxmlPackage::from_bytes(&forms_zip, &rocx_contracts::ResourceLimits::DEFAULT)
            .unwrap()
            .0;
    EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap()
}

#[test]
fn text_move_does_not_arm_on_protected_tracked_or_cross_cell_selections() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Protected drag test" }),
        ))
        .unwrap();
    let pid = session.store().body().index().paragraphs()[0];
    let main_id = session.package().main_part_id().clone();
    select_first_paragraph_span(&mut session, &main_id, pid, 0, 9);
    let layout = session.ensure_layout().unwrap().clone();
    let geom = super::DocumentViewportGeometry::from_layout(&layout, 1000.0, 1.0, 1.0);
    let sel_rect = session.selection().selection_rects(&layout)[0];
    let inside_pt = (
        (sel_rect.rect.x0 + sel_rect.rect.x1) * 0.5,
        (sel_rect.rect.y0 + sel_rect.rect.y1) * 0.5,
    );
    let inside_win = geom
        .page_to_window_point((0.0, 0.0), (0.0, 0.0), sel_rect.page_index, inside_pt)
        .unwrap();

    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.toggleTrackChanges").unwrap(),
            json!({ "enabled": true }),
        ))
        .unwrap();
    assert!(!super::selection_supports_text_move(&session));
    assert!(super::try_arm_text_move_drag(&mut session, 0, inside_pt, inside_win, false).is_none());
    assert!(super::hit_test_and_select_at_page_point(
        &mut session,
        0,
        inside_pt,
        false
    ));
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.toggleTrackChanges").unwrap(),
            json!({ "enabled": false }),
        ))
        .unwrap();

    select_first_paragraph_span(&mut session, &main_id, pid, 0, 9);
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "comments", "enforced": true }),
        ))
        .unwrap();
    assert!(!super::selection_supports_text_move(&session));
    assert!(super::try_arm_text_move_drag(&mut session, 0, inside_pt, inside_win, false).is_none());
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "none", "enforced": false }),
        ))
        .unwrap();

    session
        .execute_command(CommandRequest::new(
            CommandId::new("table.insert").unwrap(),
            json!({ "rows": 1, "cols": 2 }),
        ))
        .unwrap();
    let tbl_paras = session.store().body().index().paragraphs().to_vec();
    let cell0_p = tbl_paras[tbl_paras.len() - 2];
    let cell1_p = tbl_paras[tbl_paras.len() - 1];
    let mut cross_sel = rocx_commands::DocumentSelection::new(
        rocx_store::StoryScope::Body,
        CaretPosition {
            part_id: main_id.clone(),
            paragraph_id: cell0_p,
            utf16_offset: 0,
        },
        CaretPosition {
            part_id: main_id.clone(),
            paragraph_id: cell1_p,
            utf16_offset: 0,
        },
    )
    .unwrap();
    session.set_selection(cross_sel.clone()).unwrap();
    assert!(!super::selection_supports_text_move(&session));
    cross_sel.set_table_cells(vec![cell0_p, cell1_p]);
    session.set_selection(cross_sel).unwrap();
    assert!(!super::selection_supports_text_move(&session));

    let mut sdt_s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    sdt_s
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({ "title": "Locked", "text": "Locked text", "lock": "sdtContentLocked" }),
        ))
        .unwrap();
    let sdt_pid = sdt_s.store().body().index().paragraphs()[0];
    let sdt_part = sdt_s.package().main_part_id().clone();
    select_first_paragraph_span(&mut sdt_s, &sdt_part, sdt_pid, 0, 6);
    assert!(!super::selection_supports_text_move(&sdt_s));

    let mut forms_s = build_forms_protected_test_session();
    let f_paras = forms_s.store().body().index().paragraphs().to_vec();
    let f_part = forms_s.package().main_part_id().clone();
    let span_sel = rocx_commands::DocumentSelection::new(
        rocx_store::StoryScope::Body,
        CaretPosition {
            part_id: f_part.clone(),
            paragraph_id: f_paras[0],
            utf16_offset: 0,
        },
        CaretPosition {
            part_id: f_part,
            paragraph_id: f_paras[2],
            utf16_offset: 4,
        },
    )
    .unwrap();
    forms_s.set_selection(span_sel).unwrap();
    assert!(!super::selection_supports_text_move(&forms_s));
}

#[test]
fn drop_caret_overlay_bounds_rejects_non_finite_and_non_positive_heights() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let layout = session.ensure_layout().unwrap();
    let geom = super::DocumentViewportGeometry::from_layout(layout, 1000.0, 1.0, 1.0);
    let frame = super::CanvasRenderFrame {
        geometry: geom,
        tiles: Vec::new(),
        active_page_index: 0,
        visible_pages: vec![0],
        selection_rects: Vec::new(),
        caret_rect: None,
        ime_rects: Vec::new(),
        selected_drawing: None,
        selected_drawing_is_shape: false,
        selected_drawing_is_embedded_object: false,
        selected_drawing_crop: rocx_layout::CropRectFraction::default(),
        image_crop_mode: false,
        table_handles: Vec::new(),
        active_table_id: None,
        ruler_unit: super::RulerUnit::Inches,
        ruler_drag_guide: None,
        comment_icons: Vec::new(),
        header_footer_overlays: Vec::new(),
        textbox_badges: Vec::new(),
        tokens: crate::ui::theme::DocumentSurfaceTokens::for_surface(false, false),
        os_scale: 1.0,
    };
    let bounds = gpui_kit::Bounds {
        origin: gpui_kit::point(gpui_kit::px(0.0), gpui_kit::px(0.0)),
        size: gpui_kit::size(gpui_kit::px(1000.0), gpui_kit::px(800.0)),
    };
    let make_caret = |x_pt: f64, top_pt: f64, height_pt: f64| rocx_layout::CaretRect {
        page_index: 0,
        x_pt,
        top_pt,
        y_pt: top_pt,
        height_pt,
        width_pt: 1.0,
        is_rtl: false,
        is_vertical: false,
    };

    for bad in [
        make_caret(f64::NAN, 72.0, 14.0),
        make_caret(72.0, f64::INFINITY, 14.0),
        make_caret(72.0, 72.0, f64::NAN),
        make_caret(72.0, 72.0, 0.0),
        make_caret(72.0, 72.0, -3.0),
    ] {
        assert!(super::drop_caret_window_bounds_px(&frame, bad, bounds).is_none());
    }

    let valid = make_caret(72.0, 72.0, 14.0);
    assert!(super::drop_caret_window_bounds_px(&frame, valid, bounds).is_some());
}

#[test]
fn header_footer_pill_overlays_suppress_off_band_scrolled_pills() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    let page = &layout.pages[0];
    let summary = rocx_store::read_section_hf_state(session.package(), 0);
    let overlay =
        super::compute_header_footer_pill_rects(page, session.selection().story(), &summary);
    let mut geom = super::DocumentViewportGeometry::from_layout(&layout, 1000.0, 1.0, 1.0);
    // Simulate partial scroll / hide-whitespace clipping top header band out of visible_y_min_pt.
    let hdr_y1 = overlay.header_pill.as_ref().unwrap().pill_rect_pt.y1;
    geom.pages[0].visible_y_min_pt = hdr_y1 + 8.0;
    let frame = super::CanvasRenderFrame {
        geometry: geom.clone(),
        tiles: Vec::new(),
        active_page_index: 0,
        visible_pages: vec![0],
        selection_rects: Vec::new(),
        caret_rect: None,
        ime_rects: Vec::new(),
        selected_drawing: None,
        selected_drawing_is_shape: false,
        selected_drawing_is_embedded_object: false,
        selected_drawing_crop: rocx_layout::CropRectFraction::default(),
        image_crop_mode: false,
        table_handles: Vec::new(),
        active_table_id: None,
        ruler_unit: super::RulerUnit::Inches,
        ruler_drag_guide: None,
        comment_icons: Vec::new(),
        header_footer_overlays: vec![overlay.clone()],
        textbox_badges: Vec::new(),
        tokens: crate::ui::theme::DocumentSurfaceTokens::for_surface(false, false),
        os_scale: 1.0,
    };
    let pills_hdr_clipped = super::visible_header_footer_pills_for_page(
        &frame,
        &frame.geometry.pages[0],
        &overlay,
        Some((0, rocx_store::HeaderFooterKind::Header)),
    );
    assert!(
        pills_hdr_clipped.is_empty(),
        "off-band header pill must be suppressed"
    );

    let pills_ftr_visible = super::visible_header_footer_pills_for_page(
        &frame,
        &frame.geometry.pages[0],
        &overlay,
        Some((0, rocx_store::HeaderFooterKind::Footer)),
    );
    assert_eq!(pills_ftr_visible.len(), 1);
}

#[test]
fn textbox_badge_overlays_suppress_off_band_and_split_pane_clipped_badges() {
    use std::collections::BTreeMap;

    use rocx_contracts::{ShapePresetKind, ShapeStrokeDash};
    use rocx_layout::{CropRectFraction, DrawingBox};

    use crate::ui::canvas_interaction::{
        TextBoxCanvasBadge, compute_textbox_badge_geometry, extract_visible_textbox_badges,
    };

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    let mut geom = super::DocumentViewportGeometry::from_layout(&layout, 1000.0, 1.0, 1.0);
    geom.pages[0].visible_y_min_pt = 72.0;
    geom.pages[0].visible_y_max_pt = 720.0;

    let hdr_badge = TextBoxCanvasBadge {
        drawing_id: NodeId(100),
        page_index: 0,
        linked_txbx_id: Some(1),
        linked_txbx_seq: Some(0),
        has_overflow: true,
        chain_badge_rect_pt: Some(kurbo::Rect::new(80.0, 10.0, 130.0, 25.0)),
        overflow_badge_rect_pt: Some(kurbo::Rect::new(160.0, 48.0, 174.0, 62.0)),
    };
    let straddling_top_badge = TextBoxCanvasBadge {
        drawing_id: NodeId(101),
        page_index: 0,
        linked_txbx_id: Some(2),
        linked_txbx_seq: Some(0),
        has_overflow: true,
        chain_badge_rect_pt: Some(kurbo::Rect::new(80.0, 62.0, 130.0, 77.0)),
        overflow_badge_rect_pt: Some(kurbo::Rect::new(160.0, 110.0, 174.0, 124.0)),
    };
    let body_badge = TextBoxCanvasBadge {
        drawing_id: NodeId(102),
        page_index: 0,
        linked_txbx_id: Some(3),
        linked_txbx_seq: Some(1),
        has_overflow: false,
        chain_badge_rect_pt: Some(kurbo::Rect::new(80.0, 140.0, 130.0, 155.0)),
        overflow_badge_rect_pt: None,
    };
    let footer_badge = TextBoxCanvasBadge {
        drawing_id: NodeId(103),
        page_index: 0,
        linked_txbx_id: Some(4),
        linked_txbx_seq: Some(2),
        has_overflow: true,
        chain_badge_rect_pt: Some(kurbo::Rect::new(80.0, 710.0, 130.0, 725.0)),
        overflow_badge_rect_pt: Some(kurbo::Rect::new(160.0, 740.0, 174.0, 754.0)),
    };

    let frame = super::CanvasRenderFrame {
        geometry: geom.clone(),
        tiles: Vec::new(),
        active_page_index: 0,
        visible_pages: vec![0],
        selection_rects: Vec::new(),
        caret_rect: None,
        ime_rects: Vec::new(),
        selected_drawing: None,
        selected_drawing_is_shape: false,
        selected_drawing_is_embedded_object: false,
        selected_drawing_crop: rocx_layout::CropRectFraction::default(),
        image_crop_mode: false,
        table_handles: Vec::new(),
        active_table_id: None,
        ruler_unit: super::RulerUnit::Inches,
        ruler_drag_guide: None,
        comment_icons: Vec::new(),
        header_footer_overlays: Vec::new(),
        textbox_badges: vec![hdr_badge, straddling_top_badge, body_badge, footer_badge],
        tokens: crate::ui::theme::DocumentSurfaceTokens::for_surface(false, false),
        os_scale: 1.0,
    };

    let visible = super::visible_textbox_badges_for_page(&frame, &frame.geometry.pages[0]);
    assert!(
        !visible.iter().any(|b| b.drawing_id == NodeId(100)),
        "off-band header badges must be suppressed"
    );
    let straddling = visible
        .iter()
        .find(|b| b.drawing_id == NodeId(101))
        .expect("in-band overflow rect retained");
    assert!(straddling.chain_badge_rect_pt.is_none());
    assert!(straddling.overflow_badge_rect_pt.is_some());
    assert!(visible.iter().any(|b| b.drawing_id == NodeId(102)));
    assert!(
        !visible.iter().any(|b| b.drawing_id == NodeId(103)),
        "off-band footer/straddling badges must be suppressed"
    );

    let band = BTreeMap::from([(0usize, (72.0_f64, 720.0_f64))]);
    let extracted = extract_visible_textbox_badges(&layout, &[0], &band, 1.0);
    assert!(extracted.is_empty());

    let part_id = session.package().main_part_id().clone();
    let rect = kurbo::Rect::new(72.0, 120.0, 200.0, 180.0);
    let box_sample = DrawingBox {
        node_id: NodeId(104),
        part_id,
        embed_rel_id: None,
        rect,
        rotation_deg: 0.0,
        flip_h: false,
        flip_v: false,
        opacity: 1.0,
        crop: CropRectFraction::default(),
        vector_path: None,
        fill_color: None,
        stroke_color: None,
        stroke_width_pt: 1.0,
        textbox_blocks: std::sync::Arc::from([]),
        image_effects: None,
        stroke_dash: ShapeStrokeDash::Solid,
        linked_txbx_id: Some(9),
        linked_txbx_seq: Some(0),
        has_overflow: true,
        diagram_shapes: std::sync::Arc::from([]),
        attachment_card: None,
        shape_fill: None,
        text_warp: None,
        style_extras: None,
    };
    let _ = ShapePresetKind::Rect;
    let _ = compute_textbox_badge_geometry(0, &box_sample, rect, 1.0);
}

#[test]
fn drawing_context_menu_slots_branch_and_enable_correctly_for_shape_and_picture() {
    use crate::chrome_router::HostChromeRouter;
    use crate::state::DesktopChromeState;

    assert_eq!(
        super::drawing_context_menu_slots(true),
        &["shape.properties", "shape.resize", "shape.delete"]
    );
    assert_eq!(
        super::drawing_context_menu_slots(false),
        &["image.resize", "image.crop", "image.delete"]
    );

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let res = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.shape").unwrap(),
            json!({ "preset": "rect" }),
        ))
        .unwrap();
    let shape_id = NodeId(res.data["drawingId"].as_u64().unwrap());
    let mut sel = session.selection().clone();
    sel.set_selected_drawing(Some(shape_id));
    session.set_selection(sel).unwrap();

    let chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    for slot_id in super::drawing_context_menu_slots(true) {
        assert!(
            HostChromeRouter::slot_state(&session, &chrome, slot_id).enabled,
            "shape context menu slot `{slot_id}` must be enabled"
        );
    }
    for slot_id in super::drawing_context_menu_slots(false) {
        assert!(
            !HostChromeRouter::slot_state(&session, &chrome, slot_id).enabled,
            "picture context menu slot `{slot_id}` must be disabled for shape"
        );
    }
}

#[test]
fn embedded_object_suppresses_transform_handles_on_frame() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    let geom = super::DocumentViewportGeometry::from_layout(&layout, 1000.0, 1.0, 1.0);
    let rect = kurbo::Rect::new(100.0, 120.0, 260.0, 180.0);
    let mut frame = super::CanvasRenderFrame {
        geometry: geom,
        tiles: Vec::new(),
        active_page_index: 0,
        visible_pages: vec![0],
        selection_rects: Vec::new(),
        caret_rect: None,
        ime_rects: Vec::new(),
        selected_drawing: Some((NodeId(99), 0, rect, false)),
        selected_drawing_is_shape: false,
        selected_drawing_is_embedded_object: false,
        selected_drawing_crop: rocx_layout::CropRectFraction::default(),
        image_crop_mode: false,
        table_handles: Vec::new(),
        active_table_id: None,
        ruler_unit: super::RulerUnit::Inches,
        ruler_drag_guide: None,
        comment_icons: Vec::new(),
        header_footer_overlays: Vec::new(),
        textbox_badges: Vec::new(),
        tokens: crate::ui::theme::DocumentSurfaceTokens::for_surface(false, false),
        os_scale: 1.0,
    };
    assert!(frame.drawing_handles_enabled());
    assert!(!frame.visible_drawing_handles(rect, false).is_empty());
    assert!(
        frame
            .hit_test_selected_drawing_handle(0, (rect.x1, rect.y1))
            .is_some(),
        "regular drawing should hit SE corner handle"
    );

    frame.selected_drawing_is_embedded_object = true;
    assert!(!frame.drawing_handles_enabled());
    assert!(frame.visible_drawing_handles(rect, false).is_empty());
    assert!(
        frame
            .hit_test_selected_drawing_handle(0, (rect.x1, rect.y1))
            .is_none(),
        "<w:object> must suppress transform handles and handle hit-testing"
    );
}

#[test]
fn resolve_redaction_preview_rects_covers_text_and_page_rect_marks() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "Sensitive secret token" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("redact.findAndMark").unwrap(),
            serde_json::json!({ "query": "secret", "style": "black" }),
        ))
        .unwrap();
    session
            .execute_command(CommandRequest::new(
                CommandId::new("redact.addRect").unwrap(),
                serde_json::json!({ "pageIndex": 0, "xPt": 72.0, "yPt": 200.0, "widthPt": 100.0, "heightPt": 20.0, "style": "white" }),
            ))
            .unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    let rects = super::resolve_redaction_preview_rects(
        &layout,
        session.package(),
        session.redaction_marks(),
    );
    assert_eq!(rects.len(), 2);
    assert_eq!(rects[0].0, 0);
    assert_eq!(rects[0].2, rocx_contracts::RedactionStyle::Black);
    assert_eq!(rects[1].2, rocx_contracts::RedactionStyle::White);
}

#[test]
fn resolve_redaction_preview_rects_covers_inline_block_node_spacers() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.barcode").unwrap(),
            serde_json::json!({
                "symbology": "qrCode",
                "payload": "SECRET-QR",
                "ecLevel": "M",
                "fgHex": "112233",
                "bgHex": "FFFFFF",
                "showHumanText": false,
                "widthEmu": 1_828_800,
                "heightEmu": 1_828_800,
            }),
        ))
        .unwrap();
    assert!(session.selection().selected_drawing().is_some());
    session
        .execute_command(CommandRequest::new(
            CommandId::new("redact.addSelection").unwrap(),
            serde_json::json!({ "style": "black" }),
        ))
        .unwrap();
    assert_eq!(session.redaction_marks().len(), 1);
    assert!(matches!(
        session.redaction_marks()[0].target,
        rocx_contracts::RedactionTarget::BlockNode { .. }
    ));

    let layout = session.ensure_layout().unwrap().clone();
    let rects = super::resolve_redaction_preview_rects(
        &layout,
        session.package(),
        session.redaction_marks(),
    );
    assert_eq!(
        rects.len(),
        1,
        "inline drawing BlockNode mark must resolve its spacer rect for live preview"
    );
    assert!(rects[0].1.width() > 50.0 && rects[0].1.height() > 50.0);
}

#[test]
fn patch_tile_image_in_slices_updates_matching_key_only() {
    use crate::tile_cache::{ScheduledTile, TileKey, rgba_tile_into_render_image};
    use rocx_render::{RgbaTile, TileRequest};

    let key_a = TileKey {
        page_index: 0,
        content_hash: 11,
        scale_key_milli: 1000,
        col: 0,
        row: 0,
        clip_y_band_px: (0, 0),
    };
    let key_b = TileKey { col: 1, ..key_a };
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 8,
        height_px: 8,
    };
    let mut slices = vec![super::PaintTileSlice {
        scheduled: ScheduledTile {
            key: key_a,
            request: req,
            screen_x_px: 0.0,
            screen_y_px: 0.0,
            screen_width_px: 8.0,
            screen_height_px: 8.0,
        },
        image: None,
    }];
    let img = rgba_tile_into_render_image(RgbaTile {
        width_px: 8,
        height_px: 8,
        pixels: vec![255; 8 * 8 * 4],
    })
    .expect("render image");

    assert!(!super::patch_tile_image_in_slices(&mut slices, key_b, &img));
    assert!(slices[0].image.is_none());
    assert!(super::patch_tile_image_in_slices(&mut slices, key_a, &img));
    assert!(slices[0].image.is_some());
}

#[test]
fn issue4_hf_dim_rect_covers_full_body_width_and_leaves_header_footer_normal() {
    let content = kurbo::Rect::new(72.0, 72.0, 540.0, 720.0);
    assert!(super::compute_hf_dim_body_rect_pt(612.0, content, false).is_none());
    let dim = super::compute_hf_dim_body_rect_pt(612.0, content, true).expect("dim rect");
    assert_eq!(dim, kurbo::Rect::new(0.0, 72.0, 612.0, 720.0));
    // Header [0..72) and Footer [720..792) remain completely outside the dimmed band.
    assert!(dim.y0 >= 72.0);
    assert!(dim.y1 <= 720.0);
}

#[test]
fn issue13_default_paste_shortcut_uses_setting_and_keeps_paste_plain_invariant() {
    let mut paste_req = CommandRequest::new(
        CommandId::new("edit.paste").unwrap(),
        json!({ "mode": "keepSourceFormatting" }),
    );
    super::resolve_default_paste_shortcut_request(
        &mut paste_req,
        crate::profile::DefaultPasteMode::MergeFormatting,
    );
    assert_eq!(paste_req.params["mode"], "mergeFormatting");

    let mut plain_req = CommandRequest::new(
        CommandId::new("edit.paste").unwrap(),
        json!({ "mode": "keepTextOnly" }),
    );
    super::resolve_default_paste_shortcut_request(
        &mut plain_req,
        crate::profile::DefaultPasteMode::MergeFormatting,
    );
    assert_eq!(
        plain_req.params["mode"], "keepTextOnly",
        "Ctrl+Shift+V (keepTextOnly) must stay keepTextOnly regardless of default paste setting"
    );
}

#[test]
fn fit_width_zoom_fits_inside_usable_viewport_without_scrollbar_overflow() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("session");
    let layout = session.ensure_layout().expect("layout").clone();
    for raw_scroll_area_w in [520.0_f64, 820.0, 1180.0, 1600.0] {
        let usable_vp_w = raw_scroll_area_w - super::SCROLLBAR_THICKNESS_PX;
        let res = session
            .execute_command(CommandRequest::new(
                CommandId::new("view.zoom_fit_width").expect("cmd"),
                json!({ "viewportWidthPt": usable_vp_w }),
            ))
            .expect("fit width");
        let zoom = res.data["zoom"].as_f64().expect("zoom");
        let geom = DocumentViewportGeometry::from_layout_with_config(
            &layout,
            usable_vp_w,
            zoom,
            1.0,
            super::ViewportLayoutConfig::default(),
        );
        assert!(
            geom.total_width_px <= usable_vp_w + 0.5,
            "total_width_px ({}) exceeded usable_vp_w ({usable_vp_w}) at scroll_area_w={raw_scroll_area_w}, zoom={zoom}",
            geom.total_width_px
        );
        assert!(geom.total_width_px <= raw_scroll_area_w - super::SCROLLBAR_THICKNESS_PX + 0.5);
    }
}

#[test]
fn is_canvas_dispatch_allowed_blocks_hidden_feature_shortcuts_and_dialogs() {
    use crate::keymap_bridge::KeyDispatch;
    use crate::state::ActiveDialog;

    let minimal = crate::feature_groups::FeatureVisibility::minimal();
    let full = crate::feature_groups::FeatureVisibility::all_enabled();

    let track_cmd = CommandRequest::new(
        CommandId::new("review.toggleTrackChanges").expect("cmd"),
        json!({}),
    );
    let track_dispatch = KeyDispatch::Shortcut(track_cmd);
    assert!(!super::is_canvas_dispatch_allowed(
        &track_dispatch,
        &minimal
    ));
    assert!(super::is_canvas_dispatch_allowed(&track_dispatch, &full));

    let equation_dlg = KeyDispatch::HostDialog {
        trigger: "ui.openEquation",
        dialog: ActiveDialog::Equation,
    };
    assert!(!super::is_canvas_dispatch_allowed(&equation_dlg, &minimal));
    assert!(super::is_canvas_dispatch_allowed(&equation_dlg, &full));

    let find_dlg = KeyDispatch::HostDialog {
        trigger: "ui.openFind",
        dialog: ActiveDialog::FindReplace { replace: false },
    };
    assert!(super::is_canvas_dispatch_allowed(&find_dlg, &minimal));
}

#[test]
fn page_border_comment_icons_anchor_at_right_edge_stack_and_stay_visible_when_narrow() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertPageBreak").unwrap(),
            json!({}),
        ))
        .unwrap();
    let part_id = session.package().main_part_id().clone();
    let para_id = session.store().body().index().paragraphs()[0];
    let layout = session.ensure_layout().unwrap();
    assert_eq!(layout.pages.len(), 2);

    let make_thread =
        |id: &str, author: &str, text: &str, color: u8, done: bool| rocx_review::CommentThread {
            root: rocx_review::CommentEntry {
                id: id.to_owned(),
                para_id: None,
                author: author.to_owned(),
                initials: None,
                date: None,
                text: text.to_owned(),
                ..rocx_review::CommentEntry::default()
            },
            replies: Vec::new(),
            done,
            anchored_part: Some(part_id.clone()),
            anchor_page: None,
            anchor_y_pt: None,
            author_color: rocx_contracts::AuthorColorIndex(color),
        };
    let threads = vec![
        make_thread("1", "Alice", "First comment", 0, false),
        make_thread("2", "Bob", "Second comment", 1, true),
        make_thread("3", "Carol", "Third comment", 2, false),
        make_thread("4", "Alice", "Page 2 comment", 0, false),
    ];
    let anchors = vec![
        (
            0,
            rocx_layout::PageCommentAnchor {
                comment_id: "1".to_owned(),
                part_id: part_id.clone(),
                paragraph_id: para_id,
                anchor_y_pt: 72.0,
            },
        ),
        (
            0,
            rocx_layout::PageCommentAnchor {
                comment_id: "2".to_owned(),
                part_id: part_id.clone(),
                paragraph_id: para_id,
                anchor_y_pt: 72.0,
            },
        ),
        (
            0,
            rocx_layout::PageCommentAnchor {
                comment_id: "3".to_owned(),
                part_id: part_id.clone(),
                paragraph_id: para_id,
                anchor_y_pt: 72.0,
            },
        ),
        (
            1,
            rocx_layout::PageCommentAnchor {
                comment_id: "4".to_owned(),
                part_id: part_id.clone(),
                paragraph_id: para_id,
                anchor_y_pt: 72.0,
            },
        ),
    ];

    let default_filter = rocx_contracts::MarkupFilter::default();
    let wide_geom = DocumentViewportGeometry::from_layout(layout, 1280.0, 1.0, 1.0);
    let wide_icons = super::layout_page_border_comment_icons(
        &threads,
        &anchors,
        &wide_geom,
        rocx_contracts::MarkupViewMode::SimpleMarkup,
        &default_filter,
        Some("2"),
    );
    assert_eq!(wide_icons.len(), 4);
    assert!(!wide_icons[0].active);
    assert!(wide_icons[1].active);
    assert!(wide_icons[1].resolved);
    for pair in wide_icons.windows(2) {
        if pair[0].page_index == pair[1].page_index {
            assert!(
                pair[0].icon_y_px + pair[0].icon_size_px <= pair[1].icon_y_px,
                "overlapping icons: {:?} vs {:?}",
                pair[0],
                pair[1]
            );
        }
    }
    for icon in &wide_icons {
        let page = wide_geom.page_screen_rect(icon.page_index).unwrap();
        let page_right = page.screen_x_px + page.screen_width_px;
        assert!((icon.icon_x_px + icon.icon_size_px * 0.5 - page_right).abs() < 1.0);
        assert!(icon.icon_x_px + icon.icon_size_px <= wide_geom.total_width_px);
    }

    // Narrow viewport still renders page-border comment icons clamped cleanly inside viewport.
    let narrow_geom = DocumentViewportGeometry::from_layout(layout, 660.0, 1.0, 1.0);
    let narrow_icons = super::layout_page_border_comment_icons(
        &threads,
        &anchors,
        &narrow_geom,
        rocx_contracts::MarkupViewMode::AllMarkup,
        &default_filter,
        None,
    );
    assert_eq!(narrow_icons.len(), 4);
    for icon in &narrow_icons {
        assert!(icon.icon_x_px >= 0.0);
        assert!(icon.icon_x_px + icon.icon_size_px <= narrow_geom.total_width_px);
    }

    // Hidden in NoMarkup / Original and when show_comments is false, and respects author filter.
    assert!(
        super::layout_page_border_comment_icons(
            &threads,
            &anchors,
            &wide_geom,
            rocx_contracts::MarkupViewMode::NoMarkup,
            &default_filter,
            None,
        )
        .is_empty()
    );
    assert!(
        super::layout_page_border_comment_icons(
            &threads,
            &anchors,
            &wide_geom,
            rocx_contracts::MarkupViewMode::Original,
            &default_filter,
            None,
        )
        .is_empty()
    );
    let hide_comments = rocx_contracts::MarkupFilter {
        show_comments: false,
        ..rocx_contracts::MarkupFilter::default()
    };
    assert!(
        super::layout_page_border_comment_icons(
            &threads,
            &anchors,
            &wide_geom,
            rocx_contracts::MarkupViewMode::SimpleMarkup,
            &hide_comments,
            None,
        )
        .is_empty()
    );
    let mut hide_bob = rocx_contracts::MarkupFilter::default();
    hide_bob.hidden_authors.insert("Bob".to_owned());
    let filtered = super::layout_page_border_comment_icons(
        &threads,
        &anchors,
        &wide_geom,
        rocx_contracts::MarkupViewMode::AllMarkup,
        &hide_bob,
        None,
    );
    assert_eq!(filtered.len(), 3);
    assert!(filtered.iter().all(|i| i.author != "Bob"));
}

fn build_commented_test_session(
    body_inner: &str,
    settings_inner: &str,
    comments_inner: &str,
    author: &str,
) -> EditorSession {
    let ct = format!(
        r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/><Override PartName="/word/comments.xml" ContentType="{}"/></Types>"#,
        rocx_store::OPC_CONTENT_TYPES_NS,
        rocx_store::CONTENT_TYPE_RELS,
        rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
        rocx_store::CONTENT_TYPE_STYLES,
        rocx_store::CONTENT_TYPE_SETTINGS,
        rocx_store::CONTENT_TYPE_COMMENTS,
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_OFFICE_DOCUMENT,
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/><Relationship Id="rId3" Type="{}" Target="comments.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_STYLES,
        rocx_store::REL_TYPE_SETTINGS,
        rocx_store::REL_TYPE_COMMENTS,
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{}"><w:body>{body_inner}</w:body></w:document>"#,
        rocx_store::WML_NS,
    );
    let styles = format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS);
    let settings = format!(
        r#"<w:settings xmlns:w="{}">{settings_inner}</w:settings>"#,
        rocx_store::WML_NS,
    );
    let comments = format!(
        r#"<w:comments xmlns:w="{}">{comments_inner}</w:comments>"#,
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
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/comments.xml".to_owned(), comments.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) =
        rocx_store::OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .unwrap();
    EditorSession::from_package(
        pkg,
        None,
        SessionConfig {
            author: rocx_contracts::AuthorIdentity::new(author, None).unwrap(),
            markup_mode: rocx_contracts::MarkupViewMode::SimpleMarkup,
            ..SessionConfig::default()
        },
    )
    .unwrap()
}

fn snapshot_at_para_offset(
    session: &mut EditorSession,
    para_idx: usize,
    utf16_offset: u32,
) -> super::CanvasContextMenuSnapshot {
    let part_id = session.package().main_part_id().clone();
    let para_id = session.store().body().index().paragraphs()[para_idx];
    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id,
                paragraph_id: para_id,
                utf16_offset,
            },
        ))
        .unwrap();
    super::build_context_menu_snapshot(session)
}

fn assert_comment_snap(
    snap: &super::CanvasContextMenuSnapshot,
    expected_id: Option<&str>,
    is_own: bool,
    can_edit: bool,
    can_remove: bool,
) {
    assert_eq!(snap.active_comment_id.as_deref(), expected_id);
    assert_eq!(snap.active_comment_is_current_user, is_own);
    assert_eq!(snap.can_edit_comment, can_edit);
    assert_eq!(snap.can_remove_comment, can_remove);
}

#[test]
fn context_menu_snapshot_exposes_edit_and_remove_comment_with_author_check() {
    use crate::ui::canvas_interaction::is_comment_authored_by_current_user;

    assert!(is_comment_authored_by_current_user("Alice", "alice"));
    assert!(is_comment_authored_by_current_user("  Alice  ", "Alice"));
    assert!(!is_comment_authored_by_current_user("Bob", "Alice"));
    assert!(!is_comment_authored_by_current_user("", "Alice"));
    assert!(!is_comment_authored_by_current_user("Alice", ""));

    let comments_inner = r#"
            <w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>Own note</w:t></w:r></w:p></w:comment>
            <w:comment w:id="2" w:author="Bob"><w:p><w:r><w:t>Other note</w:t></w:r></w:p></w:comment>
            <w:comment w:id="3" w:author="Alice"><w:p><w:r><w:t>Point note</w:t></w:r></w:p></w:comment>
            <w:comment w:id="4" w:author="Alice"><w:p><w:r><w:t>Multi note</w:t></w:r></w:p></w:comment>
        "#;
    let mut session = build_commented_test_session(
        r#"<w:p>
                <w:r><w:t xml:space="preserve">Plain </w:t></w:r>
                <w:commentRangeStart w:id="1"/>
                <w:r><w:t xml:space="preserve">own span </w:t></w:r>
                <w:commentRangeEnd w:id="1"/>
                <w:r><w:commentReference w:id="1"/></w:r>
                <w:commentRangeStart w:id="2"/>
                <w:r><w:t xml:space="preserve">other span</w:t></w:r>
                <w:commentRangeEnd w:id="2"/>
                <w:r><w:commentReference w:id="2"/></w:r>
                <w:r><w:t xml:space="preserve"> </w:t></w:r>
                <w:commentRangeStart w:id="3"/>
                <w:commentRangeEnd w:id="3"/>
                <w:r><w:commentReference w:id="3"/></w:r>
                <w:r><w:t xml:space="preserve">end </w:t></w:r>
                <w:commentRangeStart w:id="4"/>
                <w:r><w:t>multi start</w:t></w:r>
            </w:p>
            <w:p>
                <w:r><w:t>multi end</w:t></w:r>
                <w:commentRangeEnd w:id="4"/>
                <w:r><w:commentReference w:id="4"/></w:r>
            </w:p>"#,
        "",
        comments_inner,
        "Alice",
    );

    assert_comment_snap(
        &snapshot_at_para_offset(&mut session, 0, 2),
        None,
        false,
        false,
        false,
    );
    assert_comment_snap(
        &snapshot_at_para_offset(&mut session, 0, 9),
        Some("1"),
        true,
        true,
        true,
    );
    assert_comment_snap(
        &snapshot_at_para_offset(&mut session, 0, 18),
        Some("2"),
        false,
        false,
        true,
    );
    assert_comment_snap(
        &snapshot_at_para_offset(&mut session, 0, 26),
        Some("3"),
        true,
        true,
        true,
    );
    assert_comment_snap(
        &snapshot_at_para_offset(&mut session, 1, 3),
        Some("4"),
        true,
        true,
        true,
    );

    let mut ro_session = build_commented_test_session(
        r#"<w:p><w:commentRangeStart w:id="1"/><w:r><w:t>Locked</w:t></w:r><w:commentRangeEnd w:id="1"/></w:p>"#,
        r#"<w:documentProtection w:edit="readOnly" w:enforcement="1"/>"#,
        comments_inner,
        "Alice",
    );
    assert_comment_snap(
        &snapshot_at_para_offset(&mut ro_session, 0, 2),
        Some("1"),
        true,
        false,
        false,
    );

    let mut co_session = build_commented_test_session(
        r#"<w:p><w:commentRangeStart w:id="1"/><w:r><w:t>Mine</w:t></w:r><w:commentRangeEnd w:id="1"/><w:commentRangeStart w:id="2"/><w:r><w:t>Theirs</w:t></w:r><w:commentRangeEnd w:id="2"/></w:p>"#,
        r#"<w:documentProtection w:edit="comments" w:enforcement="1"/>"#,
        comments_inner,
        "Alice",
    );
    assert_comment_snap(
        &snapshot_at_para_offset(&mut co_session, 0, 2),
        Some("1"),
        true,
        true,
        true,
    );
    assert_comment_snap(
        &snapshot_at_para_offset(&mut co_session, 0, 7),
        Some("2"),
        false,
        false,
        true,
    );
}

#[test]
fn split_pane_ruler_ids_for_page_and_scroll_resolution() {
    use crate::state::SplitPaneFocus;

    assert_ne!(
        super::ruler_tab_cycler_element_id(SplitPaneFocus::Top),
        super::ruler_tab_cycler_element_id(SplitPaneFocus::Bottom)
    );
    assert_ne!(
        super::horizontal_ruler_element_id(SplitPaneFocus::Top),
        super::horizontal_ruler_element_id(SplitPaneFocus::Bottom)
    );
    assert_ne!(
        super::vertical_ruler_element_id(SplitPaneFocus::Top),
        super::vertical_ruler_element_id(SplitPaneFocus::Bottom)
    );

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertPageBreak").unwrap(),
            json!({}),
        ))
        .unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    assert!(layout.pages.len() >= 2);
    let state = DocumentWindowState::from_startup(
        session,
        ProfilePaths::from_root(std::env::temp_dir().join("rocx-split-pane-ruler-test")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let base_ruler = RulerState::from_state(&state, &layout).expect("ruler");
    let page1_ruler = base_ruler.for_page(&layout, 1);
    assert_eq!(page1_ruler.page_index, 1);
    assert_eq!(page1_ruler.page_width_pt, layout.pages[1].width_pt);
    assert_eq!(page1_ruler.page_height_pt, layout.pages[1].height_pt);
    assert_eq!(
        base_ruler.for_page(&layout, 999).page_index,
        base_ruler.page_index
    );

    let geom = super::DocumentViewportGeometry::from_layout(&layout, 500.0, 1.0, 1.0);
    // When caret page (0) is visible at top scroll (0.0), keep page 0.
    assert_eq!(
        super::resolve_pane_ruler_page_index(&geom, 0.0, 600.0, 0),
        0
    );
    // When scrolled directly onto page 1 while caret remains on page 0, resolve page 1.
    let p1_top = geom.pages[1].screen_y_px;
    assert_eq!(
        super::resolve_pane_ruler_page_index(&geom, -p1_top, 600.0, 0),
        1
    );
    // Non-finite inputs and empty geometry safely clamp to page 0.
    assert_eq!(
        super::resolve_pane_ruler_page_index(&geom, f64::NAN, f64::INFINITY, 0),
        0
    );
    let mut empty_geom = geom.clone();
    empty_geom.pages.clear();
    assert_eq!(
        super::resolve_pane_ruler_page_index(&empty_geom, 0.0, 400.0, 0),
        0
    );
}
