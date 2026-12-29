use super::*;

#[test]
fn split_view_document_canvas_element_ids_are_distinct_per_pane() {
    assert_eq!(
        super::super::document_canvas_element_id(crate::state::SplitPaneFocus::Top),
        "docx-canvas-surface"
    );
    assert_eq!(
        super::super::document_canvas_element_id(crate::state::SplitPaneFocus::Bottom),
        "docx-canvas-surface-bottom"
    );
}

#[test]
fn crop_mode_overlay_uncropped_frame_and_band_mask_clamp() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session.set_hide_whitespace(true);
    session.ensure_layout().unwrap();
    let layout = session.cached_layout().unwrap();
    let cfg = super::super::ViewportLayoutConfig {
        hide_whitespace: true,
        ..super::super::ViewportLayoutConfig::default()
    };
    let geom = super::super::DocumentViewportGeometry::from_layout_with_config(
        layout, 1000.0, 1.0, 1.0, cfg,
    );
    let p0 = geom.page_screen_rect(0).expect("page 0");
    let canvas_bounds = gpui_kit::Bounds {
        origin: gpui_kit::point(gpui_kit::px(0.0), gpui_kit::px(20.0)),
        size: gpui_kit::size(gpui_kit::px(1000.0), gpui_kit::px(700.0)),
    };
    let band = super::super::drawing_overlay_band_mask(&geom, canvas_bounds, canvas_bounds, 0)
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
    let uncropped = super::super::expanded_uncropped_drawing_rect(visible_rect, crop);
    assert!((uncropped.width() - 160.0).abs() < 0.1);
    assert!((uncropped.height() - 100.0).abs() < 0.1);
    assert!((uncropped.x0 - 80.0).abs() < 0.1);

    let handles = super::super::drawing_handle_positions_for_mode(visible_rect, true, 1.0, true);
    assert_eq!(handles.len(), 8);
    for (kind, (hx, hy)) in handles {
        let bars = super::super::crop_bracket_bars(kind, hx as f32, hy as f32);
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

    let book_cfg = super::super::ViewportLayoutConfig {
        spread_mode: rocx_contracts::PageSpreadMode::BookView,
        ..super::super::ViewportLayoutConfig::default()
    };
    let geom = super::super::DocumentViewportGeometry::from_layout_with_config(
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
    let geom = super::super::DocumentViewportGeometry::from_layout(&layout, 1000.0, 1.0, 1.0);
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

    assert!(
        super::super::try_arm_text_move_drag(&mut session, 0, dest_pt, dest_win, false).is_none()
    );

    let mut click_drag =
        super::super::try_arm_text_move_drag(&mut session, 0, inside_pt, inside_win, false)
            .expect("arm text move inside selection");
    let jitter_win = (inside_win.0 + 2.5, inside_win.1 + 1.0);
    super::super::update_text_move_drag(
        &mut click_drag,
        &mut session,
        &geom,
        (0.0, 0.0),
        jitter_win,
        false,
    );
    assert!(!click_drag.activated);
    let click_outcome = super::super::finish_text_move_drag(
        click_drag,
        &mut session,
        &geom,
        (0.0, 0.0),
        Some(jitter_win),
        false,
    )
    .unwrap();
    assert_eq!(click_outcome, super::super::TextMoveOutcome::CollapsedClick);
    assert!(session.selection().is_collapsed());
    assert_eq!(first_paragraph_text(&session, pid), "Hello brave world");

    select_first_paragraph_span(&mut session, &main_id, pid, 0, 6);
    let rev_before_self = session.snapshot().revision;
    let self_win = (inside_win.0 + 6.0, inside_win.1);
    let self_outcome =
        run_text_move_drag_step(&mut session, &geom, inside_pt, inside_win, self_win, false);
    assert_eq!(self_outcome, super::super::TextMoveOutcome::NoOp);
    assert_eq!(session.snapshot().revision, rev_before_self);
    assert_eq!(first_paragraph_text(&session, pid), "Hello brave world");

    select_first_paragraph_span(&mut session, &main_id, pid, 0, 6);
    assert_eq!(
        run_text_move_drag_step(&mut session, &geom, inside_pt, inside_win, dest_win, false),
        super::super::TextMoveOutcome::Moved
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
        super::super::TextMoveOutcome::Copied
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
    let plan = super::super::classify_dropped_paths(&inputs, &sandbox);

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
            super::super::DroppedPathRejectionReason::UnsupportedExtension,
        ),
        (
            read_dir.join("folder"),
            super::super::DroppedPathRejectionReason::NotRegularFile,
        ),
        (
            outside_dir.join("secret.docx"),
            super::super::DroppedPathRejectionReason::SandboxBlocked,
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
                super::super::DroppedPathRejectionReason::FileTooLarge { .. }
            )
    }));
    if symlink_created {
        assert!(plan.rejected.iter().any(|r| {
            r.path == read_dir.join("link.png")
                && r.reason == super::super::DroppedPathRejectionReason::SymlinkRejected
        }));
    }

    assert!(
        !super::super::format_rejected_drops_banner(&plan.rejected[..1], Locale::De).is_empty()
    );
    assert!(!super::super::format_rejected_drops_banner(&plan.rejected, Locale::Ar).is_empty());

    assert_drop_execution_paths(&root, &read_dir, &outside_dir, sandbox);
    let _ = std::fs::remove_dir_all(&root);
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
    let geom = super::super::DocumentViewportGeometry::from_layout(&layout, 1000.0, 1.0, 1.0);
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
    assert!(!super::super::selection_supports_text_move(&session));
    assert!(
        super::super::try_arm_text_move_drag(&mut session, 0, inside_pt, inside_win, false)
            .is_none()
    );
    assert!(super::super::hit_test_and_select_at_page_point(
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
    assert!(!super::super::selection_supports_text_move(&session));
    assert!(
        super::super::try_arm_text_move_drag(&mut session, 0, inside_pt, inside_win, false)
            .is_none()
    );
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
    assert!(!super::super::selection_supports_text_move(&session));
    cross_sel.set_table_cells(vec![cell0_p, cell1_p]);
    session.set_selection(cross_sel).unwrap();
    assert!(!super::super::selection_supports_text_move(&session));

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
    assert!(!super::super::selection_supports_text_move(&sdt_s));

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
    assert!(!super::super::selection_supports_text_move(&forms_s));
}

#[test]
fn drop_caret_overlay_bounds_rejects_non_finite_and_non_positive_heights() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let layout = session.ensure_layout().unwrap();
    let geom = super::super::DocumentViewportGeometry::from_layout(layout, 1000.0, 1.0, 1.0);
    let frame = super::super::CanvasRenderFrame {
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
        selected_drawing_rotation_deg: 0.0,
        selected_drawing_unrotated_rect: None,
        image_crop_mode: false,
        redaction_area_draw_mode: false,
        table_handles: Vec::new(),
        active_table_id: None,
        ruler_unit: super::super::RulerUnit::Inches,
        ruler_drag_guide: None,
        comment_icons: Vec::new(),
        header_footer_overlays: Vec::new(),
        textbox_badges: Vec::new(),
        inspector_highlights: Vec::new(),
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
        assert!(super::super::drop_caret_window_bounds_px(&frame, bad, bounds).is_none());
    }

    let valid = make_caret(72.0, 72.0, 14.0);
    assert!(super::super::drop_caret_window_bounds_px(&frame, valid, bounds).is_some());
}

#[test]
fn header_footer_pill_overlays_suppress_off_band_scrolled_pills() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    let page = &layout.pages[0];
    let summary = rocx_store::read_section_hf_state(session.package(), 0);
    let overlay =
        super::super::compute_header_footer_pill_rects(page, session.selection().story(), &summary);
    let mut geom = super::super::DocumentViewportGeometry::from_layout(&layout, 1000.0, 1.0, 1.0);
    // Simulate partial scroll / hide-whitespace clipping top header band out of visible_y_min_pt.
    let hdr_y1 = overlay.header_pill.as_ref().unwrap().pill_rect_pt.y1;
    geom.pages[0].visible_y_min_pt = hdr_y1 + 8.0;
    let frame = super::super::CanvasRenderFrame {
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
        selected_drawing_rotation_deg: 0.0,
        selected_drawing_unrotated_rect: None,
        image_crop_mode: false,
        redaction_area_draw_mode: false,
        table_handles: Vec::new(),
        active_table_id: None,
        ruler_unit: super::super::RulerUnit::Inches,
        ruler_drag_guide: None,
        comment_icons: Vec::new(),
        header_footer_overlays: vec![overlay.clone()],
        textbox_badges: Vec::new(),
        inspector_highlights: Vec::new(),
        tokens: crate::ui::theme::DocumentSurfaceTokens::for_surface(false, false),
        os_scale: 1.0,
    };
    let pills_hdr_clipped = super::super::visible_header_footer_pills_for_page(
        &frame,
        &frame.geometry.pages[0],
        &overlay,
        Some((0, rocx_store::HeaderFooterKind::Header)),
    );
    assert!(
        pills_hdr_clipped.is_empty(),
        "off-band header pill must be suppressed"
    );

    let pills_ftr_visible = super::super::visible_header_footer_pills_for_page(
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
    let mut geom = super::super::DocumentViewportGeometry::from_layout(&layout, 1000.0, 1.0, 1.0);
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

    let frame = super::super::CanvasRenderFrame {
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
        selected_drawing_rotation_deg: 0.0,
        selected_drawing_unrotated_rect: None,
        image_crop_mode: false,
        redaction_area_draw_mode: false,
        table_handles: Vec::new(),
        active_table_id: None,
        ruler_unit: super::super::RulerUnit::Inches,
        ruler_drag_guide: None,
        comment_icons: Vec::new(),
        header_footer_overlays: Vec::new(),
        textbox_badges: vec![hdr_badge, straddling_top_badge, body_badge, footer_badge],
        inspector_highlights: Vec::new(),
        tokens: crate::ui::theme::DocumentSurfaceTokens::for_surface(false, false),
        os_scale: 1.0,
    };

    let visible = super::super::visible_textbox_badges_for_page(&frame, &frame.geometry.pages[0]);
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
