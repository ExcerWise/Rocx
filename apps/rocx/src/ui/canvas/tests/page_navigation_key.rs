use super::*;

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

#[test]
fn multi_page_geometry_places_pages_side_by_side_and_hit_tests_2d_rows() {
    let layout = build_n_page_letter_layout(5);
    assert_eq!(layout.pages.len(), 5);

    let zoom = 0.75;
    let vp_w = 1200.0;
    let ltr_cfg = super::super::ViewportLayoutConfig {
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
    let rtl_cfg = super::super::ViewportLayoutConfig {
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

    let ltr_cfg = super::super::ViewportLayoutConfig {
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
    assert!((spine_gap_12 - super::super::BOOK_SPINE_GAP_PX).abs() < 1e-6);
    assert!((spine_gap_34 - super::super::BOOK_SPINE_GAP_PX).abs() < 1e-6);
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
    let rtl_cfg = super::super::ViewportLayoutConfig {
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
        ((rp1.screen_x_px - (rp2.screen_x_px + rp2.screen_width_px))
            - super::super::BOOK_SPINE_GAP_PX)
            .abs()
            < 1e-6
    );
}

#[test]
fn hide_whitespace_clips_vertical_margins_and_preserves_page_coordinate_mapping() {
    let layout = build_n_page_letter_layout(2);
    let zoom = 1.25;
    let normal_geom = DocumentViewportGeometry::from_layout(&layout, 1000.0, zoom, 1.0);
    let hide_cfg = super::super::ViewportLayoutConfig {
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
        super::super::ViewportLayoutConfig {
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
        super::super::ViewportLayoutConfig {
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
    assert_eq!(super::super::compute_book_spine_seams(&book_even).len(), 2);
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
        super::super::ViewportLayoutConfig::default(),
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
        super::super::ViewportLayoutConfig {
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
        super::super::ViewportLayoutConfig {
            spread_mode: rocx_contracts::PageSpreadMode::BookView,
            hide_whitespace: false,
            is_rtl: false,
            forced_columns: None,
        },
    );
    let seams = super::super::compute_book_spine_seams(&book_5);
    assert_eq!(seams.len(), 2);
    assert!((seams[0].width() - super::super::BOOK_SPINE_GAP_PX).abs() < 1e-6);

    let layout_2 = build_n_page_letter_layout(2);
    let book_2_rtl = DocumentViewportGeometry::from_layout_with_config(
        &layout_2,
        1200.0,
        0.75,
        1.0,
        super::super::ViewportLayoutConfig {
            spread_mode: rocx_contracts::PageSpreadMode::BookView,
            hide_whitespace: false,
            is_rtl: true,
            forced_columns: None,
        },
    );
    assert!(book_2_rtl.page_screen_rect(0).unwrap().is_book_left);
    assert!(book_2_rtl.page_screen_rect(1).unwrap().is_book_right);
    assert!(super::super::compute_book_spine_seams(&book_2_rtl).is_empty());

    // Hide Whitespace 2px page-break hairline & overlay vertical band clipping.
    let hide_2 = DocumentViewportGeometry::from_layout_with_config(
        &layout_2,
        1000.0,
        1.0,
        1.0,
        super::super::ViewportLayoutConfig {
            spread_mode: rocx_contracts::PageSpreadMode::SinglePage,
            hide_whitespace: true,
            is_rtl: false,
            forced_columns: None,
        },
    );
    let hairlines = super::super::compute_hide_whitespace_hairlines(&hide_2);
    assert_eq!(hairlines.len(), 1);
    assert!((hairlines[0].height() - 2.0).abs() < 1e-6);
    let hp0 = hide_2.page_screen_rect(0).unwrap();
    assert!(
        super::super::clip_rect_to_visible_band(hp0, kurbo::Rect::new(10.0, 0.0, 50.0, 30.0))
            .is_none()
    );
    let clipped_sel =
        super::super::clip_rect_to_visible_band(hp0, kurbo::Rect::new(10.0, 50.0, 50.0, 120.0))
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
        super::super::ViewportLayoutConfig {
            spread_mode: rocx_contracts::PageSpreadMode::BookView,
            hide_whitespace: false,
            is_rtl: false,
            forced_columns: None,
        },
    );
    let balloons = super::super::layout_margin_comment_balloons(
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
        super::super::ViewportLayoutConfig {
            spread_mode: rocx_contracts::PageSpreadMode::SinglePage,
            hide_whitespace: true,
            is_rtl: false,
            forced_columns: None,
        },
    );
    let snap_a = super::super::resolve_a11y_snapshot_for_session(
        &a11y_cache,
        &s_mut,
        &[0],
        &g_single,
        1.0,
        (0.0, 0.0),
    );
    let snap_b = super::super::resolve_a11y_snapshot_for_session(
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
        let hostile_cfg = super::super::ViewportLayoutConfig {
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
    let (page_idx, rect, _) = super::super::selected_drawing_rect(&layout, drawing_id).unwrap();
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
        super::super::apply_right_click_hit(&mut session, page_idx, center);
        assert_eq!(
            session.selection().selected_drawing(),
            None,
            "right-click must not select drawing in {ro_mode:?}"
        );
    }

    // Back in editable PrintLayout, right-click selects the drawing normally.
    session.set_view_mode(rocx_contracts::DocumentViewMode::PrintLayout);
    super::super::apply_right_click_hit(&mut session, page_idx, center);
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
    super::super::apply_right_click_hit(&mut session, page_idx, center);
    assert_eq!(session.selection().selected_drawing(), None);
}

#[test]
fn hide_whitespace_visible_y_band_handles_non_positive_nan_and_inverted_margins() {
    let base_layout = build_n_page_letter_layout(1);
    let mut page = (*base_layout.pages[0]).clone();

    for bad_height in [0.0, -10.0, f64::NAN, f64::INFINITY] {
        page.height_pt = bad_height;
        let band_hide = super::super::compute_visible_y_band(&page, true);
        assert!(band_hide.0.is_finite() && band_hide.1.is_finite());
        assert!(band_hide.1 >= band_hide.0);
        let band_full = super::super::compute_visible_y_band(&page, false);
        assert!(band_full.0.is_finite() && band_full.1.is_finite());
        assert!(band_full.1 >= band_full.0);
    }

    page.height_pt = 792.0;
    page.content_rect = kurbo::Rect::new(72.0, 600.0, 540.0, 100.0);
    assert_eq!(
        super::super::compute_visible_y_band(&page, true),
        (0.0, 792.0)
    );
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
        super::super::ViewportLayoutConfig {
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
        super::super::drawing_overlay_band_mask(&normal_geom, canvas_bounds, viewport_clip, 0)
            .is_none()
    );

    let mask0 =
        super::super::drawing_overlay_band_mask(&hide_geom, canvas_bounds, viewport_clip, 0)
            .expect("hide whitespace must produce band mask for page 0");
    let mask1 =
        super::super::drawing_overlay_band_mask(&hide_geom, canvas_bounds, viewport_clip, 1)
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
        super::super::drawing_overlay_band_mask(&hide_geom, canvas_bounds, page1_only_clip, 0)
            .expect("offscreen page 0 still returns intersected clip");
    assert!(offscreen_mask0.is_empty());

    // A Rotate handle sitting above page 1's collapsed top margin must not intersect page 0's band mask.
    let top_edge_drawing = kurbo::Rect::new(
        100.0,
        p1.visible_y_min_pt,
        220.0,
        p1.visible_y_min_pt + 80.0,
    );
    let handles = super::super::drawing_handle_positions(top_edge_drawing, true, hide_geom.zoom);
    let rotate_pt = handles
        .iter()
        .find(|(k, _)| matches!(k, super::super::DrawingHandleKind::Rotate))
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
        super::super::drawing_overlay_band_mask(&hide_geom, canvas_bounds, viewport_clip, 99)
            .is_none()
    );
}
