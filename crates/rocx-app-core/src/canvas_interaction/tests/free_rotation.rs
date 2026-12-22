use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::{CommandId, NodeId};
use serde_json::json;

use super::super::{
    ROTATION_SNAP_STEP_DEG, commit_drawing_rotation_drag, find_drawing_box, normalize_rotation_deg,
    preview_drawing_rotation_deg, rotation_deg_to_60k, selected_drawing_rotation_deg,
    selected_drawing_unrotated_rect, snap_rotation_deg,
};
use super::insert_test_image;

fn polar_pt(center: kurbo::Point, radius: f64, angle_deg: f64) -> (f64, f64) {
    let rad = (angle_deg - 90.0).to_radians();
    (center.x + radius * rad.cos(), center.y + radius * rad.sin())
}

#[test]
fn normalize_snap_and_60k_cover_edge_cases() {
    assert_eq!(ROTATION_SNAP_STEP_DEG, 5.0);
    assert_eq!(normalize_rotation_deg(0.0), 0.0);
    assert_eq!(normalize_rotation_deg(360.0), 0.0);
    assert!((normalize_rotation_deg(-15.0) - 345.0).abs() < 1e-9);
    assert!((normalize_rotation_deg(757.5) - 37.5).abs() < 1e-9);
    assert_eq!(normalize_rotation_deg(f64::NAN), 0.0);
    assert_eq!(normalize_rotation_deg(f64::INFINITY), 0.0);

    assert!((snap_rotation_deg(37.4, false) - 37.4).abs() < 1e-9);
    assert_eq!(snap_rotation_deg(37.4, true), 35.0);
    assert_eq!(snap_rotation_deg(37.6, true), 40.0);
    assert_eq!(snap_rotation_deg(358.0, true), 0.0);
    assert_eq!(snap_rotation_deg(-2.6, true), 355.0);
    assert_eq!(snap_rotation_deg(f64::NEG_INFINITY, true), 0.0);

    assert_eq!(rotation_deg_to_60k(0.0), 0);
    assert_eq!(rotation_deg_to_60k(360.0), 0);
    assert_eq!(rotation_deg_to_60k(5.0), 300_000);
    assert_eq!(rotation_deg_to_60k(37.5), 2_250_000);
    assert_eq!(rotation_deg_to_60k(-5.0), 21_300_000);
}

#[test]
fn preview_drawing_rotation_deg_tracks_full_circle_and_snaps_to_5_deg() {
    let rect = kurbo::Rect::new(100.0, 100.0, 200.0, 180.0);
    let center = rect.center();
    let start = polar_pt(center, 60.0, 0.0);

    for target in [0.0, 37.5, 90.0, 180.0, 270.0, 323.2] {
        let cur = polar_pt(center, 80.0, target);
        let got = preview_drawing_rotation_deg(rect, 0.0, start, cur, false);
        assert!(
            (got - target).abs() < 1e-6,
            "target={target} got={got}"
        );
    }

    // Counter-clockwise drag wraps cleanly across 0°.
    let ccw = polar_pt(center, 60.0, -12.3);
    assert!(
        (preview_drawing_rotation_deg(rect, 0.0, start, ccw, false) - 347.7).abs() < 1e-6
    );

    // Non-zero base angle + 5° snap.
    let plus_4 = polar_pt(center, 60.0, 4.0);
    assert_eq!(
        preview_drawing_rotation_deg(rect, 12.3, start, plus_4, true),
        15.0
    );
    let plus_6 = polar_pt(center, 60.0, 6.0);
    assert_eq!(
        preview_drawing_rotation_deg(rect, 12.3, start, plus_6, true),
        20.0
    );
    let to_zero = polar_pt(center, 60.0, -11.0);
    assert_eq!(
        preview_drawing_rotation_deg(rect, 12.3, start, to_zero, true),
        0.0
    );

    // Pointer at exact center and non-finite inputs fall back cleanly.
    assert_eq!(
        preview_drawing_rotation_deg(rect, 12.3, start, (center.x, center.y), false),
        12.3
    );
    assert_eq!(
        preview_drawing_rotation_deg(rect, 12.3, start, (center.x, center.y), true),
        10.0
    );
    assert_eq!(
        preview_drawing_rotation_deg(rect, 22.0, start, (f64::NAN, 0.0), true),
        22.0
    );
}

#[test]
fn commit_rotation_drag_inline_floating_header_and_undo() {
    // 1. Inline body image free rotation (37°).
    let mut inline_s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let inline_id = insert_test_image(&mut inline_s, 1_270_000, 952_500, None);
    let layout0 = inline_s.ensure_layout().unwrap().clone();
    let unrot = selected_drawing_unrotated_rect(&layout0, inline_id).expect("unrotated rect");
    let start = polar_pt(unrot.center(), 60.0, 0.0);
    let cur = polar_pt(unrot.center(), 60.0, 37.0);
    assert!(
        commit_drawing_rotation_drag(&mut inline_s, inline_id, unrot, start, cur, false).unwrap()
    );
    let layout1 = inline_s.ensure_layout().unwrap().clone();
    let got_deg = selected_drawing_rotation_deg(&layout1, inline_id);
    assert!((got_deg - 37.0).abs() < 0.05, "got_deg={got_deg}");

    // Single undo restores 0°.
    inline_s.undo().unwrap();
    let layout_u = inline_s.ensure_layout().unwrap().clone();
    assert_eq!(selected_drawing_rotation_deg(&layout_u, inline_id), 0.0);

    // 2. Floating image snapped to 5° multiple (37.2° -> 35° -> 2_100_000).
    let mut float_s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let float_id = insert_test_image(
        &mut float_s,
        1_270_000,
        952_500,
        Some((1_270_000, 1_270_000)),
    );
    let fl0 = float_s.ensure_layout().unwrap().clone();
    let funrot = selected_drawing_unrotated_rect(&fl0, float_id).expect("floating unrot rect");
    let fstart = polar_pt(funrot.center(), 60.0, 0.0);
    let fcur = polar_pt(funrot.center(), 60.0, 37.2);
    assert!(
        commit_drawing_rotation_drag(&mut float_s, float_id, funrot, fstart, fcur, true).unwrap()
    );
    let fl1 = float_s.ensure_layout().unwrap().clone();
    let fdeg = selected_drawing_rotation_deg(&fl1, float_id);
    assert!((fdeg - 35.0).abs() < 0.01, "fdeg={fdeg}");
    assert_eq!(rotation_deg_to_60k(fdeg) % 300_000, 0);

    // 3. Inline image inside a header story is found by find_drawing_box.
    let mut hdr_s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    hdr_s
        .execute_command(CommandRequest::new(
            CommandId::new("insert.headerFooter").unwrap(),
            json!({ "action": "create", "kind": "header", "type": "default" }),
        ))
        .unwrap();
    let hdr_id = insert_test_image(&mut hdr_s, 914_400, 457_200, None);
    let hl0 = hdr_s.ensure_layout().unwrap().clone();
    assert!(find_drawing_box(&hl0, hdr_id).is_some());
    let hunrot = selected_drawing_unrotated_rect(&hl0, hdr_id).expect("header drawing unrot");
    let hstart = polar_pt(hunrot.center(), 60.0, 0.0);
    let hcur = polar_pt(hunrot.center(), 60.0, 23.0);
    assert!(
        commit_drawing_rotation_drag(&mut hdr_s, hdr_id, hunrot, hstart, hcur, false).unwrap()
    );
    let hl1 = hdr_s.ensure_layout().unwrap().clone();
    assert!((selected_drawing_rotation_deg(&hl1, hdr_id) - 23.0).abs() < 0.05);
    let _ = NodeId(0);
}
