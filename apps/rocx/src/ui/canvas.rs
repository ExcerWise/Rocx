//! Multi-page document viewport geometry, HiDPI tile painting, interactive canvas surface,
//! overlays, drawing handles, proofing context menu, and interactive rulers.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::{LayoutDirection, LogicalStyledExt as _, POPUP_PRIORITY};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::{
    ScrollableElement as _, Scrollbar, ScrollbarAxis, ScrollbarMode,
};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    A11ySubtreeBuilder, Anchor, AnyElement, App, AppContext as _, BorderStyle, Bounds,
    ClipboardItem, ContentMask, Context, Corners, CursorStyle, Edges, Element, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, FocusHandle, FocusOutEvent, Focusable,
    FontWeight, GlobalElementId, Hsla, InspectorElementId, InteractiveElement as _, IntoElement,
    KeyDownEvent, LayoutId, Modifiers, ModifiersChangedEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PaintQuad, ParentElement as _, PathBuilder, Pixels, Point,
    Render, RenderImage, Role, ScrollDelta, ScrollEvent, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TextAlign, TextRun,
    UTF16Selection, WeakEntity, Window, anchored, canvas, deferred, div, fill, point, px, rgb,
    size,
};
use rocx_commands::{
    CommandError, CommandRequest, EditorSession, MIN_ZOOM, OrderedSelection, PasteMode,
    PathSandbox, slot_descriptor,
};
use rocx_contracts::{
    AuthorColorIndex, CommandId, DocumentViewMode, MarkupFilter, MarkupViewMode, NodeId,
    PageSpreadMode, RevisionId, RulerTabAlignment,
};
use rocx_i18n::{Catalog, Locale, catalog};
use rocx_layout::{
    BlockBox, CaretPosition, CaretRect, CompatibilityProfile, CropRectFraction, DocumentLayout,
    PageCommentAnchor, PageLayout, ResolvedTabStop, SelectionRect, StyleCascade, TabStopAlignment,
    TabStopLeader, TableBox, ThemeCatalog,
};
use rocx_paint_ir::author_markup_color;
use rocx_recovery::DocumentId;
use rocx_review::CommentThread;
use rocx_store::{HeaderFooterKind, OoxmlElement, OoxmlNode, StoryScope};
use serde_json::json;

use crate::a11y_bridge::{
    A11yDocumentSnapshot, build_a11y_document_snapshot, emit_canvas_a11y_children,
};
use crate::chrome_router::{
    ChromeActivationResult, HostChromeRouter, NoopChromeCallbacks, dialog_for_slot,
    localized_command_error,
};
use crate::feature_groups::{FeatureGroup, FeatureVisibility};
use crate::ime_bridge::DocumentImeController;
use crate::keymap_bridge::{
    KeyDispatch, current_key_platform, is_allowed_read_only_dispatch, is_escape_key,
    translate_keystroke_with_keymap, translate_keystroke_with_keymap_and_styles,
};
use crate::native_io::{
    ArboardClipboard, NativeIoError, OsClipboardBackend, paste_from_backend, prepare_paste_command,
    push_session_clipboard_to_backend,
};
use crate::profile::add_and_save_custom_word;
use crate::state::{ActiveDialog, DocumentWindowState, SplitPaneFocus};
use crate::tile_cache::{PlannerPageBounds, ScheduledTile};
use crate::ui::AppWorkspaceView;
use crate::ui::canvas_interaction::DrawingHandleCursorExt as _;
pub use crate::ui::canvas_interaction::{
    CanvasContextMenuSnapshot, CanvasFormClickOutcome, DrawingDragCommitArgs, DrawingHandleKind,
    DrawingHandleLayoutOpts, DrawingHit, DrawingSnapGrid, EquationHit, HeaderFooterCanvasOverlay,
    HeaderFooterPill, HeaderFooterPillAction, InlineFormPickerKind, InlineFormPickerState,
    SafeClickLink, TextBoxCanvasBadge, active_sdt_for_session, apply_canvas_form_click,
    apply_inline_form_picker_choice, apply_inline_form_picker_date, build_context_menu_snapshot,
    click_link_at_page_point, commit_drawing_drag, commit_drawing_drag_constrained,
    commit_drawing_drag_rotated, commit_drawing_rotation_drag, commit_text_move_range,
    compute_header_footer_pill_rects, compute_wheel_zoom, drawing_handle_positions,
    drawing_handle_positions_for_drawing, drawing_handle_positions_for_mode,
    drawing_handle_positions_rotated, execute_header_footer_pill_action,
    expanded_uncropped_drawing_rect, extend_selection_during_drag,
    handle_header_footer_double_click, hit_test_and_select_at_page_point,
    hit_test_drawing_at_page_point, hit_test_drawing_handle, hit_test_drawing_handle_for_drawing,
    hit_test_drawing_handle_for_mode, hit_test_drawing_handle_rotated,
    hit_test_equation_at_page_point, hit_test_header_footer_pill,
    hit_test_sdt_control_at_page_point, hyperlink_at_page_point, is_canvas_read_only,
    is_interactive_form_control_kind, is_legacy_form_control_kind, is_non_zero_rotation,
    is_page_point_inside_active_selection, is_page_point_inside_cached_selection,
    is_text_move_self_drop, normalize_rotation_deg, part_id_to_story_scope, preview_crop_drag,
    preview_crop_drag_rotated, preview_drawing_drag, preview_drawing_drag_constrained,
    preview_drawing_drag_rotated, preview_drawing_rotation_deg, project_text_move_target,
    resolve_safe_click_link, rotate_point_around, sdt_control_center_on_page,
    select_drawing_at_hit, select_paragraph_at_page_point, select_word_at_page_point,
    selected_drawing_crop_fraction, selected_drawing_rect, selected_drawing_rotation_deg,
    selected_drawing_unrotated_rect, selection_supports_text_move,
    snap_drawing_drag_delta_with_origin, snap_point_to_grid, snap_pt_to_grid, today_iso_date,
    try_handle_form_tab_key,
};
use crate::ui::help::{
    HELP_PRIORITY_CONTAINER, HELP_PRIORITY_OVERLAY, HELP_PRIORITY_REGION, HelpHitRegistry,
    HelpTarget, WorkspaceHelpRegion,
};
use crate::ui::slot_widgets::{lucide_15_icon, slot_icon};
use crate::ui::table_handles::{
    TABLE_GRIP_SIZE_PX, TABLE_INSERTER_SIZE_PX, TableHandleKind, TableOverlayHandles,
    TableResizePreview, commit_table_insert, commit_table_resize, commit_table_select_all,
    hit_test_table_handle, hovered_pill_for_table_handle, hovered_table_and_inserter,
    preview_table_resize,
};
use crate::ui::theme::DocumentSurfaceTokens;

/// Vertical gap in points between adjacent page sheets.
pub const PAGE_GAP_PT: f64 = 16.0;
/// Top padding above the first page sheet in points.
pub const PAGE_PADDING_TOP_PT: f64 = 16.0;
/// Bottom padding below the last page sheet in points.
pub const PAGE_PADDING_BOTTOM_PT: f64 = 24.0;
/// Spine gap width in logical pixels between facing pages in Book View.
pub const BOOK_SPINE_GAP_PX: f64 = 2.0;
/// Horizontal/vertical ruler bar thickness in logical GPUI pixels.
pub const RULER_THICKNESS_PX: f64 = 22.0;
/// Overlay vertical/horizontal scrollbar track thickness in logical GPUI pixels.
pub const SCROLLBAR_THICKNESS_PX: f64 = 16.0;
/// Minimum printable body width/height in points preserved during ruler margin drags.
pub const RULER_MIN_BODY_DIM_PT: f64 = 72.0;
/// Minimum section column width in points preserved during ruler column divider drags.
pub const RULER_MIN_COLUMN_WIDTH_PT: f64 = 18.0;
/// Minimum table column width in points preserved during ruler table column drags.
pub const RULER_MIN_TABLE_COL_WIDTH_PT: f64 = 18.0;
/// Minimum table row height in points preserved during vertical ruler row height drags.
pub const RULER_MIN_TABLE_ROW_HEIGHT_PT: f64 = 12.0;
/// Vertical pull-off threshold in logical pixels to delete a dragged tab stop on release.
pub const RULER_TAB_PULL_OFF_THRESHOLD_PX: f64 = 24.0;

const MAX_GUIDE_DASHES: usize = 512;

const BALLOON_PAGE_GAP_PX: f64 = 12.0;
const BALLOON_OUTER_PADDING_PX: f64 = 8.0;
const BALLOON_MIN_WIDTH_PX: f64 = 120.0;
const BALLOON_MAX_WIDTH_PX: f64 = 220.0;
const BALLOON_GAP_PX: f64 = 8.0;
const BALLOON_PREVIEW_MAX_CHARS: usize = 120;
const COMMENT_BORDER_ICON_SIZE_PX: f64 = 24.0;
const COMMENT_BORDER_ICON_GAP_PX: f64 = 4.0;

/// Positioned interactive comment icon placed at the right page border in un-scrolled canvas coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct CanvasCommentIcon {
    /// Comment `w:id` string.
    pub comment_id: String,
    /// Root comment author display name.
    pub author: String,
    /// Single-line whitespace-collapsed preview of the root comment text.
    pub preview_text: String,
    /// Number of descendant replies in this thread.
    pub reply_count: usize,
    /// Whether this comment thread is resolved (`w15:done="1"`).
    pub resolved: bool,
    /// Deterministic reviewer palette index for the root author.
    pub color_index: AuthorColorIndex,
    /// Whether this icon matches `active_comment_id`.
    pub active: bool,
    /// Zero-based page index hosting this comment's start anchor.
    pub page_index: usize,
    /// Vertical anchor coordinate in un-scrolled document content pixels.
    pub anchor_y_px: f64,
    /// Left X coordinate of the icon in un-scrolled document content pixels.
    pub icon_x_px: f64,
    /// Top Y coordinate of the icon in un-scrolled document content pixels.
    pub icon_y_px: f64,
    /// Square icon button size in logical pixels.
    pub icon_size_px: f64,
}

/// Positioned interactive margin comment balloon laid out in un-scrolled canvas coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct CanvasCommentBalloon {
    /// Comment `w:id` string.
    pub comment_id: String,
    /// Root comment author display name.
    pub author: String,
    /// Single-line whitespace-collapsed preview of the root comment text.
    pub preview_text: String,
    /// Number of descendant replies in this thread.
    pub reply_count: usize,
    /// Whether this comment thread is resolved (`w15:done="1"`).
    pub resolved: bool,
    /// Deterministic reviewer palette index for the root author.
    pub color_index: AuthorColorIndex,
    /// Whether this balloon matches `active_comment_id`.
    pub active: bool,
    /// Zero-based page index hosting this comment's start anchor.
    pub page_index: usize,
    /// Vertical anchor coordinate in un-scrolled document content pixels.
    pub anchor_y_px: f64,
    /// Left X coordinate of the card in un-scrolled document content pixels.
    pub card_x_px: f64,
    /// Top Y coordinate of the card in un-scrolled document content pixels.
    pub card_y_px: f64,
    /// Card width in logical pixels.
    pub card_width_px: f64,
    /// Card height in logical pixels.
    pub card_height_px: f64,
}

mod state_cascade;

mod command;

mod key_down;

mod text_drawing_click;

mod pill;

mod picker;

mod layout_margin_comment;
#[cfg(test)]
use self::layout_margin_comment::compute_visible_y_band;
use self::layout_margin_comment::{
    build_book_view_pages, build_grid_view_pages, build_tabs_json_payload, is_continuous_view_mode,
    prepare_page_metrics, safe_clamp_f64, sanitize_viewport_width, sanitize_viewport_zoom,
};
pub use self::layout_margin_comment::{
    is_ruler_read_only, layout_margin_comment_balloons, layout_page_border_comment_icons,
    next_ruler_tab_alignment, ruler_tab_alignment_i18n_key, ruler_tab_alignment_to_stop,
    ruler_tab_alignment_tooltip, ruler_tab_alignment_wire,
};

mod columns_info;
use self::columns_info::{
    classify_canvas_keydown_with_keymap, classify_canvas_shortcut_route,
    dispatch_to_canvas_handling, extract_active_table_info, extract_cleared_tab_positions,
    extract_columns_info, find_element_by_id, page_contains_paragraph,
    should_select_sdt_control_on_canvas_click,
};
pub use self::columns_info::{
    classify_dropped_paths, format_rejected_drops_banner, is_drag_copy_modifier,
    is_drawing_resize_constrain_modifier, is_drawing_rotation_snap_modifier,
    patch_tile_image_in_slices, tab_alignment_wire, tab_leader_wire,
};
pub(crate) use self::columns_info::{
    finish_text_move_drag, try_arm_text_move_drag, update_text_move_drag,
};

mod canvas_context_menu;
pub use self::canvas_context_menu::canvas_accepts_text_input;
use self::canvas_context_menu::{
    add_grammar_menu_items, add_spelling_menu_items, axis_distance_to_band,
    build_canvas_context_menu, cancel_ime_for_gutter_click, compute_drawing_drag_delta,
    execute_canvas_command_on_workspace, form_tab_key_direction, project_drag_target_point,
    push_textbox_badge_elements, resolve_default_paste_shortcut_request, scroll_delta_y,
};
#[cfg(test)]
use self::canvas_context_menu::{apply_gpui_text_fallback, prepare_paste_with_backend};
pub(crate) use self::canvas_context_menu::{
    inject_os_clipboard_if_needed, page_navigation_key, sync_os_clipboard_after_copy,
    visible_textbox_badges_for_page,
};

mod slot_menu_item;
#[cfg(test)]
pub(crate) use self::slot_menu_item::drawing_context_menu_slots;
pub(crate) use self::slot_menu_item::is_canvas_dispatch_allowed;
#[cfg(test)]
use self::slot_menu_item::resolve_a11y_snapshot_for_session;
use self::slot_menu_item::{
    add_drawing_menu_items, add_proofing_menu_items, add_slot_menu_item, add_table_menu_items,
    apply_right_click_hit, clip_rect_to_visible_band, document_canvas_element_id,
    paint_canvas_overlays, paint_canvas_sheets_and_tiles, resolve_a11y_snapshot_cached,
    run_menu_command,
};

mod paint;
#[cfg(test)]
pub(crate) use self::paint::drop_caret_window_bounds_px;
use self::paint::{
    compute_book_spine_seams, compute_hide_whitespace_hairlines, paint_drawing_overlay,
    paint_ruler_drag_overlay, paint_table_inserter_guide, paint_table_resize_overlay,
    paint_text_drop_caret_overlay, rgba8_to_u24,
};
#[cfg(test)]
use self::paint::{crop_bracket_bars, drawing_overlay_band_mask};

mod document_workspace;
#[cfg(test)]
pub(crate) use self::document_workspace::compute_hf_dim_body_rect_pt;
pub use self::document_workspace::render_document_workspace;
#[cfg(test)]
use self::document_workspace::ruler_tab_cycler_element_id;
use self::document_workspace::{
    hf_pill_intersects_visible_band, horizontal_ruler_element_id, page_bounds_in_window,
    page_rect_to_window_bounds, paint_canvas_page_borders, paint_header_footer_dim_veils,
    paint_header_footer_dividers, paint_page_sheet, vertical_ruler_element_id,
};
pub(crate) use self::document_workspace::{
    resolve_pane_ruler_page_index, visible_header_footer_pills_for_page,
};

mod horizontal;
use self::horizontal::{paint_tab_marker, render_horizontal_ruler};

mod ruler;
use self::ruler::render_vertical_ruler;
pub(crate) use self::ruler::resolve_redaction_preview_rects;

/// Measurement units shown on horizontal and vertical rulers.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RulerUnit {
    Inches = 0,
    Centimeters = 1,
}

impl RulerUnit {
    /// Selects US inches for English locale and metric centimeters for metric locales.
    #[must_use]
    pub const fn for_locale(locale: Locale) -> Self {
        match locale {
            Locale::En => Self::Inches,
            _ => Self::Centimeters,
        }
    }

    /// Maps an OS-detected [`MeasurementSystem`](crate::measurement::MeasurementSystem) to inches (Imperial) or centimeters (Metric).
    #[must_use]
    pub const fn from_measurement_system(system: crate::measurement::MeasurementSystem) -> Self {
        match system {
            crate::measurement::MeasurementSystem::Imperial => Self::Inches,
            crate::measurement::MeasurementSystem::Metric => Self::Centimeters,
        }
    }

    /// Typographic points per major ruler division (`72.0` per inch or `72.0 / 2.54` per cm).
    #[must_use]
    pub const fn points_per_major_unit(self) -> f64 {
        match self {
            Self::Inches => 72.0,
            Self::Centimeters => 72.0 / 2.54,
        }
    }

    /// Minor subdivisions per major ruler unit (`8` eighths per inch, `10` mm per cm).
    #[must_use]
    pub const fn subdivisions_per_major_unit(self) -> u32 {
        match self {
            Self::Inches => 8,
            Self::Centimeters => 10,
        }
    }

    /// Short unit suffix rendered in ruler drag readouts.
    #[must_use]
    pub const fn suffix(self) -> &'static str {
        match self {
            Self::Inches => "in",
            Self::Centimeters => "cm",
        }
    }
}

/// Interactive handle currently dragged along the horizontal or vertical ruler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RulerDragHandle {
    FirstLineIndent,
    LeftIndent,
    RightIndent,
    LeftMargin,
    RightMargin,
    ColumnBoundary { col_index: usize },
    TableColumnBoundary { table_id: NodeId, col_index: usize },
    TabStop { index: usize },
    TopMargin,
    BottomMargin,
    TableRowBoundary { row_id: NodeId },
}

impl RulerDragHandle {
    /// Returns `true` when this handle moves along the vertical ruler axis.
    #[must_use]
    pub const fn is_vertical(self) -> bool {
        matches!(
            self,
            Self::TopMargin | Self::BottomMargin | Self::TableRowBoundary { .. }
        )
    }
}

/// Active drag session tracked while dragging a handle on the horizontal or vertical ruler.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RulerDragState {
    pub handle: RulerDragHandle,
    pub pane: SplitPaneFocus,
    pub current_offset_pt: f64,
    pub current_page_pos_pt: f64,
    pub page_screen_left_px: f64,
    pub page_screen_top_px: f64,
    pub start_window_x_px: f64,
    pub start_window_y_px: f64,
    pub delta_y_px: f64,
    pub zoom: f64,
}

#[derive(Debug, Clone)]
pub struct HorizontalRulerContextMenuState {
    pub ruler: RulerState,
    pub tab_stop_index: Option<usize>,
    pub tab_position_pt: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HorizontalRulerDoubleClickAction {
    OpenParagraphIndents,
    OpenPageSetup,
    OpenTabsAt { position_pt: f64 },
}

impl RulerDragState {
    /// Returns `true` when dragging an existing tab stop vertically past the pull-off threshold.
    #[must_use]
    pub fn is_pull_off_delete(self) -> bool {
        matches!(self.handle, RulerDragHandle::TabStop { .. })
            && self.delta_y_px.is_finite()
            && self.delta_y_px.abs() > RULER_TAB_PULL_OFF_THRESHOLD_PX
    }
}

/// Orientation of a live ruler drag guideline rendered over the document page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RulerGuideAxis {
    Vertical = 0,
    Horizontal = 1,
}

/// Live guide line and readout tooltip rendered over the active page during a ruler drag.
#[derive(Debug, Clone, PartialEq)]
pub struct RulerDragGuide {
    pub page_index: usize,
    pub axis: RulerGuideAxis,
    pub pos_pt: f64,
    pub readout: SharedString,
    pub is_pull_off_delete: bool,
}

mod viewport_geometry;
use self::viewport_geometry::PreparedPageMetrics;
pub use self::viewport_geometry::{
    DocumentViewportGeometry, PageViewportRect, RulerSectionColumn, ViewportLayoutConfig,
    ZoomCenterAnchor, capture_viewport_center_anchor, is_zoom_chrome_slot, is_zoom_command_id,
    solve_centered_scroll_offset,
};

/// Multi-column geometry and OOXML `<w:cols>` metadata on the active section band.
#[derive(Debug, Clone, PartialEq)]
pub struct RulerColumnsInfo {
    pub cols: Vec<RulerSectionColumn>,
    pub separator: bool,
    pub bidi: bool,
    pub default_space_pt: f64,
}

/// Active `<w:tbl>` grid column widths extracted for horizontal ruler column dividers.
#[derive(Debug, Clone, PartialEq)]
pub struct RulerTableColumnsInfo {
    pub table_id: NodeId,
    pub left_pt: f64,
    pub col_widths_pt: Vec<f64>,
}

/// Active `<w:tr>` vertical row span extracted for vertical ruler row dividers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RulerTableRowInfo {
    pub row_id: NodeId,
    pub top_pt: f64,
    pub bottom_pt: f64,
}

/// Active horizontal & vertical ruler snapshot derived from the active page and paragraph style.
#[derive(Debug, Clone, PartialEq)]
pub struct RulerState {
    pub unit: RulerUnit,
    pub page_index: usize,
    pub page_width_pt: f64,
    pub page_height_pt: f64,
    pub left_margin_pt: f64,
    pub right_margin_pt: f64,
    pub top_margin_pt: f64,
    pub bottom_margin_pt: f64,
    pub first_line_indent_pt: f64,
    pub hanging_indent_pt: f64,
    pub left_indent_pt: f64,
    pub right_indent_pt: f64,
    pub active_tab_alignment: RulerTabAlignment,
    pub tab_stops: Vec<ResolvedTabStop>,
    pub cleared_tab_positions_twips: Vec<i32>,
    pub columns: Option<RulerColumnsInfo>,
    pub table_columns: Option<RulerTableColumnsInfo>,
    pub table_rows: Vec<RulerTableRowInfo>,
}

/// Paired scheduled tile metadata and resolved cached `RenderImage` passed into GPUI paint.
#[derive(Debug, Clone)]
pub struct PaintTileSlice {
    pub scheduled: ScheduledTile,
    pub image: Option<Arc<RenderImage>>,
}

/// Snapshot passed to [`render_document_workspace`] avoiding borrows during GPUI paint.
#[derive(Clone)]
pub struct DocumentWorkspaceProps {
    pub geometry: DocumentViewportGeometry,
    pub canvas_view: Entity<DocumentCanvasView>,
    pub ruler: Option<RulerState>,
    pub drag_state: Option<RulerDragState>,
    pub horizontal_ruler_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub vertical_ruler_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub active_tab_alignment: RulerTabAlignment,
    pub locale: Locale,
    pub read_only: bool,
    pub show_ruler: bool,
    pub active_page_index: usize,
    pub pane: SplitPaneFocus,
    pub tokens: DocumentSurfaceTokens,
    pub split_bottom_geometry: Option<DocumentViewportGeometry>,
    pub split_secondary_ruler: Option<RulerState>,
    pub split_secondary_page_index: usize,
    pub split_secondary_show_ruler: bool,
    pub help_registry: Option<HelpHitRegistry>,
}

/// Resolved canvas highlight region and tooltip emitted by an edition inspector action.
#[derive(Debug, Clone)]
pub struct CanvasInspectorHighlight {
    pub page_index: usize,
    pub rects_pt: Vec<kurbo::Rect>,
    pub tone: String,
    pub tooltip: String,
    pub primary: bool,
}

/// Latest layout, tiles, and crisp overlay primitives synced into [`DocumentCanvasView`].
#[derive(Debug, Clone)]
pub struct CanvasRenderFrame {
    pub geometry: DocumentViewportGeometry,
    pub tiles: Vec<PaintTileSlice>,
    pub active_page_index: usize,
    pub visible_pages: Vec<usize>,
    pub selection_rects: Vec<SelectionRect>,
    pub caret_rect: Option<CaretRect>,
    pub ime_rects: Vec<SelectionRect>,
    pub selected_drawing: Option<(NodeId, usize, kurbo::Rect, bool)>,
    pub selected_drawing_is_shape: bool,
    pub selected_drawing_is_embedded_object: bool,
    pub selected_drawing_crop: CropRectFraction,
    pub selected_drawing_rotation_deg: f64,
    pub selected_drawing_unrotated_rect: Option<kurbo::Rect>,
    pub image_crop_mode: bool,
    pub redaction_area_draw_mode: bool,
    /// Precomputed direct-canvas table handles for visible editable tables.
    pub table_handles: Vec<TableOverlayHandles>,
    /// Active table enclosing the caret (always displays Select-All grip when editable).
    pub active_table_id: Option<NodeId>,
    /// Active ruler unit used for formatting table resize readout pills.
    pub ruler_unit: RulerUnit,
    /// Live dashed guide line and readout pill painted across the active page during ruler drags.
    pub ruler_drag_guide: Option<RulerDragGuide>,
    /// Interactive right-page-border comment icons positioned outside `PagePaintCache`.
    pub comment_icons: Vec<CanvasCommentIcon>,
    /// Precomputed Header/Footer divider and pill overlays for visible Print Layout pages.
    pub header_footer_overlays: Vec<HeaderFooterCanvasOverlay>,
    /// Non-printing linked-chain and overflow text-box badges (suppressed in Print Preview & PDF).
    pub textbox_badges: Vec<TextBoxCanvasBadge>,
    /// Transient highlight regions and tooltips from an edition inspector (e.g., Quality Inspector).
    pub inspector_highlights: Vec<CanvasInspectorHighlight>,
    pub tokens: DocumentSurfaceTokens,
    pub os_scale: f32,
}

impl CanvasRenderFrame {
    pub(crate) fn drawing_handles_enabled(&self) -> bool {
        !self.selected_drawing_is_embedded_object
    }

    pub(crate) fn selected_drawing_frame_rect(&self) -> Option<(NodeId, usize, kurbo::Rect, bool)> {
        self.selected_drawing
            .map(|(id, p, r, f)| (id, p, self.selected_drawing_unrotated_rect.unwrap_or(r), f))
    }

    pub(crate) fn visible_drawing_handles(
        &self,
        rect: kurbo::Rect,
        is_floating: bool,
    ) -> Vec<(DrawingHandleKind, (f64, f64))> {
        if !self.drawing_handles_enabled() {
            return Vec::new();
        }
        drawing_handle_positions_rotated(
            rect,
            self.selected_drawing_rotation_deg,
            DrawingHandleLayoutOpts {
                is_floating,
                zoom: self.geometry.zoom,
                crop_mode: false,
                is_shape: self.selected_drawing_is_shape,
            },
        )
    }

    pub(crate) fn hit_test_selected_drawing_handle(
        &self,
        page_idx: usize,
        page_pt: (f64, f64),
    ) -> Option<DrawingHandleKind> {
        if !self.drawing_handles_enabled() {
            return None;
        }
        let (_, d_page, rect, is_floating) = self.selected_drawing_frame_rect()?;
        if d_page != page_idx {
            return None;
        }
        hit_test_drawing_handle_rotated(
            rect,
            self.selected_drawing_rotation_deg,
            page_pt,
            DrawingHandleLayoutOpts {
                is_floating,
                zoom: self.geometry.zoom,
                crop_mode: self.image_crop_mode,
                is_shape: self.selected_drawing_is_shape,
            },
        )
    }
}

/// Minimum pointer travel in logical GPUI pixels required to activate text drag-move/copy.
pub const TEXT_MOVE_ACTIVATION_THRESHOLD_PX: f64 = 4.0;
/// Maximum byte size allowed for a single externally dropped file (32 MiB).
pub const MAX_EXTERNAL_DROP_FILE_BYTES: u64 = 32 * 1024 * 1024;

/// Reason an externally dropped path was rejected before state mutation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DroppedPathRejectionReason {
    SandboxBlocked,
    SymlinkRejected,
    NotRegularFile,
    FileTooLarge { size_bytes: u64, max_bytes: u64 },
    UnsupportedExtension,
    IoError,
}

/// Rejected path entry recorded by [`classify_dropped_paths`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectedDroppedPath {
    pub path: PathBuf,
    pub reason: DroppedPathRejectionReason,
    pub detail: String,
}

/// Pure deterministic execution plan produced from externally dropped OS paths.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DroppedPathsPlan {
    pub images: Vec<PathBuf>,
    pub documents: Vec<PathBuf>,
    pub rejected: Vec<RejectedDroppedPath>,
}

enum DroppedFileKind {
    Image(PathBuf),
    Document(PathBuf),
}

/// Active internal selection drag-move / drag-copy state.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TextMoveDragState {
    pub source_story: StoryScope,
    pub source_selection: OrderedSelection,
    pub anchor_page_index: usize,
    pub anchor_page_pt: (f64, f64),
    pub anchor_window_pt_px: (f64, f64),
    pub current_window_pt_px: (f64, f64),
    pub activated: bool,
    pub target_caret: Option<(CaretPosition, CaretRect)>,
    pub copy_mode: bool,
}

/// Outcome of completing a `TextMove` pointer interaction on mouse-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextMoveOutcome {
    CollapsedClick,
    Moved,
    Copied,
    NoOp,
}

#[derive(Debug, Clone)]
enum CanvasPointerDrag {
    TextSelect {
        anchor: CaretPosition,
    },
    TextMove(Box<TextMoveDragState>),
    Drawing {
        drawing_id: NodeId,
        page_index: usize,
        handle: DrawingHandleKind,
        initial_rect: kurbo::Rect,
        unrotated_rect: kurbo::Rect,
        base_rotation_deg: f64,
        start_page_pt: (f64, f64),
        raw_delta_pt: (f64, f64),
        current_delta_pt: (f64, f64),
        is_floating: bool,
        constrain_proportions: bool,
    },
    TableResize {
        table_id: NodeId,
        page_index: usize,
        handle: TableHandleKind,
        handles: Box<TableOverlayHandles>,
        preview: Box<TableResizePreview>,
        start_page_pt: (f64, f64),
        current_page_pt: (f64, f64),
    },
    RedactionArea {
        page_index: usize,
        start_page_pt: (f64, f64),
        current_page_pt: (f64, f64),
    },
}

/// Clamps two page-space points to `(0..=page_w, 0..=page_h)` and returns a normalized rectangle.
#[must_use]
pub(crate) fn normalized_redaction_area_rect(
    start: (f64, f64),
    end: (f64, f64),
    page_size_pt: (f64, f64),
) -> kurbo::Rect {
    let max_w = if page_size_pt.0.is_finite() {
        page_size_pt.0.max(0.0)
    } else {
        0.0
    };
    let max_h = if page_size_pt.1.is_finite() {
        page_size_pt.1.max(0.0)
    } else {
        0.0
    };
    let clamp = |p: (f64, f64)| -> (f64, f64) {
        let x = if p.0.is_finite() { p.0 } else { 0.0 }.clamp(0.0, max_w);
        let y = if p.1.is_finite() { p.1 } else { 0.0 }.clamp(0.0, max_h);
        (x, y)
    };
    let (x0, y0) = clamp(start);
    let (x1, y1) = clamp(end);
    kurbo::Rect::new(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1))
}

/// Interactive document canvas view handling selection, caret, shortcuts, IME, drawings,
/// hyperlinks, proofing context menu, and AccessKit `Role::TextRun` projection.
pub struct DocumentCanvasView {
    workspace: WeakEntity<AppWorkspaceView>,
    pane: SplitPaneFocus,
    focus_handle: FocusHandle,
    frame: Option<CanvasRenderFrame>,
    last_canvas_origin_px: Rc<Cell<(f64, f64)>>,
    caret_visible: bool,
    blink_epoch: u64,
    blink_task: Option<Task<()>>,
    focus_subs: Vec<Subscription>,
    pointer_drag: Option<CanvasPointerDrag>,
    pending_mini_toolbar_on_mouse_up: bool,
    hover_cursor: CursorStyle,
    hovered_table: Option<(usize, NodeId)>,
    hovered_table_inserter: Option<(usize, TableHandleKind)>,
    hovered_hf_target: Option<(usize, HeaderFooterKind)>,
    inline_form_picker: Option<InlineFormPickerState>,
    inline_form_picker_input: Option<Entity<InputState>>,
    context_menu_snapshot: Rc<RefCell<CanvasContextMenuSnapshot>>,
    cached_a11y: Rc<RefCell<Option<A11yCacheEntry>>>,
}

type A11yCacheEntry = (A11ySnapshotCacheKey, (f64, f64), A11yDocumentSnapshot);

#[derive(Debug, Clone, PartialEq, Eq)]
struct A11ySnapshotCacheKey {
    doc_id: DocumentId,
    revision: RevisionId,
    layout_ptr: usize,
    markup_mode: MarkupViewMode,
    markup_filter_hash: u64,
    visible_pages: Vec<usize>,
    anchor: CaretPosition,
    focus: CaretPosition,
    geometry_signature: (u64, u64, u32, usize),
    viewport_config: ViewportLayoutConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CanvasShortcutRoute {
    NewBlank,
    Save,
    NewCommentComposer,
    ActivateSlot(&'static str),
    RunCommand,
}

#[derive(Debug, Clone, PartialEq)]
enum CanvasKeyDownHandling {
    Handle(KeyDispatch),
    LetInputHandlerDeliver,
}

#[cfg(test)]
fn classify_canvas_keydown(
    keystroke: &gpui_kit::Keystroke,
    platform: rocx_commands::KeyPlatform,
    ime_active: bool,
) -> CanvasKeyDownHandling {
    classify_canvas_keydown_with_keymap(
        keystroke,
        platform,
        ime_active,
        &rocx_commands::CustomKeymap::default(),
    )
}

/// Direction of viewport-relative page navigation (`PageUp` / `PageDown`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PageDirection {
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PastePrepareResult {
    Ready,
    FallbackHost,
    Abort,
}

mod input_handler;
mod inspector_callout;

mod canvas_render;
use self::canvas_render::{CanvasOverlayExtras, DrawingRotationPreview, TextDropCaretOverlay};

struct HorizontalRulerArgs {
    pane: SplitPaneFocus,
    ruler: RulerState,
    page_rect: PageViewportRect,
    scroll_x: f64,
    scroll_y: f64,
    zoom: f64,
    drag_state: Option<RulerDragState>,
    horizontal_ruler_bounds: Rc<Cell<Bounds<Pixels>>>,
    tokens: DocumentSurfaceTokens,
}

struct HorizontalRulerPaintSpec<'a> {
    ruler: &'a RulerState,
    page_screen_left: f64,
    zoom: f64,
    drag_state: Option<RulerDragState>,
    tokens: DocumentSurfaceTokens,
}

struct VerticalRulerArgs {
    pane: SplitPaneFocus,
    ruler: RulerState,
    page_rect: PageViewportRect,
    scroll_y: f64,
    zoom: f64,
    drag_state: Option<RulerDragState>,
    vertical_ruler_bounds: Rc<Cell<Bounds<Pixels>>>,
    tokens: DocumentSurfaceTokens,
}

struct VerticalRulerPaintSpec<'a> {
    ruler: &'a RulerState,
    page_rect: PageViewportRect,
    scroll_y: f64,
    zoom: f64,
    drag_state: Option<RulerDragState>,
    tokens: DocumentSurfaceTokens,
}

#[cfg(test)]
mod tests;
