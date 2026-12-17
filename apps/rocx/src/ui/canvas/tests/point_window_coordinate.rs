use super::*;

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
        super::super::RulerDragHandle::FirstLineIndent,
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
                super::super::RulerDragHandle::LeftIndent,
                ruler.left_margin_pt + 36.0,
            ),
        ))
        .unwrap();
    let _ = state.session.ensure_layout().unwrap();
    let mid_layout = state.session.cached_layout().unwrap().clone();
    let mid_ruler = RulerState::from_state(&state, &mid_layout).unwrap();
    let neg_params = mid_ruler.indent_command_for_drag(
        super::super::RulerDragHandle::FirstLineIndent,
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
        Some(super::super::RulerDragHandle::FirstLineIndent)
    );
    assert_eq!(
        ruler.hit_test_indent_handle(shared_x, 16.0, 1.0),
        Some(super::super::RulerDragHandle::LeftIndent)
    );
    assert_eq!(
        ruler.hit_test_indent_handle(ruler.right_indent_marker_pt(), 16.0, 1.0),
        Some(super::super::RulerDragHandle::RightIndent)
    );
    assert_eq!(
        ruler.hit_test_indent_handle(ruler.right_indent_marker_pt(), 4.0, 1.0),
        None
    );

    let right_ptr_x = ruler.right_indent_marker_pt() - 24.0;
    let offset =
        ruler.drag_offset_for_pointer(super::super::RulerDragHandle::RightIndent, right_ptr_x);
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
        assert!(super::super::is_ruler_read_only(&state.session));
    }
    state
        .session
        .set_view_mode(rocx_contracts::DocumentViewMode::PrintLayout);
    assert!(!super::super::is_ruler_read_only(&state.session));
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "readOnly", "enforcement": true }),
        ))
        .unwrap();
    assert!(super::super::is_ruler_read_only(&state.session));
}

#[test]
fn ruler_double_click_action_routes_tabs_indents_and_margins() {
    let mut ruler = super::super::RulerState {
        unit: super::super::RulerUnit::Centimeters,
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
        active_tab_alignment: super::super::RulerTabAlignment::Left,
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
        super::super::HorizontalRulerDoubleClickAction::OpenPageSetup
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
        super::super::HorizontalRulerDoubleClickAction::OpenParagraphIndents
    );
    assert_eq!(
        ruler.resolve_double_click_action(72.0 + 144.0, 14.0, 1.0, 18.0, false, false),
        super::super::HorizontalRulerDoubleClickAction::OpenTabsAt { position_pt: 144.0 }
    );
    assert_eq!(
        ruler.resolve_double_click_action(72.0 + 90.0, 14.0, 1.0, 18.0, false, false),
        super::super::HorizontalRulerDoubleClickAction::OpenTabsAt { position_pt: 90.0 }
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
        super::super::HorizontalRulerDoubleClickAction::OpenParagraphIndents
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
            .margin_command_for_drag(super::super::RulerDragHandle::LeftMargin, f64::NAN)
            .unwrap()["leftTwips"]
            .as_i64(),
        Some(0)
    );
    assert_eq!(
        ruler
            .margin_command_for_drag(super::super::RulerDragHandle::TopMargin, f64::INFINITY)
            .unwrap()["topTwips"]
            .as_i64(),
        Some(0)
    );
    let guide_v = ruler.drag_guide_for_state(super::super::RulerDragState {
        handle: super::super::RulerDragHandle::LeftMargin,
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
    assert_eq!(guide_v.axis, super::super::RulerGuideAxis::Vertical);
    assert!(!guide_v.is_pull_off_delete);
    assert!(guide_v.readout.as_ref().contains("in") || guide_v.readout.as_ref().contains("cm"));
    let guide_h = ruler.drag_guide_for_state(super::super::RulerDragState {
        handle: super::super::RulerDragHandle::TopMargin,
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
    assert_eq!(guide_h.axis, super::super::RulerGuideAxis::Horizontal);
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
        assert_eq!(super::super::ruler_tab_alignment_wire(next), wire);
        assert_eq!(super::super::ruler_tab_alignment_i18n_key(next), key);
        let tip = super::super::ruler_tab_alignment_tooltip(cat, next);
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
    let drag_keep = super::super::RulerDragState {
        handle: super::super::RulerDragHandle::TabStop { index: 0 },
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

    let drag_delete = super::super::RulerDragState {
        delta_y_px: super::super::RULER_TAB_PULL_OFF_THRESHOLD_PX + 2.0,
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
