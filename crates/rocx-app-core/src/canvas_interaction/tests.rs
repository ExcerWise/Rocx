use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::{CommandId, NodeId, ResourceLimits};
use rocx_store::{NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, ops::find_element_in_part};
use serde_json::json;

use super::{
    DrawingHandleKind, commit_drawing_drag, read_existing_drawing_crop, selected_drawing_rect,
};

fn session_with_crafted_src_rect(l: &str, t: &str, r: &str, b: &str) -> (EditorSession, NodeId) {
    let mut seed = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let img = seed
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
    let did = NodeId(img.data["drawingId"].as_u64().unwrap());
    seed.execute_command(CommandRequest::new(
        CommandId::new("image.crop").unwrap(),
        json!({
            "drawingId": did.0,
            "left": 1111,
            "top": 2222,
            "right": 3333,
            "bottom": 4444
        }),
    ))
    .unwrap();

    let seed_bytes = seed.package().to_bytes().unwrap();
    let raw_zip = rocx_store::read_zip_bounded(&seed_bytes, &ResourceLimits::DEFAULT).unwrap();
    let patched_entries: Vec<(String, Vec<u8>)> = raw_zip
        .entries
        .into_iter()
        .map(|entry| {
            if entry.raw_zip_name == "word/document.xml" {
                let xml = String::from_utf8(entry.bytes).unwrap();
                let replaced = xml
                    .replace(r#"l="1111""#, &format!(r#"l="{l}""#))
                    .replace(r#"t="2222""#, &format!(r#"t="{t}""#))
                    .replace(r#"r="3333""#, &format!(r#"r="{r}""#))
                    .replace(r#"b="4444""#, &format!(r#"b="{b}""#));
                assert_ne!(
                    replaced, xml,
                    "seed srcRect marker must exist in document.xml"
                );
                (entry.raw_zip_name, replaced.into_bytes())
            } else {
                (entry.raw_zip_name, entry.bytes)
            }
        })
        .collect();
    let borrowed: Vec<(String, &[u8])> = patched_entries
        .iter()
        .map(|(n, b)| (n.clone(), b.as_slice()))
        .collect();
    let patched_bytes = rocx_store::write_zip_deterministic(&borrowed).unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&patched_bytes, &ResourceLimits::DEFAULT).unwrap();
    let session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    fn first_drawing_id(el: &OoxmlElement) -> Option<NodeId> {
        if el.kind == NodeKind::Drawing {
            return Some(el.id);
        }
        el.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find_map(|ce| first_drawing_id(ce))
    }
    let main_part = session
        .package()
        .part(session.package().main_part_id())
        .unwrap();
    let parsed_did = first_drawing_id(&main_part.root).expect("drawing in patched doc");
    let _ = find_element_in_part(main_part, parsed_did).unwrap();
    (session, parsed_did)
}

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
        super::part_id_to_story_scope(s.package(), &main_id),
        Some(rocx_store::StoryScope::Body)
    );
    assert!(matches!(
        super::part_id_to_story_scope(
            s.package(),
            &rocx_contracts::PartId::new("word/footnotes.xml").unwrap()
        ),
        Some(rocx_store::StoryScope::NotesPart { .. })
    ));
    assert!(matches!(
        super::part_id_to_story_scope(
            s.package(),
            &rocx_contracts::PartId::new("word/endnotes.xml").unwrap()
        ),
        Some(rocx_store::StoryScope::NotesPart { .. })
    ));
    assert!(matches!(
        super::part_id_to_story_scope(
            s.package(),
            &rocx_contracts::PartId::new("word/header1.xml").unwrap()
        ),
        Some(rocx_store::StoryScope::HeaderFooter { .. })
    ));
    assert_eq!(
        super::part_id_to_story_scope(
            s.package(),
            &rocx_contracts::PartId::new("word/custom99.xml").unwrap()
        ),
        None
    );

    assert_eq!(
        super::resolve_safe_click_link("  https://example.org/x  "),
        Some(super::SafeClickLink::ExternalUrl(
            "https://example.org/x".to_owned()
        ))
    );
    assert_eq!(
        super::resolve_safe_click_link("http://example.org"),
        Some(super::SafeClickLink::ExternalUrl(
            "http://example.org".to_owned()
        ))
    );
    assert_eq!(
        super::resolve_safe_click_link("mailto:dev@example.org"),
        Some(super::SafeClickLink::ExternalUrl(
            "mailto:dev@example.org".to_owned()
        ))
    );
    assert_eq!(
        super::resolve_safe_click_link("#Sec1"),
        Some(super::SafeClickLink::InternalBookmark("Sec1".to_owned()))
    );
    for bad in [
        "",
        "#",
        "#bad\nanchor",
        "javascript:alert(1)",
        "file:///etc/passwd",
        "ftp://host/x",
    ] {
        assert_eq!(super::resolve_safe_click_link(bad), None);
    }

    let rect = kurbo::Rect::new(100.0, 100.0, 200.0, 160.0);
    let handles = super::drawing_handle_positions(rect, true, 1.0);
    assert_eq!(handles.len(), 12);
    let narrow_handles =
        super::drawing_handle_positions(kurbo::Rect::new(0.0, 0.0, 20.0, 20.0), false, 0.1);
    assert_eq!(narrow_handles.len(), 9);
    assert_eq!(
        super::hit_test_drawing_handle(rect, true, (100.0, 100.0), 1.0),
        Some(DrawingHandleKind::TopLeft)
    );
    assert_eq!(
        super::hit_test_drawing_handle(rect, true, (0.0, 0.0), 1.0),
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
        let preview = super::preview_drawing_drag(rect, kind, (15.0, -10.0));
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

    assert!(super::hit_test_and_select_at_page_point(
        &mut s,
        0,
        (x_start, y_mid),
        false
    ));
    assert!(super::hit_test_and_select_at_page_point(
        &mut s,
        0,
        (x_start + 18.0, y_mid),
        true
    ));
    let anchor = s.selection().anchor();
    assert!(super::extend_selection_during_drag(
        &mut s,
        &anchor,
        0,
        (x_start + 30.0, y_mid)
    ));
    assert!(super::select_word_at_page_point(
        &mut s,
        0,
        (x_start + 3.0, y_mid)
    ));
    assert!(!s.selection().is_caret_collapsed());
    assert!(super::select_paragraph_at_page_point(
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
    let snap_spell = super::build_context_menu_snapshot(&mut s);
    assert!(snap_spell.can_undo);
    assert!(snap_spell.can_add_comment);

    let _ = super::click_link_at_page_point(&mut s, 0, (x_link, y_mid));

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
    let hit = super::hit_test_drawing_at_page_point(&lay_img, 0, center).expect("drawing hit");
    assert!(super::select_drawing_at_hit(&mut s, &hit));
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
    let snap_draw = super::build_context_menu_snapshot(&mut s);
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
    assert!((fl_rect2.width() - super::MIN_DRAWING_EXTENT_PT).abs() < 0.25);
    let (cl, _, cr, _) = read_existing_drawing_crop(&s, float_id);
    assert!(cl + cr < 100_000);
}

#[test]
fn ctrl_wheel_zoom_steps_by_5_percent_and_clamps_to_bounds() {
    assert!((super::compute_wheel_zoom(1.0, 1.0) - 1.05).abs() < 1e-6);
    assert!((super::compute_wheel_zoom(1.0, -1.0) - 0.95).abs() < 1e-6);
    assert!((super::compute_wheel_zoom(0.20, -1.0) - 0.20).abs() < 1e-6);
    assert!((super::compute_wheel_zoom(0.20, 1.0) - 0.25).abs() < 1e-6);
    assert!((super::compute_wheel_zoom(6.0, 1.0) - 6.0).abs() < 1e-6);
    assert!((super::compute_wheel_zoom(6.0, -1.0) - 5.95).abs() < 1e-6);
    assert!((super::compute_wheel_zoom(1.0, 0.0) - 1.0).abs() < 1e-6);
    assert!((super::compute_wheel_zoom(1.0, f32::NAN) - 1.0).abs() < 1e-6);
    assert!((super::compute_wheel_zoom(1.0, f32::INFINITY) - 1.0).abs() < 1e-6);
    assert!((super::compute_wheel_zoom(f64::NAN, 1.0) - 1.0).abs() < 1e-6);
}

#[test]
fn is_canvas_read_only_gates_viewer_modes_and_readonly_protection() {
    use rocx_contracts::DocumentViewMode;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(!super::is_canvas_read_only(&session));

    for editable in [
        DocumentViewMode::PrintLayout,
        DocumentViewMode::WebLayout,
        DocumentViewMode::Draft,
        DocumentViewMode::Outline,
    ] {
        session.set_view_mode(editable);
        assert!(!super::is_canvas_read_only(&session), "{editable:?}");
    }

    for viewer in [DocumentViewMode::ReadMode, DocumentViewMode::PrintPreview] {
        session.set_view_mode(viewer);
        assert!(super::is_canvas_read_only(&session), "{viewer:?}");
    }

    let mut ro_sess = EditorSession::new_blank(SessionConfig::default()).unwrap();
    ro_sess
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "readOnly", "enforced": true }),
        ))
        .unwrap();
    assert!(super::is_canvas_read_only(&ro_sess));

    let mut view_sess = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(!super::is_canvas_read_only(&view_sess));
    view_sess.set_viewing_mode(true);
    assert!(super::is_canvas_read_only(&view_sess));
    view_sess.set_viewing_mode(false);
    assert!(!super::is_canvas_read_only(&view_sess));
}

#[test]
fn snap_to_grid_quantizes_coordinates_and_honors_alt_override() {
    use super::{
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

fn insert_test_image(
    session: &mut EditorSession,
    w_emu: i64,
    h_emu: i64,
    floating: Option<(i64, i64)>,
) -> NodeId {
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let mut params = json!({
        "bytesBase64": png_b64,
        "contentType": "image/png",
        "widthEmu": w_emu,
        "heightEmu": h_emu,
    });
    if let Some((ox, oy)) = floating {
        params["anchor"] = json!({
            "mode": "square",
            "relativeFromH": "page",
            "offsetXEmu": ox,
            "relativeFromV": "page",
            "offsetYEmu": oy,
        });
    }
    let res = session
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            params,
        ))
        .unwrap();
    NodeId(res.data["drawingId"].as_u64().unwrap())
}

fn assert_crop_mode_handle_positions() {
    let rect = kurbo::Rect::new(100.0, 100.0, 200.0, 160.0);
    let normal_handles = super::drawing_handle_positions_for_mode(rect, true, 1.0, false);
    assert_eq!(
        normal_handles,
        super::drawing_handle_positions(rect, true, 1.0)
    );
    assert!(
        normal_handles
            .iter()
            .any(|(k, _)| *k == DrawingHandleKind::Rotate)
    );
    assert!(
        normal_handles
            .iter()
            .any(|(k, _)| *k == DrawingHandleKind::Anchor)
    );
    assert!(
        normal_handles
            .iter()
            .any(|(k, _)| *k == DrawingHandleKind::TopLeft)
    );

    let crop_handles = super::drawing_handle_positions_for_mode(rect, true, 1.0, true);
    assert_eq!(crop_handles.len(), 8);
    for kind in [
        DrawingHandleKind::CropTopLeft,
        DrawingHandleKind::CropTop,
        DrawingHandleKind::CropTopRight,
        DrawingHandleKind::CropRight,
        DrawingHandleKind::CropBottomRight,
        DrawingHandleKind::CropBottom,
        DrawingHandleKind::CropBottomLeft,
        DrawingHandleKind::CropLeft,
    ] {
        let pos = crop_handles
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, p)| *p)
            .expect("crop handle present");
        assert_eq!(
            super::hit_test_drawing_handle_for_mode(rect, true, pos, 1.0, true),
            Some(kind)
        );
        let _ = kind.cursor_kind();
    }
    assert!(!crop_handles.iter().any(|(k, _)| matches!(
        k,
        DrawingHandleKind::TopLeft
            | DrawingHandleKind::BottomRight
            | DrawingHandleKind::Rotate
            | DrawingHandleKind::Anchor
    )));
}

fn assert_inline_vertical_crop_and_undo(s: &mut EditorSession) {
    let inline_id = insert_test_image(s, 1_270_000, 1_016_000, None);
    let _ = s.ensure_layout().unwrap();
    let (_, in_rect0, is_float0) =
        selected_drawing_rect(s.cached_layout().unwrap(), inline_id).unwrap();
    assert!(!is_float0);

    assert!(
        commit_drawing_drag(
            s,
            inline_id,
            DrawingHandleKind::CropTop,
            in_rect0,
            (0.0, 20.0)
        )
        .unwrap()
    );
    let _ = s.ensure_layout().unwrap();
    let (_, in_rect1, _) = selected_drawing_rect(s.cached_layout().unwrap(), inline_id).unwrap();
    assert!((in_rect1.width() - 100.0).abs() < 0.25);
    assert!((in_rect1.height() - 60.0).abs() < 0.25);
    assert_eq!(read_existing_drawing_crop(s, inline_id), (0, 25_000, 0, 0));

    assert!(
        commit_drawing_drag(
            s,
            inline_id,
            DrawingHandleKind::CropBottom,
            in_rect1,
            (0.0, -15.0)
        )
        .unwrap()
    );
    let _ = s.ensure_layout().unwrap();
    let (_, in_rect2, _) = selected_drawing_rect(s.cached_layout().unwrap(), inline_id).unwrap();
    assert!((in_rect2.width() - 100.0).abs() < 0.25);
    assert!((in_rect2.height() - 45.0).abs() < 0.25);
    assert_eq!(
        read_existing_drawing_crop(s, inline_id),
        (0, 25_000, 0, 18_750)
    );

    s.execute_command(CommandRequest::new(
        CommandId::new("edit.undo").unwrap(),
        json!({}),
    ))
    .unwrap();
    let _ = s.ensure_layout().unwrap();
    let (_, in_undo, _) = selected_drawing_rect(s.cached_layout().unwrap(), inline_id).unwrap();
    assert!((in_undo.height() - 60.0).abs() < 0.25);
    assert_eq!(read_existing_drawing_crop(s, inline_id), (0, 25_000, 0, 0));

    s.execute_command(CommandRequest::new(
        CommandId::new("edit.redo").unwrap(),
        json!({}),
    ))
    .unwrap();
    let _ = s.ensure_layout().unwrap();
    let (_, in_redo, _) = selected_drawing_rect(s.cached_layout().unwrap(), inline_id).unwrap();
    assert!((in_redo.height() - 45.0).abs() < 0.25);
    assert_eq!(
        read_existing_drawing_crop(s, inline_id),
        (0, 25_000, 0, 18_750)
    );
}

fn assert_floating_top_left_and_bottom_right_crop(s: &mut EditorSession) {
    let float_id = insert_test_image(s, 1_270_000, 1_016_000, Some((1_270_000, 1_270_000)));
    let _ = s.ensure_layout().unwrap();
    let (_, fl_rect0, is_fl) = selected_drawing_rect(s.cached_layout().unwrap(), float_id).unwrap();
    assert!(is_fl);

    assert!(
        commit_drawing_drag(
            s,
            float_id,
            DrawingHandleKind::CropTopLeft,
            fl_rect0,
            (20.0, 16.0)
        )
        .unwrap()
    );
    let _ = s.ensure_layout().unwrap();
    let (_, fl_rect1, _) = selected_drawing_rect(s.cached_layout().unwrap(), float_id).unwrap();
    assert!((fl_rect1.width() - 80.0).abs() < 0.25);
    assert!((fl_rect1.height() - 64.0).abs() < 0.25);
    assert!((fl_rect1.x0 - (fl_rect0.x0 + 20.0)).abs() < 0.25);
    assert!((fl_rect1.y0 - (fl_rect0.y0 + 16.0)).abs() < 0.25);
    assert!((fl_rect1.x1 - fl_rect0.x1).abs() < 0.25);
    assert!((fl_rect1.y1 - fl_rect0.y1).abs() < 0.25);
    assert_eq!(
        read_existing_drawing_crop(s, float_id),
        (20_000, 20_000, 0, 0)
    );

    assert!(
        commit_drawing_drag(
            s,
            float_id,
            DrawingHandleKind::CropBottomRight,
            fl_rect1,
            (-16.0, -16.0)
        )
        .unwrap()
    );
    let _ = s.ensure_layout().unwrap();
    let (_, fl_rect2, _) = selected_drawing_rect(s.cached_layout().unwrap(), float_id).unwrap();
    assert!((fl_rect2.width() - 64.0).abs() < 0.25);
    assert!((fl_rect2.height() - 48.0).abs() < 0.25);
    assert!((fl_rect2.x0 - fl_rect1.x0).abs() < 0.25);
    assert!((fl_rect2.y0 - fl_rect1.y0).abs() < 0.25);
    assert_eq!(
        read_existing_drawing_crop(s, float_id),
        (20_000, 20_000, 16_000, 20_000)
    );

    s.execute_command(CommandRequest::new(
        CommandId::new("edit.undo").unwrap(),
        json!({}),
    ))
    .unwrap();
    let _ = s.ensure_layout().unwrap();
    let (_, fl_undo, _) = selected_drawing_rect(s.cached_layout().unwrap(), float_id).unwrap();
    assert!((fl_undo.width() - 80.0).abs() < 0.25);
    assert!((fl_undo.height() - 64.0).abs() < 0.25);
    assert_eq!(
        read_existing_drawing_crop(s, float_id),
        (20_000, 20_000, 0, 0)
    );

    assert!(
        commit_drawing_drag(
            s,
            float_id,
            DrawingHandleKind::CropBottomRight,
            fl_undo,
            (-500.0, -500.0)
        )
        .unwrap()
    );
    let _ = s.ensure_layout().unwrap();
    let (_, fl_ext, _) = selected_drawing_rect(s.cached_layout().unwrap(), float_id).unwrap();
    assert!((fl_ext.width() - super::MIN_DRAWING_EXTENT_PT).abs() < 0.25);
    assert!((fl_ext.height() - super::MIN_DRAWING_EXTENT_PT).abs() < 0.25);
    let (cl, ct, cr, cb) = read_existing_drawing_crop(s, float_id);
    assert!(cl + cr < 100_000);
    assert!(ct + cb < 100_000);
}

fn assert_floating_other_corners_preview_and_snap() {
    let mut s2 = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let f2_id = insert_test_image(&mut s2, 1_270_000, 1_016_000, Some((1_270_000, 1_270_000)));
    let _ = s2.ensure_layout().unwrap();
    let (_, r2_0, _) = selected_drawing_rect(s2.cached_layout().unwrap(), f2_id).unwrap();

    assert!(
        commit_drawing_drag(
            &mut s2,
            f2_id,
            DrawingHandleKind::CropTopRight,
            r2_0,
            (-20.0, 16.0)
        )
        .unwrap()
    );
    let _ = s2.ensure_layout().unwrap();
    let (_, r2_1, _) = selected_drawing_rect(s2.cached_layout().unwrap(), f2_id).unwrap();
    assert!((r2_1.x0 - r2_0.x0).abs() < 0.25);
    assert!((r2_1.y1 - r2_0.y1).abs() < 0.25);
    assert!((r2_1.width() - 80.0).abs() < 0.25);
    assert!((r2_1.height() - 64.0).abs() < 0.25);

    assert!(
        commit_drawing_drag(
            &mut s2,
            f2_id,
            DrawingHandleKind::CropBottomLeft,
            r2_1,
            (20.0, -16.0)
        )
        .unwrap()
    );
    let _ = s2.ensure_layout().unwrap();
    let (_, r2_2, _) = selected_drawing_rect(s2.cached_layout().unwrap(), f2_id).unwrap();
    assert!((r2_2.x1 - r2_1.x1).abs() < 0.25);
    assert!((r2_2.y0 - r2_1.y0).abs() < 0.25);
    assert!((r2_2.width() - 60.0).abs() < 0.25);
    assert!((r2_2.height() - 48.0).abs() < 0.25);

    let crop_frac = super::selected_drawing_crop_fraction(&s2, f2_id);
    let uncropped = super::expanded_uncropped_drawing_rect(r2_2, crop_frac);
    assert!((uncropped.x0 - r2_0.x0).abs() < 0.5);
    assert!((uncropped.y0 - r2_0.y0).abs() < 0.5);
    assert!((uncropped.x1 - r2_0.x1).abs() < 0.5);
    assert!((uncropped.y1 - r2_0.y1).abs() < 0.5);
    let clamped_out = super::preview_crop_drag(
        r2_2,
        DrawingHandleKind::CropTopLeft,
        (-200.0, -200.0),
        crop_frac,
    );
    assert!((clamped_out.x0 - uncropped.x0).abs() < 0.5);
    assert!((clamped_out.y0 - uncropped.y0).abs() < 0.5);

    let snapped = super::snap_drawing_drag_delta(
        r2_0,
        DrawingHandleKind::CropTopLeft,
        (11.0, 25.0),
        true,
        18.0,
        true,
        false,
    );
    assert_eq!(snapped, (8.0, 26.0));
    let unsnapped = super::snap_drawing_drag_delta(
        r2_0,
        DrawingHandleKind::CropTopLeft,
        (11.0, 25.0),
        true,
        18.0,
        true,
        true,
    );
    assert_eq!(unsnapped, (11.0, 25.0));

    // Non-multiple margin origin (54, 54) with 20pt grid spacing snaps to 54 + k * 20.
    let margin_snapped = super::snap_drawing_drag_delta_with_origin(
        kurbo::Rect::new(60.0, 60.0, 120.0, 100.0),
        DrawingHandleKind::Anchor,
        (18.0, 32.0),
        true,
        super::DrawingSnapGrid {
            origin_pt: (54.0, 54.0),
            spacing_pt: 20.0,
            enabled: true,
            alt_bypass: false,
        },
    );
    assert_eq!(
        (60.0 + margin_snapped.0, 60.0 + margin_snapped.1),
        (74.0, 94.0)
    );
    assert!(
        commit_drawing_drag(
            &mut s2,
            f2_id,
            DrawingHandleKind::CropTopLeft,
            r2_2,
            (f64::NAN, f64::INFINITY)
        )
        .is_ok()
    );
}

#[test]
fn image_crop_mode_supports_all_eight_handles_floating_anchors_and_single_undo() {
    assert_crop_mode_handle_positions();
    let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert_inline_vertical_crop_and_undo(&mut s);
    assert_floating_top_left_and_bottom_right_crop(&mut s);
    assert_floating_other_corners_preview_and_snap();
}

fn element_text(el: &OoxmlElement) -> String {
    el.children
        .iter()
        .filter_map(|n| match n {
            OoxmlNode::Text(t) => Some(t.value.as_ref()),
            _ => None,
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

type AnchorAxisTuple = (String, Option<String>, Option<i64>);

fn read_anchor_position_xml(
    session: &EditorSession,
    drawing_id: NodeId,
) -> (AnchorAxisTuple, AnchorAxisTuple) {
    let drawing = super::find_drawing_element(session, drawing_id).expect("drawing element");
    let anchor = drawing
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.local_name.as_ref() == "anchor")
        .expect("anchor element");
    let parse_axis = |axis: &str| {
        let el = anchor
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.local_name.as_ref() == axis)
            .expect("position axis");
        let rel = el
            .attr(&super::XmlNamespace::None, "relativeFrom")
            .unwrap_or_default()
            .to_owned();
        let align = el
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.local_name.as_ref() == "align")
            .map(|c| element_text(c));
        let offset = el
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.local_name.as_ref() == "posOffset")
            .and_then(|c| element_text(c).parse::<i64>().ok());
        (rel, align, offset)
    };
    (parse_axis("positionH"), parse_axis("positionV"))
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

#[test]
fn header_footer_canvas_pills_hit_test_and_double_click_toggle_story() {
    use super::{
        HeaderFooterPillAction, compute_header_footer_pill_rects,
        handle_header_footer_double_click, hit_test_header_footer_pill,
    };
    use rocx_commands::{EditorSession, SessionConfig};
    use rocx_store::{HeaderFooterKind, HeaderFooterType, StoryScope, read_section_hf_state};

    let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    s.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": "Body Line" }),
    ))
    .unwrap();
    let layout = s.ensure_layout().unwrap().clone();
    let page = &layout.pages[0];
    let summary = read_section_hf_state(s.package(), page.section_index);

    let overlay = compute_header_footer_pill_rects(page, s.selection().story(), &summary);
    let hdr_pill = overlay.header_pill.as_ref().expect("header pill");
    let ftr_pill = overlay.footer_pill.as_ref().expect("footer pill");
    assert!(hdr_pill.label.contains("Header"));
    assert!(hdr_pill.label.contains("Section 1"));
    assert!(ftr_pill.label.contains("Footer"));

    let hdr_center = (
        (hdr_pill.primary_rect_pt.x0 + hdr_pill.primary_rect_pt.x1) * 0.5,
        (hdr_pill.primary_rect_pt.y0 + hdr_pill.primary_rect_pt.y1) * 0.5,
    );
    assert_eq!(
        hit_test_header_footer_pill(&overlay, hdr_center),
        Some(HeaderFooterPillAction::EnterOrCreate {
            kind: HeaderFooterKind::Header,
            hf_type: HeaderFooterType::Default,
            section_index: 0,
        })
    );

    // Double-click top page margin enters/creates Header story.
    let top_margin_pt = (page.content_rect.x0 + 10.0, page.content_rect.y0 * 0.5);
    assert!(handle_header_footer_double_click(&mut s, 0, top_margin_pt));
    assert!(matches!(
        s.selection().story(),
        StoryScope::HeaderFooter { .. }
    ));

    // While editing Header, pill hit test exposes Close action.
    let layout_hf = s.ensure_layout().unwrap().clone();
    let page_hf = &layout_hf.pages[0];
    let summary_hf = read_section_hf_state(s.package(), page_hf.section_index);
    let overlay_hf = compute_header_footer_pill_rects(page_hf, s.selection().story(), &summary_hf);
    assert!(overlay_hf.in_header_footer);
    let active_hdr = overlay_hf.header_pill.as_ref().expect("active header pill");
    let close_rect = active_hdr
        .secondary_rect_pt
        .unwrap_or(active_hdr.primary_rect_pt);
    let close_center = (
        (close_rect.x0 + close_rect.x1) * 0.5,
        (close_rect.y0 + close_rect.y1) * 0.5,
    );
    assert_eq!(
        hit_test_header_footer_pill(&overlay_hf, close_center),
        Some(HeaderFooterPillAction::Close)
    );

    // Double-click body region while editing Header closes back to StoryScope::Body.
    let body_pt = (
        page_hf.content_rect.x0 + 10.0,
        (page_hf.content_rect.y0 + page_hf.content_rect.y1) * 0.5,
    );
    assert!(handle_header_footer_double_click(&mut s, 0, body_pt));
    assert_eq!(s.selection().story(), &StoryScope::Body);

    // Verify Remove hit target when section owns its own header part.
    let layout_after = s.ensure_layout().unwrap().clone();
    let page_after = &layout_after.pages[0];
    let summary_after = read_section_hf_state(s.package(), 0);
    let overlay_after =
        compute_header_footer_pill_rects(page_after, s.selection().story(), &summary_after);
    let rem_rect = overlay_after
        .header_pill
        .as_ref()
        .and_then(|p| p.remove_rect_pt)
        .expect("remove hit rect when header part exists");
    let rem_center = (
        (rem_rect.x0 + rem_rect.x1) * 0.5,
        (rem_rect.y0 + rem_rect.y1) * 0.5,
    );
    assert_eq!(
        hit_test_header_footer_pill(&overlay_after, rem_center),
        Some(HeaderFooterPillAction::Remove {
            kind: HeaderFooterKind::Header,
            hf_type: HeaderFooterType::Default,
            section_index: 0,
        })
    );

    // WebLayout / PrintPreview never trigger margin double-click toggle.
    rocx_commands::execute_slot(&mut s, "view.webLayout", None).unwrap();
    assert!(!handle_header_footer_double_click(&mut s, 0, top_margin_pt));
}

#[test]
fn shape_handles_and_drag_commit_reuse_resize_rotate_and_anchor_without_crop() {
    let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let out = s
        .execute_command(CommandRequest::new(
            CommandId::new("insert.shape").unwrap(),
            json!({
                "preset": "roundRect",
                "widthEmu": 1_828_800,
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
        .expect("insert floating shape");
    let shape_id = NodeId(out.data["drawingId"].as_u64().unwrap());
    let layout = s.ensure_layout().unwrap().clone();
    let (page_idx, rect, is_floating) =
        selected_drawing_rect(&layout, shape_id).expect("shape rect");
    assert_eq!(page_idx, 0);
    assert!(is_floating);

    let handles = super::drawing_handle_positions_for_drawing(rect, is_floating, 1.0, false, true);
    assert_eq!(handles.len(), 10);
    assert!(!handles.iter().any(|(k, _)| k.is_crop_handle()));
    assert!(handles.iter().any(|(k, _)| *k == DrawingHandleKind::Rotate));
    assert!(handles.iter().any(|(k, _)| *k == DrawingHandleKind::Anchor));

    let hit = super::hit_test_drawing_at_page_point(
        &layout,
        0,
        ((rect.x0 + rect.x1) * 0.5, (rect.y0 + rect.y1) * 0.5),
    )
    .expect("hit shape");
    assert_eq!(hit.drawing_id, shape_id);

    assert!(
        commit_drawing_drag(
            &mut s,
            shape_id,
            DrawingHandleKind::BottomRight,
            rect,
            (24.0, 12.0)
        )
        .unwrap()
    );
    assert!(
        commit_drawing_drag(
            &mut s,
            shape_id,
            DrawingHandleKind::Rotate,
            rect,
            (30.0, 0.0)
        )
        .unwrap()
    );
    assert!(
        commit_drawing_drag(
            &mut s,
            shape_id,
            DrawingHandleKind::Anchor,
            rect,
            (18.0, 24.0)
        )
        .unwrap()
    );
}

#[test]
fn hit_test_equation_at_page_point_identifies_clicked_equation() {
    use rocx_layout::{BlockBox, InlineSpacerKind};

    let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let ins = s
        .execute_command(CommandRequest::new(
            CommandId::new("insert.equation").unwrap(),
            json!({ "latex": r"\frac{a}{b} + \sqrt{x}", "display": true }),
        ))
        .expect("insert display equation");
    let eq_id = NodeId(ins.data["equationId"].as_u64().unwrap());
    let layout = s.ensure_layout().unwrap().clone();
    let page = &layout.pages[0];
    let mut eq_rect = None;
    for col in page.columns.iter() {
        for block in col.blocks.iter() {
            if let BlockBox::Paragraph(p) = block {
                for line in p.lines.iter() {
                    for sp in line.spacers.iter() {
                        if let InlineSpacerKind::Equation(Some(mb)) = &sp.kind {
                            eq_rect = Some(mb.rect);
                        }
                    }
                }
            }
        }
    }
    let rect = eq_rect.expect("laid out equation rect");
    let center = ((rect.x0 + rect.x1) * 0.5, (rect.y0 + rect.y1) * 0.5);
    let hit =
        super::hit_test_equation_at_page_point(&layout, 0, center).expect("hit equation at center");
    assert_eq!(hit.equation_id, eq_id);
    assert!(super::hit_test_equation_at_page_point(&layout, 0, (1.0, 1.0)).is_none());
}

#[test]
fn embedded_object_counts_as_one_utf16_unit_in_hyperlink_and_revision_walks() {
    let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    s.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": "ABCD" }),
    ))
    .unwrap();
    let ordered = s.ordered_selection();
    let part_id = ordered.start.part_id.clone();
    let para1_id = ordered.start.paragraph_id;
    let story = s.selection().story().clone();

    s.execute_command(CommandRequest::new(
        CommandId::new("insert.oleObject").unwrap(),
        json!({
            "filename": "memo.pdf",
            "bytesBase64": "JVBERi0xLjQK",
            "paragraphId": para1_id.0,
            "offset": 2,
        }),
    ))
    .unwrap();

    // Paragraph 1 now has "AB" (0..2) + <w:object> (2..3) + "CD" (3..5). Wrap "CD" in hyperlink.
    s.set_selection(
        rocx_commands::DocumentSelection::new(
            story.clone(),
            rocx_layout::CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: para1_id,
                utf16_offset: 3,
            },
            rocx_layout::CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: para1_id,
                utf16_offset: 5,
            },
        )
        .unwrap(),
    )
    .unwrap();
    s.execute_command(CommandRequest::new(
        CommandId::new("insert.hyperlink").unwrap(),
        json!({ "url": "https://example.com" }),
    ))
    .unwrap();

    let part = s.package().part(&part_id).unwrap();
    let para1 = rocx_store::ops::find_element_in_part(part, para1_id).unwrap();
    assert!(
        super::find_hyperlink_in_element_for_test(para1, 1).is_none(),
        "offset before <w:object> must not hit hyperlink"
    );
    assert!(
        super::find_hyperlink_in_element_for_test(para1, 4).is_some(),
        "offset 4 inside \"CD\" after <w:object> must hit hyperlink without UTF-16 drift"
    );

    // Verify tracked <w:ins> after <w:object> resolves without UTF-16 drift.
    let mut s2 = EditorSession::new_blank(SessionConfig::default()).unwrap();
    s2.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": "AB" }),
    ))
    .unwrap();
    let o2 = s2.ordered_selection();
    let part2_id = o2.start.part_id.clone();
    let para2_id = o2.start.paragraph_id;
    let story2 = s2.selection().story().clone();
    s2.execute_command(CommandRequest::new(
        CommandId::new("insert.oleObject").unwrap(),
        json!({
            "filename": "memo2.pdf",
            "bytesBase64": "JVBERi0xLjQK",
            "paragraphId": para2_id.0,
            "offset": 2,
        }),
    ))
    .unwrap();
    s2.execute_command(CommandRequest::new(
        CommandId::new("review.toggleTrackChanges").unwrap(),
        json!({ "enabled": true }),
    ))
    .unwrap();
    s2.set_selection(rocx_commands::DocumentSelection::collapsed(
        story2.clone(),
        rocx_layout::CaretPosition {
            part_id: part2_id.clone(),
            paragraph_id: para2_id,
            utf16_offset: 3,
        },
    ))
    .unwrap();
    s2.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": "XY" }),
    ))
    .unwrap();

    s2.set_selection(rocx_commands::DocumentSelection::collapsed(
        story2.clone(),
        rocx_layout::CaretPosition {
            part_id: part2_id.clone(),
            paragraph_id: para2_id,
            utf16_offset: 1,
        },
    ))
    .unwrap();
    assert!(super::active_revision_node_at_selection(&s2).is_none());

    s2.set_selection(rocx_commands::DocumentSelection::collapsed(
        story2,
        rocx_layout::CaretPosition {
            part_id: part2_id,
            paragraph_id: para2_id,
            utf16_offset: 3,
        },
    ))
    .unwrap();
    assert!(
        super::active_revision_node_at_selection(&s2).is_some(),
        "offset 3 after <w:object> must resolve tracked <w:ins>"
    );
}

#[test]
fn canvas_form_click_protection_combobox_date_and_tab_edge_cases() {
    use rocx_store::{
        DocumentProtectionEdit, LifecycleOp, TransactionOptions, list_document_content_controls,
    };

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let part_id = session.package().main_part_id().clone();

    // Tab outside any SDT in normal doc returns Ok(false) so edit.insertTab proceeds.
    assert!(!super::try_handle_form_tab_key(&mut session, true).unwrap());

    // Insert checkbox (contentLocked), comboBox (unlocked), and date (sdtLocked) + plain inline SDT.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({
                "kind": "checkbox",
                "alias": "LockedBox",
                "lock": "contentLocked",
                "tabIndex": 1,
                "inline": false
            }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({
                "kind": "comboBox",
                "alias": "TitleCombo",
                "tabIndex": 2,
                "items": [{ "displayText": "Dr.", "value": "Dr." }],
                "inline": false
            }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({
                "kind": "date",
                "alias": "SignedOn",
                "format": "MMMM d, yyyy",
                "lock": "sdtLocked",
                "tabIndex": 3,
                "inline": false
            }),
        ))
        .unwrap();

    // Insert inline plainText SDT in first paragraph with text "Hello" -> wrap [0..5).
    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 0,
            },
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Hello" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({
                "kind": "plainText",
                "alias": "InlineName",
                "anchorId": p0.0,
                "start": 0,
                "end": 5,
                "tabIndex": 4,
                "inline": true
            }),
        ))
        .unwrap();

    let controls = list_document_content_controls(session.package());
    let locked_chk = controls[0].sdt_id;
    let combo_id = controls[1].sdt_id;
    let date_id = controls[2].sdt_id;
    let inline_id = controls[3].sdt_id;

    // ContentLocked checkbox click is blocked and does not toggle.
    let layout = session.ensure_layout().unwrap().clone();
    let (p_chk, pt_chk) = super::sdt_control_center_on_page(&layout, locked_chk).unwrap();
    let blocked = super::apply_canvas_form_click(&mut session, p_chk, pt_chk);
    assert!(matches!(
        blocked,
        Some(super::CanvasFormClickOutcome::Blocked {
            reason_key: "disabledReason.contentLocked",
            ..
        })
    ));

    // Enforce Forms protection: checkbox/combo/date interactions still work for unlocked/sdtLocked controls!
    session
        .store_mut()
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::Forms,
                enforced: true,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .unwrap();

    // In Forms protection, clicking comboBox opens picker and accepts custom value.
    let layout2 = session.ensure_layout().unwrap().clone();
    let (p_cmb, pt_cmb) = super::sdt_control_center_on_page(&layout2, combo_id).unwrap();
    let Some(super::CanvasFormClickOutcome::OpenPicker(picker)) =
        super::apply_canvas_form_click(&mut session, p_cmb, pt_cmb)
    else {
        panic!("expected ComboBox picker under Forms protection");
    };
    super::apply_inline_form_picker_choice(&mut session, &picker, "Prof.").unwrap();
    assert_eq!(
        list_document_content_controls(session.package())[1].current_value,
        "Prof."
    );

    // Date picker validates ISO format and applies MMMM d, yyyy formatting.
    let layout3 = session.ensure_layout().unwrap().clone();
    let (p_dt, pt_dt) = super::sdt_control_center_on_page(&layout3, date_id).unwrap();
    let Some(super::CanvasFormClickOutcome::OpenPicker(dt_picker)) =
        super::apply_canvas_form_click(&mut session, p_dt, pt_dt)
    else {
        panic!("expected Date picker");
    };
    assert!(super::apply_inline_form_picker_date(&mut session, &dt_picker, "not-a-date").is_err());
    super::apply_inline_form_picker_date(&mut session, &dt_picker, "2026-11-27").unwrap();
    let updated_dt = &list_document_content_controls(session.package())[2];
    assert_eq!(updated_dt.current_value, "November 27, 2026");
    assert_eq!(updated_dt.full_date.as_deref(), Some("2026-11-27"));

    // Caret inside inline SDT without selected_sdt detects active_sdt_for_session & navigates on Tab.
    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 2,
            },
        ))
        .unwrap();
    assert_eq!(session.selection().selected_sdt(), None);
    assert_eq!(super::active_sdt_for_session(&session), Some(inline_id));
    assert!(super::try_handle_form_tab_key(&mut session, true).unwrap());
    assert_eq!(session.selection().selected_sdt(), Some(locked_chk));

    // ReadOnly protection blocks form click AND blocks Tab form traversal.
    session
        .store_mut()
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::ReadOnly,
                enforced: true,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    assert!(matches!(
        super::apply_canvas_form_click(&mut session, p_cmb, pt_cmb),
        Some(super::CanvasFormClickOutcome::Blocked {
            reason_key: "disabledReason.viewing",
            ..
        })
    ));
    assert!(!super::try_handle_form_tab_key(&mut session, true).unwrap());
}

#[test]
fn legacy_checkbox_toggles_under_forms_protection_without_setting_selected_sdt() {
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
              <w:p>
                <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="chkEnabled"/><w:enabled/><w:checkBox><w:checked w:val="0"/></w:checkBox></w:ffData></w:fldChar></w:r>
                <w:r><w:instrText> FORMCHECKBOX </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
              </w:p>
              <w:p>
                <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="chkDisabled"/><w:enabled w:val="0"/><w:checkBox><w:checked w:val="0"/></w:checkBox></w:ffData></w:fldChar></w:r>
                <w:r><w:instrText> FORMCHECKBOX </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
              </w:p>
              <w:p>
                <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:name w:val="ddLegacy"/><w:enabled/><w:ddList><w:result w:val="0"/><w:listEntry w:val="A"/></w:ddList></w:ffData></w:fldChar></w:r>
                <w:r><w:instrText> FORMDROPDOWN </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>A</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
              </w:p>
              <w:sectPr/></w:body></w:document>"#
    );
    let settings_xml = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    let ct_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct_xml.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        (
            "word/styles.xml".to_owned(),
            format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    let layout = session.ensure_layout().unwrap().clone();
    let mut fld_ids = Vec::new();
    for ctl in layout.pages[0].columns[0].blocks.iter() {
        if let rocx_layout::BlockBox::Paragraph(p) = ctl {
            for box_ctl in p.sdt_controls.iter() {
                fld_ids.push(box_ctl.node_id);
            }
        }
    }
    assert_eq!(fld_ids.len(), 3);
    let enabled_id = fld_ids[0];
    let disabled_id = fld_ids[1];
    let legacy_dd_id = fld_ids[2];

    assert!(super::is_legacy_form_control_kind("legacyCheckBox"));
    assert!(super::is_legacy_form_control_kind("legacyDropDown"));
    assert!(super::is_legacy_form_control_kind("legacyTextInput"));
    assert!(!super::is_legacy_form_control_kind("checkbox"));

    let (p0, pt0) = super::sdt_control_center_on_page(&layout, enabled_id).unwrap();
    let out = super::apply_canvas_form_click(&mut session, p0, pt0);
    assert_eq!(
        out,
        Some(super::CanvasFormClickOutcome::CheckboxToggled {
            sdt_id: enabled_id,
            checked: true,
        })
    );
    assert_eq!(session.selection().selected_sdt(), None);

    // Second click toggles back to false cleanly under Forms protection.
    let layout_t2 = session.ensure_layout().unwrap().clone();
    let (p0b, pt0b) = super::sdt_control_center_on_page(&layout_t2, enabled_id).unwrap();
    let out2 = super::apply_canvas_form_click(&mut session, p0b, pt0b);
    assert_eq!(
        out2,
        Some(super::CanvasFormClickOutcome::CheckboxToggled {
            sdt_id: enabled_id,
            checked: false,
        })
    );
    assert_eq!(session.selection().selected_sdt(), None);

    let layout2 = session.ensure_layout().unwrap().clone();
    let (p1, pt1) = super::sdt_control_center_on_page(&layout2, disabled_id).unwrap();
    let blocked = super::apply_canvas_form_click(&mut session, p1, pt1);
    assert!(matches!(
        blocked,
        Some(super::CanvasFormClickOutcome::Blocked {
            sdt_id,
            reason_key: "disabledReason.unavailable",
        }) if sdt_id == disabled_id
    ));
    assert_eq!(session.selection().selected_sdt(), None);

    let (p2, pt2) = super::sdt_control_center_on_page(&layout2, legacy_dd_id).unwrap();
    assert_eq!(
        super::apply_canvas_form_click(&mut session, p2, pt2),
        Some(super::CanvasFormClickOutcome::Focused {
            sdt_id: legacy_dd_id,
        })
    );
    assert_eq!(session.selection().selected_sdt(), None);
}

#[test]
fn canvas_form_click_in_design_mode_focuses_without_toggling_or_opening_pickers() {
    use rocx_store::{ContentControlKind, list_document_content_controls};

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let chk_res = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({ "kind": "checkbox", "alias": "Chk", "inline": false }),
        ))
        .unwrap();
    let cmb_res = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({
                "kind": "comboBox",
                "alias": "Cmb",
                "items": [{ "displayText": "One", "value": "1" }],
                "inline": false
            }),
        ))
        .unwrap();
    let dt_res = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({ "kind": "date", "alias": "Dt", "inline": false }),
        ))
        .unwrap();

    let chk_id = rocx_contracts::NodeId(chk_res.data["sdtId"].as_u64().unwrap());
    let cmb_id = rocx_contracts::NodeId(cmb_res.data["sdtId"].as_u64().unwrap());
    let dt_id = rocx_contracts::NodeId(dt_res.data["sdtId"].as_u64().unwrap());

    session.set_form_design_mode(true);
    let layout = session.ensure_layout().unwrap().clone();

    let (p_chk, pt_chk) = super::sdt_control_center_on_page(&layout, chk_id).unwrap();
    assert_eq!(
        super::apply_canvas_form_click(&mut session, p_chk, pt_chk),
        Some(super::CanvasFormClickOutcome::Focused { sdt_id: chk_id })
    );
    assert_eq!(session.selection().selected_sdt(), Some(chk_id));
    assert_eq!(
        list_document_content_controls(session.package())
            .into_iter()
            .find(|c| c.sdt_id == chk_id)
            .map(|c| c.kind),
        Some(ContentControlKind::Checkbox { checked: false })
    );

    let (p_cmb, pt_cmb) = super::sdt_control_center_on_page(&layout, cmb_id).unwrap();
    assert_eq!(
        super::apply_canvas_form_click(&mut session, p_cmb, pt_cmb),
        Some(super::CanvasFormClickOutcome::Focused { sdt_id: cmb_id })
    );
    assert_eq!(session.selection().selected_sdt(), Some(cmb_id));

    let (p_dt, pt_dt) = super::sdt_control_center_on_page(&layout, dt_id).unwrap();
    assert_eq!(
        super::apply_canvas_form_click(&mut session, p_dt, pt_dt),
        Some(super::CanvasFormClickOutcome::Focused { sdt_id: dt_id })
    );
    assert_eq!(session.selection().selected_sdt(), Some(dt_id));

    // Disabling Design Mode restores interactive checkbox toggling and inline picker opening.
    session.set_form_design_mode(false);
    assert_eq!(
        super::apply_canvas_form_click(&mut session, p_chk, pt_chk),
        Some(super::CanvasFormClickOutcome::CheckboxToggled {
            sdt_id: chk_id,
            checked: true,
        })
    );
    assert!(matches!(
        super::apply_canvas_form_click(&mut session, p_cmb, pt_cmb),
        Some(super::CanvasFormClickOutcome::OpenPicker(_))
    ));
}

#[test]
fn context_menu_snapshot_populates_synonyms_and_grammar_rule_actions() {
    use rocx_commands::DocumentSelection;
    use rocx_layout::CaretPosition;
    use rocx_proof::ProofCategory;
    use rocx_store::StoryScope;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    let p0 = session.store().body().index().paragraphs()[0];
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "happy the the hte" }),
        ))
        .unwrap();

    // Caret on "happy" (offset 2): populates top 5 synonyms without grammar/spelling issue.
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
    let syn_snap = super::build_context_menu_snapshot(&mut session);
    assert_eq!(syn_snap.synonym_word.as_deref(), Some("happy"));
    assert!(!syn_snap.synonyms.is_empty());
    assert!(syn_snap.synonyms.len() <= 5);
    assert!(syn_snap.spelling_word.is_none());
    assert!(syn_snap.grammar_issue.is_none());

    // Caret on "the the" (offset 11): populates grammar issue (not misspelling).
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 11,
            },
        ))
        .unwrap();
    let gram_snap = super::build_context_menu_snapshot(&mut session);
    assert!(gram_snap.spelling_word.is_none());
    let issue = gram_snap.grammar_issue.expect("grammar issue at caret");
    assert_eq!(issue.category, ProofCategory::Grammar);
    assert_eq!(issue.rule_code, "grammar.repeated_word");
    assert!(!issue.message.is_empty());
    assert!(!issue.suggestions.is_empty());

    // Caret on "hte" (offset 15): populates spelling_word & suggestions.
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p0,
                utf16_offset: 15,
            },
        ))
        .unwrap();
    let sp_snap = super::build_context_menu_snapshot(&mut session);
    assert_eq!(sp_snap.spelling_word.as_deref(), Some("hte"));
    assert!(!sp_snap.suggestions.is_empty());
    assert!(sp_snap.grammar_issue.is_none());
}

#[test]
fn context_menu_snapshot_captures_compliance_issue_with_context() {
    use rocx_commands::DocumentSelection;
    use rocx_contracts::ComplianceDomain;
    use rocx_layout::CaretPosition;
    use rocx_store::StoryScope;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    let p0 = session.store().body().index().paragraphs()[0];
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "The colour and centre in the draft work." }),
        ))
        .unwrap();
    // Caret on "colour" (offset 6).
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p0,
                utf16_offset: 6,
            },
        ))
        .unwrap();
    let snap = super::build_context_menu_snapshot(&mut session);
    let comp = snap
        .compliance_issue
        .expect("compliance issue captured at caret");
    assert_eq!(comp.domain, ComplianceDomain::Orthography);
    assert_eq!(comp.language, "en-US");
    assert_eq!(comp.current_text, "colour");
    assert_eq!(comp.context_before, "The ");
    assert!(comp.context_after.starts_with(" and centre"));
    assert!(!comp.rule_title.is_empty());
    assert!(!comp.source_ref.is_empty());
    assert_ne!(comp.occurrence_hash, 0);
    assert!(comp.suggestions.iter().any(|s| s == "color"));
}

#[test]
fn subdocument_hit_test_and_selection_focuses_anchor_node_for_wrapped_and_bare_subdocs() {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, REL_TYPE_SUBDOCUMENT, RELS_NS, WML_NS,
        write_zip_deterministic,
    };

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId10" Type="{REL_TYPE_SUBDOCUMENT}" Target="chapters/ch1.docx" TargetMode="External"/>
                <Relationship Id="rId11" Type="{REL_TYPE_SUBDOCUMENT}" Target="chapters/ch2.docx" TargetMode="External"/>
            </Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>
                <w:p><w:r><w:t>Intro</w:t></w:r></w:p>
                <w:p><w:subDoc r:id="rId10"/></w:p>
                <w:subDoc r:id="rId11"/>
                <w:sectPr/>
            </w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        (
            "word/styles.xml".to_owned(),
            format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
        (
            "word/settings.xml".to_owned(),
            format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    let subdoc_boxes: Vec<_> = layout.pages[0]
        .columns
        .iter()
        .flat_map(|c| c.blocks.iter())
        .filter_map(|b| match b {
            rocx_layout::BlockBox::SubDocument(s) => Some(s.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(subdoc_boxes.len(), 2);

    let paras = session.store().body().index().paragraphs().to_vec();
    // Clicking the wrapped <w:p><w:subDoc/></w:p> selects its enclosing <w:p> (paras[1]).
    let pt1 = (
        subdoc_boxes[0].rect.x0 + 10.0,
        subdoc_boxes[0].rect.y0 + 10.0,
    );
    let hit1 = super::hit_test_subdocument_at_page_point(&layout, 0, pt1)
        .expect("first SubDocumentBox hit");
    assert_eq!(hit1.rel_id, "rId10");
    assert_eq!(hit1.target_path, "chapters/ch1.docx");
    assert!(super::hit_test_and_select_at_page_point(
        &mut session,
        0,
        pt1,
        false
    ));
    assert_eq!(session.selection().focus().paragraph_id, paras[1]);

    // Double-clicking keeps focus on its anchor node rather than jumping to Intro text.
    assert!(super::select_word_at_page_point(&mut session, 0, pt1));
    assert_eq!(session.selection().focus().paragraph_id, paras[1]);

    // Clicking legacy bare <w:subDoc/> falls back to nearest sibling paragraph (paras[1]).
    let pt2 = (
        subdoc_boxes[1].rect.x0 + 10.0,
        subdoc_boxes[1].rect.y0 + 10.0,
    );
    let hit2 = super::hit_test_subdocument_at_page_point(&layout, 0, pt2)
        .expect("second SubDocumentBox hit");
    assert_eq!(hit2.rel_id, "rId11");
    assert!(super::select_subdocument_at_hit(&mut session, &hit2));
    assert_eq!(session.selection().focus().paragraph_id, paras[1]);

    // Miss outside SubDocumentBox returns None.
    assert!(super::hit_test_subdocument_at_page_point(&layout, 0, (1.0, 1.0)).is_none());
}

#[test]
fn selection_in_table_and_handle_cursor_kind_cover_variants() {
    use super::{HandleCursorKind, selection_in_table};

    assert_eq!(
        DrawingHandleKind::TopLeft.cursor_kind(),
        HandleCursorKind::ResizeUpLeftDownRight
    );
    assert_eq!(
        DrawingHandleKind::TopRight.cursor_kind(),
        HandleCursorKind::ResizeUpRightDownLeft
    );
    assert_eq!(
        DrawingHandleKind::TopCenter.cursor_kind(),
        HandleCursorKind::ResizeUpDown
    );
    assert_eq!(
        DrawingHandleKind::MiddleLeft.cursor_kind(),
        HandleCursorKind::ResizeLeftRight
    );
    assert_eq!(
        DrawingHandleKind::Rotate.cursor_kind(),
        HandleCursorKind::PointingHand
    );
    assert_eq!(
        DrawingHandleKind::Anchor.cursor_kind(),
        HandleCursorKind::PointingHand
    );

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(!selection_in_table(&session));
    session
        .execute_command(CommandRequest::new(
            CommandId::new("table.insert").unwrap(),
            json!({ "rows": 1, "cols": 1 }),
        ))
        .unwrap();
    let tbl_id = session.store().body().index().tables()[0];
    let tbl = find_element_in_part(session.package().main_part(), tbl_id).unwrap();
    let tc = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tr"))
        .and_then(|tr| {
            tr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("tc"))
        })
        .unwrap();
    let mut sel = session.selection().clone();
    sel.set_table_cells(vec![tc.id]);
    session.set_selection(sel).unwrap();
    assert!(selection_in_table(&session));
}
