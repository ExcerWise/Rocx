use gpui_kit::CursorStyle;

use super::{DrawingHandleCursorExt as _, DrawingHandleKind};

#[test]
fn drawing_handle_cursor_ext_maps_all_variants() {
    assert_eq!(
        DrawingHandleKind::TopLeft.cursor_style(),
        CursorStyle::ResizeUpLeftDownRight
    );
    assert_eq!(
        DrawingHandleKind::TopRight.cursor_style(),
        CursorStyle::ResizeUpRightDownLeft
    );
    assert_eq!(
        DrawingHandleKind::TopCenter.cursor_style(),
        CursorStyle::ResizeUpDown
    );
    assert_eq!(
        DrawingHandleKind::MiddleLeft.cursor_style(),
        CursorStyle::ResizeLeftRight
    );
    assert_eq!(
        DrawingHandleKind::Rotate.cursor_style(),
        CursorStyle::PointingHand
    );
    assert_eq!(
        DrawingHandleKind::Anchor.cursor_style(),
        CursorStyle::PointingHand
    );
}
