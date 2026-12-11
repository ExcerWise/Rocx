#![forbid(unsafe_code)]

//! Desktop `gpui_kit` cursor adapter and re-exports over [`rocx_app_core::canvas_interaction`].

#[allow(unused_imports)]
pub use rocx_app_core::canvas_interaction::{
    CanvasContextMenuSnapshot, CanvasFormClickOutcome, ContextMenuComplianceDiagnostic,
    ContextMenuRuleDiagnostic, DrawingHandleKind, DrawingHit, DrawingSnapGrid, EquationHit,
    HandleCursorKind, HeaderFooterCanvasOverlay, HeaderFooterPill, HeaderFooterPillAction,
    InlineFormPickerKind, InlineFormPickerState, SafeClickLink, SubDocumentHit,
    TextBoxCanvasBadge, WHEEL_ZOOM_STEP, active_sdt_for_session, apply_canvas_form_click,
    apply_inline_form_picker_choice, apply_inline_form_picker_date, build_context_menu_snapshot,
    click_link_at_page_point, commit_drawing_drag, commit_text_move_range,
    compute_header_footer_pill_rects, compute_textbox_badge_geometry, compute_wheel_zoom,
    drawing_handle_positions, drawing_handle_positions_for_drawing,
    drawing_handle_positions_for_mode, execute_header_footer_pill_action,
    expanded_uncropped_drawing_rect, extend_selection_during_drag, extract_visible_textbox_badges,
    handle_header_footer_double_click, hit_test_and_select_at_page_point,
    hit_test_drawing_at_page_point, hit_test_drawing_handle, hit_test_drawing_handle_for_drawing,
    hit_test_drawing_handle_for_mode, hit_test_equation_at_page_point,
    hit_test_header_footer_pill, hit_test_scope_for_story, hit_test_sdt_control_at_page_point,
    hit_test_subdocument_at_page_point, hyperlink_at_page_point, is_canvas_read_only,
    is_comment_authored_by_current_user, is_interactive_form_control_kind,
    is_legacy_form_control_kind, is_page_point_inside_active_selection,
    is_page_point_inside_cached_selection, is_text_move_self_drop, part_id_to_story_scope,
    preview_crop_drag, preview_drawing_drag, project_text_move_target, resolve_safe_click_link,
    sdt_control_center_on_page, select_drawing_at_hit, select_paragraph_at_page_point,
    select_subdocument_at_hit, select_word_at_page_point, selected_drawing_crop_fraction,
    selected_drawing_rect, selection_supports_text_move, snap_drawing_drag_delta_with_origin,
    snap_point_to_grid, snap_pt_to_grid, today_iso_date, try_handle_form_tab_key,
};
pub(crate) use rocx_app_core::canvas_interaction::find_inline_spacer_in_page;
#[cfg(test)]
#[allow(unused_imports)]
pub use rocx_app_core::canvas_interaction::{
    preview_drawing_drag_snapped, snap_drawing_drag_delta,
};
#[cfg(test)]
pub(crate) use rocx_app_core::canvas_interaction::find_hyperlink_in_element_for_test;

/// Desktop GPUI pointer cursor mapping for [`DrawingHandleKind`].
pub trait DrawingHandleCursorExt {
    /// Returns the appropriate `gpui_kit::CursorStyle` for this drawing handle.
    fn cursor_style(self) -> gpui_kit::CursorStyle;
}

impl DrawingHandleCursorExt for DrawingHandleKind {
    fn cursor_style(self) -> gpui_kit::CursorStyle {
        match self.cursor_kind() {
            HandleCursorKind::ResizeUpLeftDownRight => gpui_kit::CursorStyle::ResizeUpLeftDownRight,
            HandleCursorKind::ResizeUpRightDownLeft => gpui_kit::CursorStyle::ResizeUpRightDownLeft,
            HandleCursorKind::ResizeUpDown => gpui_kit::CursorStyle::ResizeUpDown,
            HandleCursorKind::ResizeLeftRight => gpui_kit::CursorStyle::ResizeLeftRight,
            HandleCursorKind::PointingHand => gpui_kit::CursorStyle::PointingHand,
        }
    }
}

#[cfg(test)]
mod tests {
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
}
