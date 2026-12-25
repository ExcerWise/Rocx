use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::{CommandId, NodeId};
use serde_json::json;

use super::super::{
    DrawingDragCommitArgs, DrawingHandleKind, DrawingHandleLayoutOpts, HandleCursorKind,
    commit_drawing_drag_rotated, drawing_handle_positions_for_drawing,
    drawing_handle_positions_rotated, hit_test_drawing_at_page_point,
    hit_test_drawing_handle_rotated, preview_crop_drag_rotated, preview_drawing_drag_rotated,
    read_existing_drawing_crop, rotate_point_around, rotated_aabb_size,
    selected_drawing_rotation_deg, selected_drawing_unrotated_rect,
};
use super::insert_test_image;

fn set_rotation_deg(session: &mut EditorSession, drawing_id: NodeId, deg: f64) {
    let rotation_60k = (deg.rem_euclid(360.0) * 60_000.0).round() as i32;
    session
        .execute_command(CommandRequest::new(
            CommandId::new("image.transform").unwrap(),
            json!({
                "drawingId": drawing_id.0,
                "rotation60k": rotation_60k,
            }),
        ))
        .unwrap();
}

fn find_handle(
    handles: &[(DrawingHandleKind, (f64, f64))],
    target: DrawingHandleKind,
) -> (f64, f64) {
    handles
        .iter()
        .find(|(k, _)| *k == target)
        .map(|(_, p)| *p)
        .expect("handle present")
}

fn assert_pt_close(got: (f64, f64), expected: (f64, f64), tol: f64, label: &str) {
    assert!(
        (got.0 - expected.0).abs() <= tol && (got.1 - expected.1).abs() <= tol,
        "{label}: got={got:?} expected={expected:?} tol={tol}"
    );
}

#[test]
fn rotated_handles_match_original_frame_and_hit_test_rejects_aabb_corners() {
    let rect = kurbo::Rect::new(100.0, 100.0, 300.0, 200.0); // 200x100, center (200, 150)
    let center = rect.center();
    let opts = DrawingHandleLayoutOpts {
        is_floating: true,
        zoom: 1.0,
        crop_mode: false,
        is_shape: false,
    };

    for deg in [0.0, 35.0, 90.0, 180.0, 270.0] {
        let base = drawing_handle_positions_for_drawing(rect, true, 1.0, false, false);
        let rot = drawing_handle_positions_rotated(rect, deg, opts);
        assert_eq!(rot.len(), base.len());
        for ((bk, bp), (rk, rp)) in base.iter().zip(rot.iter()) {
            assert_eq!(bk, rk);
            let expected = rotate_point_around(*bp, center, deg);
            assert_pt_close(*rp, expected, 1e-9, &format!("deg={deg} handle={rk:?}"));
            let hit = hit_test_drawing_handle_rotated(rect, deg, *rp, opts);
            assert_eq!(hit, Some(*rk), "deg={deg} handle={rk:?}");
        }
    }

    // At 90° CW, Rotate sits to the right of the original TopCenter (now at (250, 150)).
    let rot90 = drawing_handle_positions_rotated(rect, 90.0, opts);
    assert_pt_close(
        find_handle(&rot90, DrawingHandleKind::TopCenter),
        (250.0, 150.0),
        1e-9,
        "90deg TopCenter",
    );
    assert_pt_close(
        find_handle(&rot90, DrawingHandleKind::Rotate),
        (268.0, 150.0),
        1e-9,
        "90deg Rotate",
    );
    assert_pt_close(
        find_handle(&rot90, DrawingHandleKind::MiddleRight),
        (200.0, 250.0),
        1e-9,
        "90deg MiddleRight",
    );

    // At 35°, the rotated AABB corners lie outside the original rotated frame and must miss.
    let (aabb_w, aabb_h) = rotated_aabb_size(rect.width(), rect.height(), 35.0);
    let aabb_tl = (center.x - aabb_w * 0.5, center.y - aabb_h * 0.5);
    let aabb_br = (center.x + aabb_w * 0.5, center.y + aabb_h * 0.5);
    assert_eq!(
        hit_test_drawing_handle_rotated(rect, 35.0, aabb_tl, opts),
        None
    );
    assert_eq!(
        hit_test_drawing_handle_rotated(rect, 35.0, aabb_br, opts),
        None
    );
}

#[test]
fn cursor_kind_rotated_tracks_angle_sectors() {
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
        DrawingHandleKind::Anchor,
        DrawingHandleKind::CropTop,
        DrawingHandleKind::CropLeft,
    ] {
        assert_eq!(kind.cursor_kind_rotated(0.0), kind.cursor_kind());
        assert_eq!(kind.cursor_kind_rotated(360.0), kind.cursor_kind());
        assert_eq!(kind.cursor_kind_rotated(f64::NAN), kind.cursor_kind());
    }

    assert_eq!(
        DrawingHandleKind::TopCenter.cursor_kind_rotated(90.0),
        HandleCursorKind::ResizeLeftRight
    );
    assert_eq!(
        DrawingHandleKind::MiddleRight.cursor_kind_rotated(90.0),
        HandleCursorKind::ResizeUpDown
    );
    assert_eq!(
        DrawingHandleKind::TopLeft.cursor_kind_rotated(90.0),
        HandleCursorKind::ResizeUpRightDownLeft
    );
    assert_eq!(
        DrawingHandleKind::TopRight.cursor_kind_rotated(90.0),
        HandleCursorKind::ResizeUpLeftDownRight
    );
    assert_eq!(
        DrawingHandleKind::MiddleRight.cursor_kind_rotated(45.0),
        HandleCursorKind::ResizeUpLeftDownRight
    );
    assert_eq!(
        DrawingHandleKind::TopCenter.cursor_kind_rotated(45.0),
        HandleCursorKind::ResizeUpRightDownLeft
    );
    assert_eq!(
        DrawingHandleKind::Rotate.cursor_kind_rotated(45.0),
        HandleCursorKind::PointingHand
    );
    assert_eq!(
        DrawingHandleKind::Anchor.cursor_kind_rotated(135.0),
        HandleCursorKind::PointingHand
    );
}

#[test]
fn hit_test_drawing_at_page_point_uses_rotated_local_frame() {
    // Floating 200x100 rotated 45°: AABB corner is empty, center hits.
    let mut fs = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let fid = insert_test_image(&mut fs, 2_540_000, 1_270_000, Some((1_270_000, 1_270_000)));
    set_rotation_deg(&mut fs, fid, 45.0);
    let fl = fs.ensure_layout().unwrap().clone();
    let f_rect = selected_drawing_unrotated_rect(&fl, fid).expect("floating unrot rect");
    let f_center = f_rect.center();
    let (fa_w, fa_h) = rotated_aabb_size(f_rect.width(), f_rect.height(), 45.0);
    let f_aabb_corner = (f_center.x - fa_w * 0.5 + 2.0, f_center.y - fa_h * 0.5 + 2.0);
    assert_eq!(
        hit_test_drawing_at_page_point(&fl, 0, (f_center.x, f_center.y)).map(|h| h.drawing_id),
        Some(fid)
    );
    assert!(hit_test_drawing_at_page_point(&fl, 0, f_aabb_corner).is_none());

    // Inline 200x100 rotated 45°: AABB corner is empty, center hits.
    let mut is = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let iid = insert_test_image(&mut is, 2_540_000, 1_270_000, None);
    set_rotation_deg(&mut is, iid, 45.0);
    let il = is.ensure_layout().unwrap().clone();
    let i_rect = selected_drawing_unrotated_rect(&il, iid).expect("inline unrot rect");
    let i_center = i_rect.center();
    let (ia_w, ia_h) = rotated_aabb_size(i_rect.width(), i_rect.height(), 45.0);
    let i_aabb_corner = (i_center.x - ia_w * 0.5 + 2.0, i_center.y - ia_h * 0.5 + 2.0);
    assert_eq!(
        hit_test_drawing_at_page_point(&il, 0, (i_center.x, i_center.y)).map(|h| h.drawing_id),
        Some(iid)
    );
    assert!(hit_test_drawing_at_page_point(&il, 0, i_aabb_corner).is_none());
}

#[test]
fn preview_drawing_drag_rotated_pins_opposite_corner_and_edge() {
    let rect = kurbo::Rect::new(100.0, 100.0, 300.0, 200.0);

    // At 90° CW, dragging MiddleRight downward (+Y = +40pt) extends local +X (width 200 -> 240).
    let p90 = preview_drawing_drag_rotated(
        rect,
        90.0,
        DrawingHandleKind::MiddleRight,
        (0.0, 40.0),
        false,
    );
    assert!((p90.width() - 240.0).abs() < 1e-9);
    assert!((p90.height() - 100.0).abs() < 1e-9);
    let anchor_before = rotate_point_around((rect.x0, rect.center().y), rect.center(), 90.0);
    let anchor_after = rotate_point_around((p90.x0, p90.center().y), p90.center(), 90.0);
    assert_pt_close(anchor_after, anchor_before, 1e-9, "90deg MiddleLeft pinned");

    // At 35°, opposite corner/edge remains stationary across all 8 handles (free and constrained).
    let cases: &[(DrawingHandleKind, (f64, f64))] = &[
        (DrawingHandleKind::TopLeft, (rect.x1, rect.y1)),
        (DrawingHandleKind::TopCenter, (rect.center().x, rect.y1)),
        (DrawingHandleKind::TopRight, (rect.x0, rect.y1)),
        (DrawingHandleKind::MiddleLeft, (rect.x1, rect.center().y)),
        (DrawingHandleKind::MiddleRight, (rect.x0, rect.center().y)),
        (DrawingHandleKind::BottomLeft, (rect.x1, rect.y0)),
        (DrawingHandleKind::BottomCenter, (rect.center().x, rect.y0)),
        (DrawingHandleKind::BottomRight, (rect.x0, rect.y0)),
    ];
    for constrain in [false, true] {
        for &(kind, opp_local) in cases {
            let p = preview_drawing_drag_rotated(rect, 35.0, kind, (28.0, -17.0), constrain);
            let opp_local_after = (
                if (opp_local.0 - rect.x0).abs() < 1e-9 {
                    p.x0
                } else if (opp_local.0 - rect.x1).abs() < 1e-9 {
                    p.x1
                } else {
                    p.center().x
                },
                if (opp_local.1 - rect.y0).abs() < 1e-9 {
                    p.y0
                } else if (opp_local.1 - rect.y1).abs() < 1e-9 {
                    p.y1
                } else {
                    p.center().y
                },
            );
            let before = rotate_point_around(opp_local, rect.center(), 35.0);
            let after = rotate_point_around(opp_local_after, p.center(), 35.0);
            assert_pt_close(
                after,
                before,
                1e-9,
                &format!("35deg {kind:?} constrain={constrain}"),
            );
        }
    }

    // Crop preview rotates delta into local frame too.
    let crop_p = preview_crop_drag_rotated(
        rect,
        90.0,
        DrawingHandleKind::CropLeft,
        (0.0, 20.0),
        rocx_layout::CropRectFraction::default(),
    );
    assert!((crop_p.width() - 180.0).abs() < 1e-9);
    assert!((crop_p.height() - 100.0).abs() < 1e-9);
}

#[test]
fn commit_drawing_drag_rotated_resize_inline_anchor_crop_and_undo() {
    // 1. Floating 200x100 rotated 35°: BottomRight and TopLeft (free and Ctrl-constrained).
    let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let fid = insert_test_image(&mut s, 2_540_000, 1_270_000, Some((1_270_000, 1_270_000)));
    set_rotation_deg(&mut s, fid, 35.0);
    for (handle, delta, constrain) in [
        (DrawingHandleKind::BottomRight, (30.0, 18.0), false),
        (DrawingHandleKind::BottomRight, (30.0, 10.0), true),
        (DrawingHandleKind::TopLeft, (-20.0, -14.0), false),
        (DrawingHandleKind::TopLeft, (-20.0, -4.0), true),
    ] {
        let l0 = s.ensure_layout().unwrap().clone();
        let r0 = selected_drawing_unrotated_rect(&l0, fid).unwrap();
        let deg = selected_drawing_rotation_deg(&l0, fid);
        let expected = preview_drawing_drag_rotated(r0, deg, handle, delta, constrain);
        let opp_local = if handle == DrawingHandleKind::BottomRight {
            (r0.x0, r0.y0)
        } else {
            (r0.x1, r0.y1)
        };
        let opp_before = rotate_point_around(opp_local, r0.center(), deg);
        assert!(
            commit_drawing_drag_rotated(
                &mut s,
                DrawingDragCommitArgs {
                    drawing_id: fid,
                    kind: handle,
                    unrotated_rect: r0,
                    rotation_deg: deg,
                    start_page_pt: (0.0, 0.0),
                    page_delta_pt: delta,
                    constrain,
                },
            )
            .unwrap()
        );
        let l1 = s.ensure_layout().unwrap().clone();
        let r1 = selected_drawing_unrotated_rect(&l1, fid).unwrap();
        assert!((r1.width() - expected.width()).abs() < 0.25);
        assert!((r1.height() - expected.height()).abs() < 0.25);
        let opp_after_local = if handle == DrawingHandleKind::BottomRight {
            (r1.x0, r1.y0)
        } else {
            (r1.x1, r1.y1)
        };
        let opp_after = rotate_point_around(opp_after_local, r1.center(), deg);
        assert_pt_close(
            opp_after,
            opp_before,
            0.5,
            &format!("floating {handle:?} constrain={constrain}"),
        );
        s.undo().unwrap();
        let lu = s.ensure_layout().unwrap().clone();
        let ru = selected_drawing_unrotated_rect(&lu, fid).unwrap();
        assert!((ru.width() - r0.width()).abs() < 0.25);
        assert!((ru.height() - r0.height()).abs() < 0.25);
    }

    // 2. Inline 200x100 rotated 45°: resize MiddleRight scales from original 200x100 frame.
    let mut is = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let iid = insert_test_image(&mut is, 2_540_000, 1_270_000, None);
    set_rotation_deg(&mut is, iid, 45.0);
    let il0 = is.ensure_layout().unwrap().clone();
    let ir0 = selected_drawing_unrotated_rect(&il0, iid).unwrap();
    let ideg = selected_drawing_rotation_deg(&il0, iid);
    let delta_along_x = (
        40.0 * 45.0_f64.to_radians().cos(),
        40.0 * 45.0_f64.to_radians().sin(),
    );
    assert!(
        commit_drawing_drag_rotated(
            &mut is,
            DrawingDragCommitArgs {
                drawing_id: iid,
                kind: DrawingHandleKind::MiddleRight,
                unrotated_rect: ir0,
                rotation_deg: ideg,
                start_page_pt: (0.0, 0.0),
                page_delta_pt: delta_along_x,
                constrain: false,
            },
        )
        .unwrap()
    );
    let il1 = is.ensure_layout().unwrap().clone();
    let ir1 = selected_drawing_unrotated_rect(&il1, iid).unwrap();
    assert!((ir1.width() - 240.0).abs() < 0.25, "got w={}", ir1.width());
    assert!(
        (ir1.height() - 100.0).abs() < 0.25,
        "got h={}",
        ir1.height()
    );
    is.undo().unwrap();
    let ilu = is.ensure_layout().unwrap().clone();
    let iru = selected_drawing_unrotated_rect(&ilu, iid).unwrap();
    assert!((iru.width() - 200.0).abs() < 0.25);

    // 3. Floating 200x100 rotated 90°: Anchor drag shifts center by (30, 20), and undo reverts.
    let mut s90 = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let id90 = insert_test_image(&mut s90, 2_540_000, 1_270_000, Some((1_270_000, 1_270_000)));
    set_rotation_deg(&mut s90, id90, 90.0);
    let l90 = s90.ensure_layout().unwrap().clone();
    let r90 = selected_drawing_unrotated_rect(&l90, id90).unwrap();
    let c90 = r90.center();
    assert!(
        commit_drawing_drag_rotated(
            &mut s90,
            DrawingDragCommitArgs {
                drawing_id: id90,
                kind: DrawingHandleKind::Anchor,
                unrotated_rect: r90,
                rotation_deg: 90.0,
                start_page_pt: (c90.x, c90.y),
                page_delta_pt: (30.0, 20.0),
                constrain: false,
            },
        )
        .unwrap()
    );
    let l90_1 = s90.ensure_layout().unwrap().clone();
    let r90_1 = selected_drawing_unrotated_rect(&l90_1, id90).unwrap();
    assert_pt_close(
        (r90_1.center().x, r90_1.center().y),
        (c90.x + 30.0, c90.y + 20.0),
        0.5,
        "90deg anchor move",
    );
    s90.undo().unwrap();
    let l90_u = s90.ensure_layout().unwrap().clone();
    let r90_u = selected_drawing_unrotated_rect(&l90_u, id90).unwrap();
    assert_pt_close(
        (r90_u.center().x, r90_u.center().y),
        (c90.x, c90.y),
        0.5,
        "90deg anchor undo",
    );

    // 4. Floating 200x100 rotated 90°: CropLeft dragged downward (+Y = local +X) shrinks width
    //    and increases srcRect.l while keeping the uncropped right edge stationary.
    let right_before = rotate_point_around((r90.x1, r90.center().y), c90, 90.0);
    assert!(
        commit_drawing_drag_rotated(
            &mut s90,
            DrawingDragCommitArgs {
                drawing_id: id90,
                kind: DrawingHandleKind::CropLeft,
                unrotated_rect: r90,
                rotation_deg: 90.0,
                start_page_pt: (0.0, 0.0),
                page_delta_pt: (0.0, 20.0),
                constrain: false,
            },
        )
        .unwrap()
    );
    let l90_c = s90.ensure_layout().unwrap().clone();
    let r90_c = selected_drawing_unrotated_rect(&l90_c, id90).unwrap();
    assert_eq!(read_existing_drawing_crop(&s90, id90), (10_000, 0, 0, 0));
    assert!((r90_c.width() - 180.0).abs() < 0.25);
    let right_after = rotate_point_around((r90_c.x1, r90_c.center().y), r90_c.center(), 90.0);
    assert_pt_close(
        right_after,
        right_before,
        0.5,
        "90deg CropLeft right edge pinned",
    );
    s90.undo().unwrap();
    assert_eq!(read_existing_drawing_crop(&s90, id90), (0, 0, 0, 0));
}

#[test]
fn select_drawing_at_hit_collapses_prior_text_range_so_del_preserves_text() {
    let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    s.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": "hello" }),
    ))
    .unwrap();
    let did = insert_test_image(&mut s, 914_400, 914_400, None);
    let part_id = s.package().main_part_id().clone();
    let para_id = s.store().body().index().paragraphs()[0];
    let range = rocx_commands::DocumentSelection::new(
        rocx_store::StoryScope::Body,
        rocx_layout::CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: para_id,
            utf16_offset: 0,
        },
        rocx_layout::CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: para_id,
            utf16_offset: 5,
        },
    )
    .unwrap();
    s.set_selection(range).unwrap();
    assert!(!s.selection().is_caret_collapsed());

    let layout = s.ensure_layout().unwrap().clone();
    let rect = selected_drawing_unrotated_rect(&layout, did).unwrap();
    let hit = super::super::DrawingHit {
        drawing_id: did,
        part_id,
        rect,
        is_floating: false,
    };
    assert!(super::super::select_drawing_at_hit(&mut s, &hit));
    assert!(s.selection().is_caret_collapsed());
    assert_eq!(s.selection().selected_drawing(), Some(did));

    s.execute_command(CommandRequest::new(
        CommandId::new("edit.deleteForward").unwrap(),
        json!({ "unit": "char" }),
    ))
    .unwrap();
    assert_eq!(s.selection().selected_drawing(), None);
    let para = rocx_store::ops::find_element_in_part(s.package().main_part(), para_id).unwrap();
    assert_eq!(rocx_store::project_final_paragraph_text(para), "hello");
    assert!(rocx_store::ops::find_element_in_part(s.package().main_part(), did).is_none());
}
