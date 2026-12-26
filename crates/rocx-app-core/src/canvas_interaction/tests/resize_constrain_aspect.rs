use rocx_commands::{EditorSession, SessionConfig};

use super::super::{
    DrawingHandleKind, MIN_DRAWING_EXTENT_PT, commit_drawing_drag_constrained,
    preview_drawing_drag, preview_drawing_drag_constrained,
};
use super::{insert_test_image, selected_drawing_rect};

const ALL_HANDLES: [DrawingHandleKind; 18] = [
    DrawingHandleKind::TopLeft,
    DrawingHandleKind::TopCenter,
    DrawingHandleKind::TopRight,
    DrawingHandleKind::MiddleLeft,
    DrawingHandleKind::MiddleRight,
    DrawingHandleKind::BottomLeft,
    DrawingHandleKind::BottomCenter,
    DrawingHandleKind::BottomRight,
    DrawingHandleKind::Rotate,
    DrawingHandleKind::CropTopLeft,
    DrawingHandleKind::CropTop,
    DrawingHandleKind::CropTopRight,
    DrawingHandleKind::CropRight,
    DrawingHandleKind::CropBottomRight,
    DrawingHandleKind::CropBottom,
    DrawingHandleKind::CropBottomLeft,
    DrawingHandleKind::CropLeft,
    DrawingHandleKind::Anchor,
];

const RESIZE_HANDLES: [DrawingHandleKind; 8] = [
    DrawingHandleKind::TopLeft,
    DrawingHandleKind::TopCenter,
    DrawingHandleKind::TopRight,
    DrawingHandleKind::MiddleLeft,
    DrawingHandleKind::MiddleRight,
    DrawingHandleKind::BottomLeft,
    DrawingHandleKind::BottomCenter,
    DrawingHandleKind::BottomRight,
];

#[test]
fn is_resize_handle_covers_all_variants() {
    for h in ALL_HANDLES {
        let expected = RESIZE_HANDLES.contains(&h);
        assert_eq!(h.is_resize_handle(), expected, "handle={h:?}");
    }
}

#[test]
fn preview_constrained_preserves_ratio_and_pins_anchor_across_all_resize_handles() {
    for rect in [
        kurbo::Rect::new(50.0, 40.0, 250.0, 140.0), // 200x100 (2:1)
        kurbo::Rect::new(50.0, 40.0, 150.0, 240.0), // 100x200 (1:2)
    ] {
        let ratio = rect.width() / rect.height();
        let cx = 0.5 * (rect.x0 + rect.x1);
        let cy = 0.5 * (rect.y0 + rect.y1);
        for handle in RESIZE_HANDLES {
            for delta in [(60.0, 10.0), (-40.0, -5.0), (-500.0, 500.0)] {
                let r = preview_drawing_drag_constrained(rect, handle, delta, true);
                assert!(r.width() >= MIN_DRAWING_EXTENT_PT - 1e-9);
                assert!(r.height() >= MIN_DRAWING_EXTENT_PT - 1e-9);
                assert!(
                    (r.width() / r.height() - ratio).abs() < 1e-9,
                    "handle={handle:?} delta={delta:?} rect={rect:?} out={r:?}"
                );
                match handle {
                    DrawingHandleKind::TopLeft => {
                        assert!((r.x1 - rect.x1).abs() < 1e-9);
                        assert!((r.y1 - rect.y1).abs() < 1e-9);
                    }
                    DrawingHandleKind::TopRight => {
                        assert!((r.x0 - rect.x0).abs() < 1e-9);
                        assert!((r.y1 - rect.y1).abs() < 1e-9);
                    }
                    DrawingHandleKind::BottomLeft => {
                        assert!((r.x1 - rect.x1).abs() < 1e-9);
                        assert!((r.y0 - rect.y0).abs() < 1e-9);
                    }
                    DrawingHandleKind::BottomRight => {
                        assert!((r.x0 - rect.x0).abs() < 1e-9);
                        assert!((r.y0 - rect.y0).abs() < 1e-9);
                    }
                    DrawingHandleKind::TopCenter => {
                        assert!(((0.5 * (r.x0 + r.x1)) - cx).abs() < 1e-9);
                        assert!((r.y1 - rect.y1).abs() < 1e-9);
                    }
                    DrawingHandleKind::BottomCenter => {
                        assert!(((0.5 * (r.x0 + r.x1)) - cx).abs() < 1e-9);
                        assert!((r.y0 - rect.y0).abs() < 1e-9);
                    }
                    DrawingHandleKind::MiddleLeft => {
                        assert!((r.x1 - rect.x1).abs() < 1e-9);
                        assert!(((0.5 * (r.y0 + r.y1)) - cy).abs() < 1e-9);
                    }
                    DrawingHandleKind::MiddleRight => {
                        assert!((r.x0 - rect.x0).abs() < 1e-9);
                        assert!(((0.5 * (r.y0 + r.y1)) - cy).abs() < 1e-9);
                    }
                    _ => unreachable!(),
                }
            }
        }
    }
}

#[test]
fn preview_constrained_fallbacks_for_unconstrained_non_resize_degenerate_and_non_finite() {
    let rect = kurbo::Rect::new(10.0, 20.0, 110.0, 70.0);
    // Unconstrained matches preview_drawing_drag.
    assert_eq!(
        preview_drawing_drag_constrained(rect, DrawingHandleKind::BottomRight, (40.0, 5.0), false),
        preview_drawing_drag(rect, DrawingHandleKind::BottomRight, (40.0, 5.0))
    );
    // Non-resize handles match preview_drawing_drag even when constrained.
    for h in [
        DrawingHandleKind::Anchor,
        DrawingHandleKind::Rotate,
        DrawingHandleKind::CropRight,
    ] {
        assert_eq!(
            preview_drawing_drag_constrained(rect, h, (25.0, -10.0), true),
            preview_drawing_drag(rect, h, (25.0, -10.0))
        );
    }
    // Non-finite delta treated as zero.
    assert_eq!(
        preview_drawing_drag_constrained(
            rect,
            DrawingHandleKind::BottomRight,
            (f64::NAN, f64::INFINITY),
            true
        ),
        rect
    );
    // Degenerate zero-size rect falls back cleanly without NaN.
    let degen = kurbo::Rect::new(10.0, 20.0, 10.0, 70.0);
    let out =
        preview_drawing_drag_constrained(degen, DrawingHandleKind::BottomRight, (20.0, 5.0), true);
    assert_eq!(
        out,
        preview_drawing_drag(degen, DrawingHandleKind::BottomRight, (20.0, 5.0))
    );
}

#[test]
fn commit_constrained_inline_and_floating_with_undo() {
    // Inline image: 200pt x 100pt.
    let mut inline_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let inline_id = insert_test_image(&mut inline_session, 2_540_000, 1_270_000, None);
    let init_rect = kurbo::Rect::new(72.0, 72.0, 272.0, 172.0);
    assert!(
        commit_drawing_drag_constrained(
            &mut inline_session,
            inline_id,
            DrawingHandleKind::BottomRight,
            init_rect,
            (100.0, 5.0),
            true,
        )
        .unwrap()
    );
    let layout = inline_session.ensure_layout().unwrap();
    let (_, after_rect, _) = selected_drawing_rect(layout, inline_id).unwrap();
    assert!((after_rect.width() - 300.0).abs() < 0.2);
    assert!((after_rect.height() - 150.0).abs() < 0.2);
    inline_session.undo().unwrap();
    let layout_u = inline_session.ensure_layout().unwrap();
    let (_, undo_rect, _) = selected_drawing_rect(layout_u, inline_id).unwrap();
    assert!((undo_rect.width() - 200.0).abs() < 0.2);
    assert!((undo_rect.height() - 100.0).abs() < 0.2);

    // Floating image: BottomCenter handle with constrain=true shifts x0 to keep center pinned.
    let mut float_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let float_id = insert_test_image(
        &mut float_session,
        2_540_000,
        1_270_000,
        Some((1_270_000, 1_270_000)),
    );
    let float_init = kurbo::Rect::new(100.0, 100.0, 300.0, 200.0);
    assert!(
        commit_drawing_drag_constrained(
            &mut float_session,
            float_id,
            DrawingHandleKind::BottomCenter,
            float_init,
            (0.0, 50.0),
            true,
        )
        .unwrap()
    );
    let flayout = float_session.ensure_layout().unwrap();
    let (_, frect, _) = selected_drawing_rect(flayout, float_id).unwrap();
    assert!((frect.width() - 300.0).abs() < 0.2);
    assert!((frect.height() - 150.0).abs() < 0.2);
    assert!((frect.x0 - 50.0).abs() < 0.5);
}
