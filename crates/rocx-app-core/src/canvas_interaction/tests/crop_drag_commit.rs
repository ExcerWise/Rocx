use super::*;

#[test]
fn crop_drag_commit_never_panics_on_untrusted_src_rect_100k_and_extreme_bounds() {
    for (l, t, r, b, handle, dx) in [
        ("0", "0", "100000", "0", DrawingHandleKind::CropLeft, 12.0),
        ("100000", "0", "0", "0", DrawingHandleKind::CropRight, -12.0),
        (
            "120000",
            "120000",
            "120000",
            "120000",
            DrawingHandleKind::CropLeft,
            18.0,
        ),
        (
            "120000",
            "120000",
            "120000",
            "120000",
            DrawingHandleKind::CropRight,
            -18.0,
        ),
        (
            "-500",
            "-200",
            "9999999999",
            "-1",
            DrawingHandleKind::CropLeft,
            10.0,
        ),
        (
            "9999999999",
            "0",
            "-500",
            "100000",
            DrawingHandleKind::CropRight,
            -10.0,
        ),
    ] {
        let (mut session, did) = session_with_crafted_src_rect(l, t, r, b);
        let _ = session.ensure_layout().unwrap();
        let layout = session.cached_layout().unwrap().clone();
        let (_, rect, _) = selected_drawing_rect(&layout, did).unwrap_or((
            0,
            kurbo::Rect::new(0.0, 0.0, 72.0, 72.0),
            false,
        ));

        let res = commit_drawing_drag(&mut session, did, handle, rect, (dx, 0.0));
        assert!(
            res.is_ok(),
            "crop drag failed for ({l},{t},{r},{b}): {res:?}"
        );
        let (cl, ct, cr, cb) = read_existing_drawing_crop(&session, did);
        assert!((0..=99_999).contains(&cl) && (0..=99_999).contains(&cr));
        assert!((0..=99_999).contains(&ct) && (0..=99_999).contains(&cb));
        assert!(cl + cr < 100_000);
        assert!(ct + cb < 100_000);
    }
}

#[test]
fn story_scope_safe_links_cursors_handles_and_drag_preview() {
    for kind in [
        DrawingHandleKind::TopLeft,
        DrawingHandleKind::TopCenter,
        DrawingHandleKind::TopRight,
        DrawingHandleKind::MiddleLeft,
        DrawingHandleKind::MiddleRight,
        DrawingHandleKind::BottomLeft,
        DrawingHandleKind::BottomCenter,
        DrawingHandleKind::BottomRight,
        DrawingHandleKind::Rotate,
        DrawingHandleKind::CropLeft,
        DrawingHandleKind::CropRight,
        DrawingHandleKind::Anchor,
    ] {
        let _ = kind.cursor_kind();
    }

    let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    s.execute_command(CommandRequest::new(
        CommandId::new("insert.headerFooter").unwrap(),
        json!({ "action": "create", "kind": "header", "type": "first" }),
    ))
    .unwrap();
    s.execute_command(CommandRequest::new(
        CommandId::new("insert.footnote").unwrap(),
        json!({ "text": "note" }),
    ))
    .unwrap();
    let main_id = s.package().main_part_id().clone();
    assert_eq!(
        super::super::part_id_to_story_scope(s.package(), &main_id),
        Some(rocx_store::StoryScope::Body)
    );
    assert!(matches!(
        super::super::part_id_to_story_scope(
            s.package(),
            &rocx_contracts::PartId::new("word/footnotes.xml").unwrap()
        ),
        Some(rocx_store::StoryScope::NotesPart { .. })
    ));
    assert!(matches!(
        super::super::part_id_to_story_scope(
            s.package(),
            &rocx_contracts::PartId::new("word/endnotes.xml").unwrap()
        ),
        Some(rocx_store::StoryScope::NotesPart { .. })
    ));
    assert!(matches!(
        super::super::part_id_to_story_scope(
            s.package(),
            &rocx_contracts::PartId::new("word/header1.xml").unwrap()
        ),
        Some(rocx_store::StoryScope::HeaderFooter { .. })
    ));
    assert_eq!(
        super::super::part_id_to_story_scope(
            s.package(),
            &rocx_contracts::PartId::new("word/custom99.xml").unwrap()
        ),
        None
    );

    assert_eq!(
        super::super::resolve_safe_click_link("  https://example.org/x  "),
        Some(super::super::SafeClickLink::ExternalUrl(
            "https://example.org/x".to_owned()
        ))
    );
    assert_eq!(
        super::super::resolve_safe_click_link("http://example.org"),
        Some(super::super::SafeClickLink::ExternalUrl(
            "http://example.org".to_owned()
        ))
    );
    assert_eq!(
        super::super::resolve_safe_click_link("mailto:dev@example.org"),
        Some(super::super::SafeClickLink::ExternalUrl(
            "mailto:dev@example.org".to_owned()
        ))
    );
    assert_eq!(
        super::super::resolve_safe_click_link("#Sec1"),
        Some(super::super::SafeClickLink::InternalBookmark(
            "Sec1".to_owned()
        ))
    );
    for bad in [
        "",
        "#",
        "#bad\nanchor",
        "javascript:alert(1)",
        "file:///etc/passwd",
        "ftp://host/x",
    ] {
        assert_eq!(super::super::resolve_safe_click_link(bad), None);
    }

    let rect = kurbo::Rect::new(100.0, 100.0, 200.0, 160.0);
    let handles = super::super::drawing_handle_positions(rect, true, 1.0);
    assert_eq!(handles.len(), 12);
    let narrow_handles =
        super::super::drawing_handle_positions(kurbo::Rect::new(0.0, 0.0, 20.0, 20.0), false, 0.1);
    assert_eq!(narrow_handles.len(), 9);
    assert_eq!(
        super::super::hit_test_drawing_handle(rect, true, (100.0, 100.0), 1.0),
        Some(DrawingHandleKind::TopLeft)
    );
    assert_eq!(
        super::super::hit_test_drawing_handle(rect, true, (0.0, 0.0), 1.0),
        None
    );

    for kind in [
        DrawingHandleKind::TopLeft,
        DrawingHandleKind::TopCenter,
        DrawingHandleKind::TopRight,
        DrawingHandleKind::MiddleLeft,
        DrawingHandleKind::MiddleRight,
        DrawingHandleKind::BottomLeft,
        DrawingHandleKind::BottomCenter,
        DrawingHandleKind::BottomRight,
        DrawingHandleKind::CropLeft,
        DrawingHandleKind::CropRight,
        DrawingHandleKind::Anchor,
        DrawingHandleKind::Rotate,
    ] {
        let preview = super::super::preview_drawing_drag(rect, kind, (15.0, -10.0));
        assert!(preview.width() >= 8.0 && preview.height() >= 8.0);
    }
}

#[test]
fn hit_test_selection_links_floating_drawing_drag_and_context_menu() {
    let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    s.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": "Hello Teh target" }),
    ))
    .unwrap();
    s.execute_command(CommandRequest::new(
        CommandId::new("insert.bookmark").unwrap(),
        json!({ "name": "sec_top", "start": 0, "end": 5 }),
    ))
    .unwrap();
    s.execute_command(CommandRequest::new(
        CommandId::new("insert.hyperlink").unwrap(),
        json!({ "url": "https://example.org", "start": 10, "end": 16 }),
    ))
    .unwrap();
    s.ensure_layout().unwrap();
    let layout = s.cached_layout().unwrap().clone();
    let para_box = match &layout.pages[0].columns[0].blocks[0] {
        rocx_layout::BlockBox::Paragraph(p) => p.clone(),
        rocx_layout::BlockBox::Table(_) | rocx_layout::BlockBox::SubDocument(_) => {
            panic!("expected para")
        }
    };
    let y_mid = (para_box.rect.y0 + para_box.rect.y1) * 0.5;
    let x_start = para_box.rect.x0 + 4.0;
    let x_link = (para_box.rect.x0 + para_box.rect.x1) * 0.6;

    assert!(super::super::hit_test_and_select_at_page_point(
        &mut s,
        0,
        (x_start, y_mid),
        false
    ));
    assert!(super::super::hit_test_and_select_at_page_point(
        &mut s,
        0,
        (x_start + 18.0, y_mid),
        true
    ));
    let anchor = s.selection().anchor();
    assert!(super::super::extend_selection_during_drag(
        &mut s,
        &anchor,
        0,
        (x_start + 30.0, y_mid)
    ));
    assert!(super::super::select_word_at_page_point(
        &mut s,
        0,
        (x_start + 3.0, y_mid)
    ));
    assert!(!s.selection().is_caret_collapsed());
    assert!(super::super::select_paragraph_at_page_point(
        &mut s,
        0,
        (x_start + 3.0, y_mid)
    ));

    // Move caret over misspelled word "Teh" for suggestions snapshot.
    let pid = s.store().body().index().paragraphs()[0];
    let main_id = s.package().main_part_id().clone();
    s.set_selection(rocx_commands::DocumentSelection::collapsed(
        rocx_store::StoryScope::Body,
        rocx_layout::CaretPosition {
            part_id: main_id,
            paragraph_id: pid,
            utf16_offset: 7,
        },
    ))
    .unwrap();
    let snap_spell = super::super::build_context_menu_snapshot(&mut s);
    assert!(snap_spell.can_undo);
    assert!(snap_spell.can_add_comment);

    let _ = super::super::click_link_at_page_point(&mut s, 0, (x_link, y_mid));

    // Insert floating drawing and exercise hit_test, select, preview, rotate, anchor, resize.
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let img = s
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "widthEmu": 914_400,
                "heightEmu": 914_400,
                "anchor": {
                    "mode": "square",
                    "relativeFromH": "page",
                    "offsetXEmu": 914_400,
                    "relativeFromV": "page",
                    "offsetYEmu": 914_400
                }
            }),
        ))
        .unwrap();
    let did = NodeId(img.data["drawingId"].as_u64().unwrap());
    s.ensure_layout().unwrap();
    let lay_img = s.cached_layout().unwrap().clone();
    let (_, img_rect, is_float) = selected_drawing_rect(&lay_img, did).expect("floating rect");
    assert!(is_float);
    let center = (
        (img_rect.x0 + img_rect.x1) * 0.5,
        (img_rect.y0 + img_rect.y1) * 0.5,
    );
    let hit =
        super::super::hit_test_drawing_at_page_point(&lay_img, 0, center).expect("drawing hit");
    assert!(super::super::select_drawing_at_hit(&mut s, &hit));
    assert!(
        commit_drawing_drag(
            &mut s,
            did,
            DrawingHandleKind::TopLeft,
            img_rect,
            (-5.0, -5.0)
        )
        .is_ok()
    );
    assert!(
        commit_drawing_drag(
            &mut s,
            did,
            DrawingHandleKind::BottomRight,
            img_rect,
            (10.0, 10.0)
        )
        .is_ok()
    );
    assert!(
        commit_drawing_drag(
            &mut s,
            did,
            DrawingHandleKind::Rotate,
            img_rect,
            (10.0, 0.0)
        )
        .is_ok()
    );
    assert!(
        commit_drawing_drag(
            &mut s,
            did,
            DrawingHandleKind::Anchor,
            img_rect,
            (12.0, 12.0)
        )
        .is_ok()
    );
    assert!(
        commit_drawing_drag(
            &mut s,
            did,
            DrawingHandleKind::CropRight,
            img_rect,
            (-8.0, 0.0)
        )
        .is_ok()
    );
    let snap_draw = super::super::build_context_menu_snapshot(&mut s);
    assert!(snap_draw.has_drawing);
    assert!(snap_draw.has_selection);
}

#[test]
fn crop_handle_drag_resizes_inline_and_floating_drawings_without_stretching() {
    let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";

    // Inline 100pt x 60pt drawing.
    let inline_res = s
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "widthEmu": 1_270_000,
                "heightEmu": 762_000,
            }),
        ))
        .unwrap();
    let inline_id = NodeId(inline_res.data["drawingId"].as_u64().unwrap());
    let _ = s.ensure_layout().unwrap();
    let lay0 = s.cached_layout().unwrap().clone();
    let (_, in_rect0, is_float0) = selected_drawing_rect(&lay0, inline_id).unwrap();
    assert!(!is_float0);

    // CropRight inward 25pt -> 75pt width x 60pt height.
    assert!(
        commit_drawing_drag(
            &mut s,
            inline_id,
            DrawingHandleKind::CropRight,
            in_rect0,
            (-25.0, 0.0)
        )
        .unwrap()
    );
    let _ = s.ensure_layout().unwrap();
    let lay1 = s.cached_layout().unwrap().clone();
    let (_, in_rect1, _) = selected_drawing_rect(&lay1, inline_id).unwrap();
    assert!((in_rect1.width() - 75.0).abs() < 0.25);
    assert!((in_rect1.height() - 60.0).abs() < 0.25);
    assert_eq!(read_existing_drawing_crop(&s, inline_id), (0, 0, 25_000, 0));

    // Chained CropLeft inward 25pt -> 50pt width x 60pt height.
    assert!(
        commit_drawing_drag(
            &mut s,
            inline_id,
            DrawingHandleKind::CropLeft,
            in_rect1,
            (25.0, 0.0)
        )
        .unwrap()
    );
    let _ = s.ensure_layout().unwrap();
    let lay2 = s.cached_layout().unwrap().clone();
    let (_, in_rect2, _) = selected_drawing_rect(&lay2, inline_id).unwrap();
    assert!((in_rect2.width() - 50.0).abs() < 0.25);
    assert!((in_rect2.height() - 60.0).abs() < 0.25);
    assert_eq!(
        read_existing_drawing_crop(&s, inline_id),
        (25_000, 0, 25_000, 0)
    );

    // Single undo restores both size and crop from the CropLeft drag.
    s.execute_command(CommandRequest::new(
        CommandId::new("edit.undo").unwrap(),
        json!({}),
    ))
    .unwrap();
    let _ = s.ensure_layout().unwrap();
    let lay3 = s.cached_layout().unwrap().clone();
    let (_, in_rect3, _) = selected_drawing_rect(&lay3, inline_id).unwrap();
    assert!((in_rect3.width() - 75.0).abs() < 0.25);
    assert_eq!(read_existing_drawing_crop(&s, inline_id), (0, 0, 25_000, 0));

    // Outward uncrop on CropRight (+25pt) restores 100pt width and r = 0.
    assert!(
        commit_drawing_drag(
            &mut s,
            inline_id,
            DrawingHandleKind::CropRight,
            in_rect3,
            (25.0, 0.0)
        )
        .unwrap()
    );
    let _ = s.ensure_layout().unwrap();
    let lay4 = s.cached_layout().unwrap().clone();
    let (_, in_rect4, _) = selected_drawing_rect(&lay4, inline_id).unwrap();
    assert!((in_rect4.width() - 100.0).abs() < 0.25);
    assert_eq!(read_existing_drawing_crop(&s, inline_id), (0, 0, 0, 0));

    // Floating 100pt x 60pt drawing at (100pt, 120pt).
    let float_res = s
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "widthEmu": 1_270_000,
                "heightEmu": 762_000,
                "anchor": {
                    "mode": "square",
                    "relativeFromH": "page",
                    "offsetXEmu": 1_270_000,
                    "relativeFromV": "page",
                    "offsetYEmu": 1_524_000,
                }
            }),
        ))
        .unwrap();
    let float_id = NodeId(float_res.data["drawingId"].as_u64().unwrap());
    let _ = s.ensure_layout().unwrap();
    let lay_fl0 = s.cached_layout().unwrap().clone();
    let (_, fl_rect0, is_fl) = selected_drawing_rect(&lay_fl0, float_id).unwrap();
    assert!(is_fl);

    // CropLeft inward +25pt shrinks width to 75pt and shifts x0 right by 25pt, pinning x1.
    assert!(
        commit_drawing_drag(
            &mut s,
            float_id,
            DrawingHandleKind::CropLeft,
            fl_rect0,
            (25.0, 0.0)
        )
        .unwrap()
    );
    let _ = s.ensure_layout().unwrap();
    let lay_fl1 = s.cached_layout().unwrap().clone();
    let (_, fl_rect1, _) = selected_drawing_rect(&lay_fl1, float_id).unwrap();
    assert!((fl_rect1.width() - 75.0).abs() < 0.25);
    assert!((fl_rect1.height() - 60.0).abs() < 0.25);
    assert!((fl_rect1.x0 - (fl_rect0.x0 + 25.0)).abs() < 0.25);
    assert!((fl_rect1.x1 - fl_rect0.x1).abs() < 0.25);
    assert!((fl_rect1.y0 - fl_rect0.y0).abs() < 0.25);

    // Extreme inward drag clamps cleanly to MIN_DRAWING_EXTENT_PT (8pt).
    assert!(
        commit_drawing_drag(
            &mut s,
            float_id,
            DrawingHandleKind::CropLeft,
            fl_rect1,
            (500.0, 0.0)
        )
        .unwrap()
    );
    let _ = s.ensure_layout().unwrap();
    let lay_fl2 = s.cached_layout().unwrap().clone();
    let (_, fl_rect2, _) = selected_drawing_rect(&lay_fl2, float_id).unwrap();
    assert!((fl_rect2.width() - super::super::MIN_DRAWING_EXTENT_PT).abs() < 0.25);
    let (cl, _, cr, _) = read_existing_drawing_crop(&s, float_id);
    assert!(cl + cr < 100_000);
}

#[test]
fn ctrl_wheel_zoom_steps_by_5_percent_and_clamps_to_bounds() {
    assert!((super::super::compute_wheel_zoom(1.0, 1.0) - 1.05).abs() < 1e-6);
    assert!((super::super::compute_wheel_zoom(1.0, -1.0) - 0.95).abs() < 1e-6);
    assert!((super::super::compute_wheel_zoom(0.20, -1.0) - 0.20).abs() < 1e-6);
    assert!((super::super::compute_wheel_zoom(0.20, 1.0) - 0.25).abs() < 1e-6);
    assert!((super::super::compute_wheel_zoom(6.0, 1.0) - 6.0).abs() < 1e-6);
    assert!((super::super::compute_wheel_zoom(6.0, -1.0) - 5.95).abs() < 1e-6);
    assert!((super::super::compute_wheel_zoom(1.0, 0.0) - 1.0).abs() < 1e-6);
    assert!((super::super::compute_wheel_zoom(1.0, f32::NAN) - 1.0).abs() < 1e-6);
    assert!((super::super::compute_wheel_zoom(1.0, f32::INFINITY) - 1.0).abs() < 1e-6);
    assert!((super::super::compute_wheel_zoom(f64::NAN, 1.0) - 1.0).abs() < 1e-6);
}

#[test]
fn is_canvas_read_only_gates_viewer_modes_and_readonly_protection() {
    use rocx_contracts::DocumentViewMode;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(!super::super::is_canvas_read_only(&session));

    for editable in [
        DocumentViewMode::PrintLayout,
        DocumentViewMode::WebLayout,
        DocumentViewMode::Draft,
        DocumentViewMode::Outline,
    ] {
        session.set_view_mode(editable);
        assert!(!super::super::is_canvas_read_only(&session), "{editable:?}");
    }

    for viewer in [DocumentViewMode::ReadMode, DocumentViewMode::PrintPreview] {
        session.set_view_mode(viewer);
        assert!(super::super::is_canvas_read_only(&session), "{viewer:?}");
    }

    let mut ro_sess = EditorSession::new_blank(SessionConfig::default()).unwrap();
    ro_sess
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "readOnly", "enforced": true }),
        ))
        .unwrap();
    assert!(super::super::is_canvas_read_only(&ro_sess));

    let mut view_sess = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(!super::super::is_canvas_read_only(&view_sess));
    view_sess.set_viewing_mode(true);
    assert!(super::super::is_canvas_read_only(&view_sess));
    view_sess.set_viewing_mode(false);
    assert!(!super::super::is_canvas_read_only(&view_sess));
}

#[test]
fn snap_to_grid_quantizes_coordinates_and_honors_alt_override() {
    use super::super::{
        DrawingHandleKind, preview_drawing_drag_snapped, snap_drawing_drag_delta,
        snap_point_to_grid, snap_pt_to_grid,
    };

    assert_eq!(snap_pt_to_grid(10.0, 18.0, true, false), 18.0);
    assert_eq!(snap_pt_to_grid(8.0, 18.0, true, false), 0.0);
    assert_eq!(snap_pt_to_grid(0.0, 18.0, true, false), 0.0);
    assert_eq!(snap_pt_to_grid(-10.0, 18.0, true, false), -18.0);
    assert!(snap_pt_to_grid(f64::NAN, 18.0, true, false).is_nan());
    assert_eq!(snap_pt_to_grid(12.5, f64::NAN, true, false), 12.5);
    assert_eq!(snap_pt_to_grid(12.5, 0.0, true, false), 12.5);
    assert_eq!(snap_pt_to_grid(12.5, -9.0, true, false), 12.5);

    assert_eq!(snap_pt_to_grid(12.5, 18.0, false, false), 12.5);
    assert_eq!(snap_pt_to_grid(12.5, 18.0, true, true), 12.5);
    assert_eq!(
        snap_point_to_grid((11.0, 26.0), 18.0, true, false),
        (18.0, 18.0)
    );
    assert_eq!(
        snap_point_to_grid((11.0, 26.0), 18.0, true, true),
        (11.0, 26.0)
    );

    let initial = kurbo::Rect::new(72.0, 72.0, 180.0, 144.0);
    let snapped_move_delta = snap_drawing_drag_delta(
        initial,
        DrawingHandleKind::Anchor,
        (11.0, 25.0),
        true,
        18.0,
        true,
        false,
    );
    assert_eq!(snapped_move_delta, (18.0, 18.0));
    let preview_move = preview_drawing_drag_snapped(
        initial,
        DrawingHandleKind::Anchor,
        (11.0, 25.0),
        true,
        18.0,
        true,
        false,
    );
    assert_eq!(preview_move, kurbo::Rect::new(90.0, 90.0, 198.0, 162.0));

    let preview_alt = preview_drawing_drag_snapped(
        initial,
        DrawingHandleKind::BottomRight,
        (11.0, 25.0),
        true,
        18.0,
        true,
        true,
    );
    assert_eq!(preview_alt, kurbo::Rect::new(72.0, 72.0, 191.0, 169.0));
    let preview_inline = preview_drawing_drag_snapped(
        initial,
        DrawingHandleKind::BottomRight,
        (11.0, 25.0),
        false,
        18.0,
        true,
        false,
    );
    assert_eq!(preview_inline, kurbo::Rect::new(72.0, 72.0, 191.0, 169.0));
}

#[test]
fn image_crop_mode_supports_all_eight_handles_floating_anchors_and_single_undo() {
    assert_crop_mode_handle_positions();
    let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert_inline_vertical_crop_and_undo(&mut s);
    assert_floating_top_left_and_bottom_right_crop(&mut s);
    assert_floating_other_corners_preview_and_snap();
}

#[test]
fn floating_crop_preserves_anchor_relative_from_align_and_negative_offsets() {
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let res1 = s
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "widthEmu": 1_270_000,
                "heightEmu": 1_016_000,
                "anchor": {
                    "mode": "square",
                    "relativeFromH": "column",
                    "offsetXEmu": 381_000,
                    "relativeFromV": "paragraph",
                    "alignV": "top"
                }
            }),
        ))
        .unwrap();
    let did1 = NodeId(res1.data["drawingId"].as_u64().unwrap());
    let _ = s.ensure_layout().unwrap();
    let (_, r1, _) = selected_drawing_rect(s.cached_layout().unwrap(), did1).unwrap();

    // CropLeft inward +20pt: must preserve relativeFromH="column", relativeFromV="paragraph", and alignV="top".
    assert!(
        commit_drawing_drag(&mut s, did1, DrawingHandleKind::CropLeft, r1, (20.0, 0.0)).unwrap()
    );
    let (pos_h1, pos_v1) = read_anchor_position_xml(&s, did1);
    assert_eq!(pos_h1.0, "column");
    assert_eq!(pos_h1.1, None);
    assert_eq!(pos_h1.2, Some(381_000 + 254_000));
    assert_eq!(pos_v1.0, "paragraph");
    assert_eq!(pos_v1.1.as_deref(), Some("top"));
    assert_eq!(pos_v1.2, None);

    // Second drawing: relativeFromH="margin" with alignH="center", relativeFromV="line" with offsetYEmu=127_000.
    let res2 = s
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "widthEmu": 1_270_000,
                "heightEmu": 1_016_000,
                "anchor": {
                    "mode": "square",
                    "relativeFromH": "margin",
                    "alignH": "center",
                    "relativeFromV": "line",
                    "offsetYEmu": 127_000
                }
            }),
        ))
        .unwrap();
    let did2 = NodeId(res2.data["drawingId"].as_u64().unwrap());
    let _ = s.ensure_layout().unwrap();
    let (_, r2, _) = selected_drawing_rect(s.cached_layout().unwrap(), did2).unwrap();

    // CropTop inward +16pt: must preserve stationary horizontal alignH="center" / relativeFromH="margin" and vertical relativeFromV="line".
    assert!(
        commit_drawing_drag(&mut s, did2, DrawingHandleKind::CropTop, r2, (0.0, 16.0)).unwrap()
    );
    let (pos_h2, pos_v2) = read_anchor_position_xml(&s, did2);
    assert_eq!(pos_h2.0, "margin");
    assert_eq!(pos_h2.1.as_deref(), Some("center"));
    assert_eq!(pos_h2.2, None);
    assert_eq!(pos_v2.0, "line");
    assert_eq!(pos_v2.1, None);
    assert_eq!(pos_v2.2, Some(127_000 + 203_200));

    // Third drawing: negative page offsets must remain signed/negative without clamping to 0.
    let res3 = s
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "widthEmu": 1_270_000,
                "heightEmu": 1_016_000,
                "anchor": {
                    "mode": "square",
                    "relativeFromH": "page",
                    "offsetXEmu": -254_000,
                    "relativeFromV": "page",
                    "offsetYEmu": -190_500
                }
            }),
        ))
        .unwrap();
    let did3 = NodeId(res3.data["drawingId"].as_u64().unwrap());
    let _ = s.ensure_layout().unwrap();
    let (_, r3, _) = selected_drawing_rect(s.cached_layout().unwrap(), did3).unwrap();

    assert!(
        commit_drawing_drag(
            &mut s,
            did3,
            DrawingHandleKind::CropTopLeft,
            r3,
            (10.0, 8.0)
        )
        .unwrap()
    );
    let (pos_h3, pos_v3) = read_anchor_position_xml(&s, did3);
    assert_eq!(pos_h3.0, "page");
    assert_eq!(pos_h3.2, Some(-254_000 + 127_000));
    assert_eq!(pos_v3.0, "page");
    assert_eq!(pos_v3.2, Some(-190_500 + 101_600));
}
