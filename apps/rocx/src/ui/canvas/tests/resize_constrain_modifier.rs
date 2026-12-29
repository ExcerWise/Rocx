use gpui_kit::Modifiers;

use super::super::paint::format_rotation_readout;
use super::super::{CanvasRenderFrame, DocumentViewportGeometry, RulerUnit};
use super::super::{
    DrawingHandleKind, DrawingSnapGrid, is_drawing_resize_constrain_modifier,
    is_drawing_rotation_snap_modifier, preview_drawing_drag_constrained,
    snap_drawing_drag_delta_with_origin,
};
use crate::ui::canvas_interaction::DrawingHandleCursorExt;
use gpui_kit::CursorStyle;
use rocx_commands::{EditorSession, SessionConfig};
use rocx_contracts::NodeId;

#[test]
fn resize_constrain_modifier_requires_control_only() {
    assert!(!is_drawing_resize_constrain_modifier(&Modifiers::none()));
    assert!(!is_drawing_resize_constrain_modifier(&Modifiers::shift()));
    assert!(!is_drawing_resize_constrain_modifier(&Modifiers::alt()));
    assert!(!is_drawing_resize_constrain_modifier(&Modifiers::command()));
    assert!(is_drawing_resize_constrain_modifier(&Modifiers::control()));
    let combo = Modifiers {
        control: true,
        alt: true,
        ..Modifiers::none()
    };
    assert!(is_drawing_resize_constrain_modifier(&combo));
}

#[test]
fn rotation_snap_modifier_requires_control_only_and_readout_formats_cleanly() {
    assert!(!is_drawing_rotation_snap_modifier(&Modifiers::none()));
    assert!(!is_drawing_rotation_snap_modifier(&Modifiers::shift()));
    assert!(!is_drawing_rotation_snap_modifier(&Modifiers::alt()));
    assert!(!is_drawing_rotation_snap_modifier(&Modifiers::command()));
    assert!(is_drawing_rotation_snap_modifier(&Modifiers::control()));

    assert_eq!(format_rotation_readout(0.0, false), "0°");
    assert_eq!(format_rotation_readout(360.0, false), "0°");
    assert_eq!(format_rotation_readout(35.0, true), "35°");
    assert_eq!(format_rotation_readout(37.4, false), "37.4°");
    assert_eq!(format_rotation_readout(-15.0, false), "345°");
}

#[test]
fn snapped_drag_delta_with_constrained_preview_preserves_aspect_ratio() {
    let init = kurbo::Rect::new(0.0, 0.0, 200.0, 100.0);
    let snapped = snap_drawing_drag_delta_with_origin(
        init,
        DrawingHandleKind::BottomRight,
        (43.0, 7.0),
        true,
        DrawingSnapGrid {
            origin_pt: (0.0, 0.0),
            spacing_pt: 12.0,
            enabled: true,
            alt_bypass: false,
        },
    );
    let preview =
        preview_drawing_drag_constrained(init, DrawingHandleKind::BottomRight, snapped, true);
    assert!((preview.width() / preview.height() - 2.0).abs() < 1e-9);
    assert!((preview.width() - 240.0).abs() < 1e-9);
    assert!((preview.height() - 120.0).abs() < 1e-9);
}

#[test]
fn canvas_render_frame_hit_tests_and_reports_rotated_handle_cursors() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let layout = session.ensure_layout().unwrap().clone();
    let geom = DocumentViewportGeometry::from_layout(&layout, 1000.0, 1.0, 1.0);
    let unrot = kurbo::Rect::new(100.0, 100.0, 300.0, 200.0);
    let frame = CanvasRenderFrame {
        geometry: geom,
        tiles: Vec::new(),
        active_page_index: 0,
        visible_pages: vec![0],
        selection_rects: Vec::new(),
        caret_rect: None,
        ime_rects: Vec::new(),
        selected_drawing: Some((
            NodeId(42),
            0,
            kurbo::Rect::new(150.0, 50.0, 250.0, 250.0),
            true,
        )),
        selected_drawing_is_shape: false,
        selected_drawing_is_embedded_object: false,
        selected_drawing_crop: rocx_layout::CropRectFraction::default(),
        selected_drawing_rotation_deg: 90.0,
        selected_drawing_unrotated_rect: Some(unrot),
        image_crop_mode: false,
        redaction_area_draw_mode: false,
        table_handles: Vec::new(),
        active_table_id: None,
        ruler_unit: RulerUnit::Inches,
        ruler_drag_guide: None,
        comment_icons: Vec::new(),
        header_footer_overlays: Vec::new(),
        textbox_badges: Vec::new(),
        inspector_highlights: Vec::new(),
        tokens: crate::ui::theme::DocumentSurfaceTokens::for_surface(false, false),
        os_scale: 1.0,
    };

    assert_eq!(
        frame.selected_drawing_frame_rect(),
        Some((NodeId(42), 0, unrot, true))
    );
    assert_eq!(
        frame.hit_test_selected_drawing_handle(0, (250.0 + 18.0, 150.0)),
        Some(DrawingHandleKind::Rotate)
    );
    let top_center = frame.hit_test_selected_drawing_handle(0, (250.0, 150.0));
    assert_eq!(top_center, Some(DrawingHandleKind::TopCenter));
    assert_eq!(
        top_center.unwrap().cursor_style_rotated(90.0),
        CursorStyle::ResizeLeftRight
    );
}

#[test]
fn translate_keystroke_maps_delete_and_backspace_on_windows_and_macos() {
    use crate::keymap_bridge::{KeyDispatch, translate_keystroke};
    use gpui_kit::Keystroke;
    use rocx_commands::{CommandRequest, KeyPlatform};
    use rocx_contracts::CommandId;
    use serde_json::json;

    for platform in [KeyPlatform::Windows, KeyPlatform::MacOs] {
        let del = Keystroke {
            modifiers: Modifiers::none(),
            key: "delete".to_owned(),
            key_char: None,
        };
        assert_eq!(
            translate_keystroke(&del, platform, false),
            KeyDispatch::Shortcut(CommandRequest::new(
                CommandId::new("edit.deleteForward").unwrap(),
                json!({ "unit": "char" }),
            ))
        );
        let bs = Keystroke {
            modifiers: Modifiers::none(),
            key: "backspace".to_owned(),
            key_char: None,
        };
        assert_eq!(
            translate_keystroke(&bs, platform, false),
            KeyDispatch::Shortcut(CommandRequest::new(
                CommandId::new("edit.deleteBackward").unwrap(),
                json!({ "unit": "char" }),
            ))
        );
    }
}
