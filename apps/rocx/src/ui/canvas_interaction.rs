#![forbid(unsafe_code)]

//! Desktop `gpui_kit` cursor adapter and re-exports over [`rocx_app_core::canvas_interaction`].

#[cfg(test)]
pub(crate) use rocx_app_core::canvas_interaction::find_hyperlink_in_element_for_test;
pub(crate) use rocx_app_core::canvas_interaction::find_inline_spacer_in_page;
#[allow(unused_imports)]
pub use rocx_app_core::canvas_interaction::{
    CanvasContextMenuSnapshot, CanvasFormClickOutcome, ContextMenuComplianceDiagnostic,
    ContextMenuRuleDiagnostic, DrawingDragCommitArgs, DrawingHandleKind, DrawingHandleLayoutOpts,
    DrawingHit, DrawingSnapGrid, EquationHit,
    HandleCursorKind, HeaderFooterCanvasOverlay, HeaderFooterPill, HeaderFooterPillAction,
    InlineFormPickerKind, InlineFormPickerState, ROTATION_SNAP_STEP_DEG, SafeClickLink,
    SubDocumentHit, TextBoxCanvasBadge, WHEEL_ZOOM_STEP, active_sdt_for_session,
    apply_canvas_form_click, apply_inline_form_picker_choice, apply_inline_form_picker_date,
    build_context_menu_snapshot, click_link_at_page_point, commit_drawing_drag,
    commit_drawing_drag_constrained, commit_drawing_drag_rotated, commit_drawing_rotation_drag,
    commit_text_move_range,
    compute_header_footer_pill_rects, compute_textbox_badge_geometry, compute_wheel_zoom,
    drawing_handle_positions, drawing_handle_positions_for_drawing,
    drawing_handle_positions_for_mode, drawing_handle_positions_rotated,
    execute_header_footer_pill_action,
    expanded_uncropped_drawing_rect, extend_selection_during_drag, extract_visible_textbox_badges,
    handle_header_footer_double_click, hit_test_and_select_at_page_point,
    hit_test_drawing_at_page_point, hit_test_drawing_handle, hit_test_drawing_handle_for_drawing,
    hit_test_drawing_handle_for_mode, hit_test_drawing_handle_rotated,
    hit_test_equation_at_page_point, hit_test_header_footer_pill,
    hit_test_scope_for_story, hit_test_sdt_control_at_page_point,
    hit_test_subdocument_at_page_point, hyperlink_at_page_point, is_canvas_read_only,
    is_comment_authored_by_current_user, is_interactive_form_control_kind,
    is_legacy_form_control_kind, is_non_zero_rotation, is_page_point_inside_active_selection,
    is_page_point_inside_cached_selection, is_text_move_self_drop, normalize_rotation_deg,
    part_id_to_story_scope, preview_crop_drag, preview_crop_drag_rotated, preview_drawing_drag,
    preview_drawing_drag_constrained, preview_drawing_drag_rotated, preview_drawing_rotation_deg,
    project_text_move_target, resolve_safe_click_link, rotate_point_around, rotate_vec,
    rotated_aabb_size, rotation_deg_to_60k, sdt_control_center_on_page,
    select_drawing_at_hit, select_paragraph_at_page_point, select_subdocument_at_hit,
    select_word_at_page_point, selected_drawing_crop_fraction, selected_drawing_rect,
    selected_drawing_rotation_deg, selected_drawing_unrotated_rect, selection_supports_text_move,
    snap_drawing_drag_delta_with_origin, snap_point_to_grid, snap_pt_to_grid, snap_rotation_deg,
    today_iso_date, try_handle_form_tab_key,
};
#[cfg(test)]
#[allow(unused_imports)]
pub use rocx_app_core::canvas_interaction::{
    preview_drawing_drag_snapped, snap_drawing_drag_delta,
};

/// Desktop GPUI pointer cursor mapping for [`DrawingHandleKind`].
pub trait DrawingHandleCursorExt {
    /// Returns the appropriate `gpui_kit::CursorStyle` for this drawing handle.
    #[cfg(test)]
    fn cursor_style(self) -> gpui_kit::CursorStyle;
    /// Returns the appropriate `gpui_kit::CursorStyle` rotated by `rotation_deg`.
    fn cursor_style_rotated(self, rotation_deg: f64) -> gpui_kit::CursorStyle;
}

impl DrawingHandleCursorExt for DrawingHandleKind {
    #[cfg(test)]
    fn cursor_style(self) -> gpui_kit::CursorStyle {
        match self.cursor_kind() {
            HandleCursorKind::ResizeUpLeftDownRight => gpui_kit::CursorStyle::ResizeUpLeftDownRight,
            HandleCursorKind::ResizeUpRightDownLeft => gpui_kit::CursorStyle::ResizeUpRightDownLeft,
            HandleCursorKind::ResizeUpDown => gpui_kit::CursorStyle::ResizeUpDown,
            HandleCursorKind::ResizeLeftRight => gpui_kit::CursorStyle::ResizeLeftRight,
            HandleCursorKind::PointingHand => gpui_kit::CursorStyle::PointingHand,
        }
    }

    fn cursor_style_rotated(self, rotation_deg: f64) -> gpui_kit::CursorStyle {
        match self.cursor_kind_rotated(rotation_deg) {
            HandleCursorKind::ResizeUpLeftDownRight => gpui_kit::CursorStyle::ResizeUpLeftDownRight,
            HandleCursorKind::ResizeUpRightDownLeft => gpui_kit::CursorStyle::ResizeUpRightDownLeft,
            HandleCursorKind::ResizeUpDown => gpui_kit::CursorStyle::ResizeUpDown,
            HandleCursorKind::ResizeLeftRight => gpui_kit::CursorStyle::ResizeLeftRight,
            HandleCursorKind::PointingHand => gpui_kit::CursorStyle::PointingHand,
        }
    }
}

#[cfg(test)]
mod tests;
