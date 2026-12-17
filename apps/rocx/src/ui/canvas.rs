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
    CanvasContextMenuSnapshot, CanvasFormClickOutcome, DrawingHandleKind, DrawingHit,
    DrawingSnapGrid, EquationHit, HeaderFooterCanvasOverlay, HeaderFooterPill,
    HeaderFooterPillAction, InlineFormPickerKind, InlineFormPickerState, SafeClickLink,
    TextBoxCanvasBadge, active_sdt_for_session, apply_canvas_form_click,
    apply_inline_form_picker_choice, apply_inline_form_picker_date, build_context_menu_snapshot,
    click_link_at_page_point, commit_drawing_drag, commit_text_move_range,
    compute_header_footer_pill_rects, compute_wheel_zoom, drawing_handle_positions,
    drawing_handle_positions_for_drawing, drawing_handle_positions_for_mode,
    execute_header_footer_pill_action, expanded_uncropped_drawing_rect,
    extend_selection_during_drag, handle_header_footer_double_click,
    hit_test_and_select_at_page_point, hit_test_drawing_at_page_point, hit_test_drawing_handle,
    hit_test_drawing_handle_for_drawing, hit_test_drawing_handle_for_mode,
    hit_test_equation_at_page_point, hit_test_header_footer_pill,
    hit_test_sdt_control_at_page_point, hyperlink_at_page_point, is_canvas_read_only,
    is_interactive_form_control_kind, is_legacy_form_control_kind,
    is_page_point_inside_active_selection, is_page_point_inside_cached_selection,
    is_text_move_self_drop, part_id_to_story_scope, preview_crop_drag, preview_drawing_drag,
    project_text_move_target, resolve_safe_click_link, sdt_control_center_on_page,
    select_drawing_at_hit, select_paragraph_at_page_point, select_word_at_page_point,
    selected_drawing_crop_fraction, selected_drawing_rect, selection_supports_text_move,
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
            Locale::Ar
            | Locale::De
            | Locale::Es
            | Locale::Fr
            | Locale::He
            | Locale::Hi
            | Locale::Id
            | Locale::Ja
            | Locale::Ko
            | Locale::Pl
            | Locale::PtBr
            | Locale::Ru
            | Locale::Tr
            | Locale::ZhCn => Self::Centimeters,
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

/// Viewport layout options controlling spread arrangement, Hide Whitespace, and UI direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ViewportLayoutConfig {
    pub spread_mode: PageSpreadMode,
    pub hide_whitespace: bool,
    pub is_rtl: bool,
    pub forced_columns: Option<usize>,
}

/// Laid-out position and size of one page inside un-scrolled document content coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageViewportRect {
    pub page_index: usize,
    pub width_pt: f64,
    pub height_pt: f64,
    pub screen_x_px: f64,
    pub screen_y_px: f64,
    pub screen_width_px: f64,
    pub screen_height_px: f64,
    /// Top visible vertical coordinate in page points (`0.0` unless Hide Whitespace is active).
    pub visible_y_min_pt: f64,
    /// Bottom visible vertical coordinate in page points (`height_pt` unless Hide Whitespace is active).
    pub visible_y_max_pt: f64,
    /// True when placed on the left side of a Book View facing spread.
    pub is_book_left: bool,
    /// True when placed on the right side of a Book View facing spread.
    pub is_book_right: bool,
}

/// Centered multi-page geometry and bidirectional `(page_index, page_pt) <-> window_pt` transforms.
#[derive(Debug, Clone, PartialEq)]
pub struct DocumentViewportGeometry {
    pub pages: Vec<PageViewportRect>,
    pub total_width_px: f64,
    pub total_height_px: f64,
    pub zoom: f64,
    pub scale_factor: f32,
    pub config: ViewportLayoutConfig,
    pub view_mode: DocumentViewMode,
}

struct PreparedPageMetrics {
    page_index: usize,
    display_page_number: u32,
    width_pt: f64,
    height_pt: f64,
    screen_w: f64,
    screen_h: f64,
    vis_y_min_pt: f64,
    vis_y_max_pt: f64,
}

impl DocumentViewportGeometry {
    /// Computes centered vertical page flow from `layout` at `zoom` and `viewport_width_px`.
    #[must_use]
    pub fn from_layout(
        layout: &DocumentLayout,
        viewport_width_px: f64,
        zoom: f64,
        scale_factor: f32,
    ) -> Self {
        Self::from_layout_with_config(
            layout,
            viewport_width_px,
            zoom,
            scale_factor,
            ViewportLayoutConfig::default(),
        )
    }

    /// Computes 1D/2D page flow from `layout` using `config` (`SinglePage`, `MultiPage`, `BookView`, `hide_whitespace`, `is_rtl`).
    #[must_use]
    pub fn from_layout_with_config(
        layout: &DocumentLayout,
        viewport_width_px: f64,
        zoom: f64,
        scale_factor: f32,
        config: ViewportLayoutConfig,
    ) -> Self {
        let safe_zoom = sanitize_viewport_zoom(zoom);
        let safe_vp_w = sanitize_viewport_width(viewport_width_px);
        let is_continuous = is_continuous_view_mode(layout.view_mode);
        let effective_config = if is_continuous {
            ViewportLayoutConfig {
                spread_mode: PageSpreadMode::SinglePage,
                hide_whitespace: false,
                forced_columns: None,
                ..config
            }
        } else {
            config
        };
        let hide_ws = !is_continuous
            && effective_config.hide_whitespace
            && effective_config.spread_mode == PageSpreadMode::SinglePage
            && effective_config.forced_columns.unwrap_or(1) == 1;

        if layout.pages.is_empty() {
            return Self {
                pages: Vec::new(),
                total_width_px: safe_vp_w,
                total_height_px: PAGE_PADDING_TOP_PT + PAGE_PADDING_BOTTOM_PT,
                zoom: safe_zoom,
                scale_factor,
                config: effective_config,
                view_mode: layout.view_mode,
            };
        }

        let metrics = prepare_page_metrics(layout, safe_zoom, hide_ws);
        let side_padding = if layout.view_mode == DocumentViewMode::WebLayout {
            0.0
        } else {
            16.0 * safe_zoom
        };
        let gap_px = PAGE_GAP_PT * safe_zoom;

        let (pages, total_width_px, total_height_px) =
            if !is_continuous && effective_config.spread_mode == PageSpreadMode::BookView {
                build_book_view_pages(
                    &metrics,
                    safe_vp_w,
                    safe_zoom,
                    side_padding,
                    gap_px,
                    effective_config.is_rtl,
                )
            } else {
                build_grid_view_pages(
                    &metrics,
                    safe_vp_w,
                    safe_zoom,
                    side_padding,
                    gap_px,
                    hide_ws,
                    effective_config,
                )
            };

        Self {
            pages,
            total_width_px,
            total_height_px,
            zoom: safe_zoom,
            scale_factor,
            config: effective_config,
            view_mode: layout.view_mode,
        }
    }

    /// Returns `true` when Hide Whitespace vertical clipping is actively applied.
    #[must_use]
    pub const fn is_hide_whitespace_active(&self) -> bool {
        !is_continuous_view_mode(self.view_mode)
            && self.config.hide_whitespace
            && matches!(self.config.spread_mode, PageSpreadMode::SinglePage)
            && matches!(self.config.forced_columns, None | Some(1))
    }

    /// Returns `true` when page sheet drop shadows should paint (`PrintLayout` without Hide Whitespace).
    #[must_use]
    pub const fn shows_sheet_shadow(&self) -> bool {
        !self.is_hide_whitespace_active() && !is_continuous_view_mode(self.view_mode)
    }

    /// Projects viewport page rects to inputs for [`crate::tile_cache::plan_visible_tiles`].
    #[must_use]
    pub fn planner_pages(&self) -> Vec<PlannerPageBounds> {
        self.pages
            .iter()
            .map(|p| PlannerPageBounds {
                page_index: p.page_index,
                width_pt: p.width_pt,
                height_pt: p.height_pt,
                content_x_px: p.screen_x_px,
                content_y_px: p.screen_y_px,
                content_width_px: p.screen_width_px,
                content_height_px: p.screen_height_px,
                visible_y_min_pt: p.visible_y_min_pt,
                visible_y_max_pt: p.visible_y_max_pt,
            })
            .collect()
    }

    /// Returns content-space rect for `page_index`.
    #[must_use]
    pub fn page_screen_rect(&self, page_index: usize) -> Option<&PageViewportRect> {
        self.pages
            .get(page_index)
            .filter(|p| p.page_index == page_index)
            .or_else(|| self.pages.iter().find(|p| p.page_index == page_index))
    }

    /// Converts a GPUI window coordinate into `(page_index, (x_pt, y_pt))` using `viewport_origin_px` and GPUI `scroll_offset_px`.
    #[must_use]
    pub fn window_to_page_point(
        &self,
        viewport_origin_px: (f64, f64),
        scroll_offset_px: (f64, f64),
        window_pt: (f64, f64),
    ) -> Option<(usize, (f64, f64))> {
        let content_x = window_pt.0 - viewport_origin_px.0 - scroll_offset_px.0;
        let content_y = window_pt.1 - viewport_origin_px.1 - scroll_offset_px.1;
        let page = self.pages.iter().find(|p| {
            content_x >= p.screen_x_px
                && content_x <= p.screen_x_px + p.screen_width_px
                && content_y >= p.screen_y_px
                && content_y <= p.screen_y_px + p.screen_height_px
        })?;
        let x_pt = (content_x - page.screen_x_px) / self.zoom;
        let y_pt = page.visible_y_min_pt + (content_y - page.screen_y_px) / self.zoom;
        Some((page.page_index, (x_pt, y_pt)))
    }

    /// Projects a GPUI window coordinate onto `page_index`, optionally clamping to sheet bounds.
    #[must_use]
    pub fn project_window_point_to_page(
        &self,
        viewport_origin_px: (f64, f64),
        scroll_offset_px: (f64, f64),
        page_index: usize,
        window_pt: (f64, f64),
        clamp_to_page: bool,
    ) -> Option<(f64, f64)> {
        let page = self.page_screen_rect(page_index)?;
        let content_x = window_pt.0 - viewport_origin_px.0 - scroll_offset_px.0;
        let content_y = window_pt.1 - viewport_origin_px.1 - scroll_offset_px.1;
        let mut x_pt = (content_x - page.screen_x_px) / self.zoom;
        let mut y_pt = page.visible_y_min_pt + (content_y - page.screen_y_px) / self.zoom;
        if clamp_to_page {
            x_pt = x_pt.clamp(0.0, page.width_pt);
            y_pt = y_pt.clamp(page.visible_y_min_pt, page.visible_y_max_pt);
        }
        Some((x_pt, y_pt))
    }

    /// Maps `window_pt` onto the hovered page or clamps onto the 2D nearest page sheet.
    #[must_use]
    pub fn window_to_nearest_page_point(
        &self,
        viewport_origin_px: (f64, f64),
        scroll_offset_px: (f64, f64),
        window_pt: (f64, f64),
    ) -> Option<(usize, (f64, f64))> {
        if let Some(exact) =
            self.window_to_page_point(viewport_origin_px, scroll_offset_px, window_pt)
        {
            return Some(exact);
        }
        let content_x = window_pt.0 - viewport_origin_px.0 - scroll_offset_px.0;
        let content_y = window_pt.1 - viewport_origin_px.1 - scroll_offset_px.1;
        let nearest = self.pages.iter().min_by(|a, b| {
            let ax = axis_distance_to_band(content_x, a.screen_x_px, a.screen_width_px);
            let ay = axis_distance_to_band(content_y, a.screen_y_px, a.screen_height_px);
            let bx = axis_distance_to_band(content_x, b.screen_x_px, b.screen_width_px);
            let by = axis_distance_to_band(content_y, b.screen_y_px, b.screen_height_px);
            let da_sq = ax * ax + ay * ay;
            let db_sq = bx * bx + by * by;
            da_sq
                .total_cmp(&db_sq)
                .then_with(|| ay.total_cmp(&by))
                .then_with(|| a.page_index.cmp(&b.page_index))
        })?;
        let pt = self.project_window_point_to_page(
            viewport_origin_px,
            scroll_offset_px,
            nearest.page_index,
            window_pt,
            true,
        )?;
        Some((nearest.page_index, pt))
    }

    /// Converts `(page_index, (x_pt, y_pt))` back into GPUI window coordinates.
    #[must_use]
    pub fn page_to_window_point(
        &self,
        viewport_origin_px: (f64, f64),
        scroll_offset_px: (f64, f64),
        page_index: usize,
        page_pt: (f64, f64),
    ) -> Option<(f64, f64)> {
        let page = self.page_screen_rect(page_index)?;
        let wx =
            viewport_origin_px.0 + scroll_offset_px.0 + page.screen_x_px + page_pt.0 * self.zoom;
        let wy = viewport_origin_px.1
            + scroll_offset_px.1
            + page.screen_y_px
            + (page_pt.1 - page.visible_y_min_pt) * self.zoom;
        Some((wx, wy))
    }
}

/// Visual horizontal slice of one section column on the active page in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RulerSectionColumn {
    pub x0_pt: f64,
    pub x1_pt: f64,
}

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
    pub image_crop_mode: bool,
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
    pub tokens: DocumentSurfaceTokens,
    pub os_scale: f32,
}

impl CanvasRenderFrame {
    pub(crate) fn drawing_handles_enabled(&self) -> bool {
        !self.selected_drawing_is_embedded_object
    }

    pub(crate) fn visible_drawing_handles(
        &self,
        rect: kurbo::Rect,
        is_floating: bool,
    ) -> Vec<(DrawingHandleKind, (f64, f64))> {
        if !self.drawing_handles_enabled() {
            return Vec::new();
        }
        drawing_handle_positions_for_drawing(
            rect,
            is_floating,
            self.geometry.zoom,
            false,
            self.selected_drawing_is_shape,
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
        let (_, d_page, rect, is_floating) = self.selected_drawing?;
        if d_page != page_idx {
            return None;
        }
        hit_test_drawing_handle_for_drawing(
            rect,
            is_floating,
            page_pt,
            self.geometry.zoom,
            self.image_crop_mode,
            self.selected_drawing_is_shape,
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
        start_page_pt: (f64, f64),
        current_delta_pt: (f64, f64),
        is_floating: bool,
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

impl Focusable for DocumentCanvasView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl DocumentCanvasView {
    fn render_textbox_badge_overlays(&self, frame: &CanvasRenderFrame) -> Vec<AnyElement> {
        if frame.textbox_badges.is_empty()
            || matches!(
                frame.geometry.view_mode,
                DocumentViewMode::PrintPreview | DocumentViewMode::ReadMode
            )
        {
            return Vec::new();
        }
        let z = frame.geometry.zoom.max(0.1);
        let pane_tag = if self.pane == SplitPaneFocus::Bottom {
            "-bottom"
        } else {
            ""
        };
        let mut out = Vec::new();
        for &page_index in &frame.visible_pages {
            let Some(page) = frame.geometry.page_screen_rect(page_index) else {
                continue;
            };
            for badge in visible_textbox_badges_for_page(frame, page) {
                push_textbox_badge_elements(frame, page, &badge, pane_tag, z, &mut out);
            }
        }
        out
    }

    fn select_comment_balloon(&mut self, comment_id: &str, cx: &mut Context<Self>) {
        let _ = self.workspace.update(cx, |ws, ws_cx| {
            ws.select_comment_and_open_pane(comment_id, ws_cx);
        });
        cx.notify();
    }

    fn render_comment_icon_overlays(
        &self,
        frame: &CanvasRenderFrame,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if frame.comment_icons.is_empty() {
            return Vec::new();
        }
        let locale = self
            .workspace
            .upgrade()
            .map_or(Locale::En, |ws| ws.read(cx).state.session.locale());
        let cat = catalog(locale);
        frame
            .comment_icons
            .iter()
            .map(|icon| self.render_single_comment_icon(icon, cat, cx))
            .collect()
    }

    fn render_single_comment_icon(
        &self,
        icon: &CanvasCommentIcon,
        cat: &Catalog,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accent_rgba = author_markup_color(icon.color_index);
        let accent_u24 = rgba8_to_u24(accent_rgba);
        let author_label = if icon.author.trim().is_empty() {
            cat.translate("comments.unknown")
        } else {
            icon.author.clone()
        };
        let mut tip = if icon.preview_text.is_empty() {
            author_label
        } else {
            format!("{author_label}: {}", icon.preview_text)
        };
        if icon.reply_count > 0 {
            let reply_badge = cat
                .format(
                    "review.replyCount",
                    &[("count", &icon.reply_count.to_string())],
                )
                .unwrap_or_else(|_| icon.reply_count.to_string());
            tip.push_str(&format!(" ({reply_badge})"));
        }
        let cid_click = icon.comment_id.clone();
        let glyph = if icon.resolved {
            IconName::MessageSquareCheck
        } else {
            IconName::MessageSquare
        };
        let icon_id = if self.pane == SplitPaneFocus::Bottom {
            format!("comment-border-icon-{}-bottom", icon.comment_id)
        } else {
            format!("comment-border-icon-{}", icon.comment_id)
        };

        let mut marker = div()
            .id(SharedString::from(icon_id))
            .absolute()
            .left(px(icon.icon_x_px as f32))
            .top(px(icon.icon_y_px as f32))
            .w(px(icon.icon_size_px as f32))
            .h(px(icon.icon_size_px as f32))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .cursor(CursorStyle::PointingHand)
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    view.select_comment_balloon(&cid_click, cx);
                }),
            );

        if icon.active {
            marker = marker
                .bg(rgb(accent_u24))
                .border_2()
                .border_color(rgb(accent_u24))
                .child(
                    lucide_15_icon(glyph)
                        .size(px(14.0))
                        .text_color(rgb(0xFFFFFF)),
                );
        } else {
            marker = marker
                .bg(cx.theme().popover)
                .border_1()
                .border_color(rgb(accent_u24))
                .hover(|s| s.bg(cx.theme().secondary))
                .when(icon.resolved, |d| d.opacity(0.7))
                .child(
                    lucide_15_icon(glyph)
                        .size(px(14.0))
                        .text_color(rgb(accent_u24)),
                );
        }
        marker.into_any_element()
    }

    fn apply_ime_bridge_update(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        op: impl FnOnce(&mut rocx_commands::EditorSession) -> Result<bool, rocx_commands::CommandError>,
    ) {
        let changed = self
            .workspace
            .update(cx, |ws, ws_cx| {
                ws.mini_toolbar.on_typing();
                match op(&mut ws.state.session) {
                    Ok(true) => {
                        ws.invalidate_document_caches();
                        ws.ensure_caret_visible();
                        ws_cx.notify();
                        true
                    }
                    Ok(false) => false,
                    Err(err) => {
                        ws.state.chrome.last_status_banner = Some(err.to_string());
                        ws_cx.notify();
                        false
                    }
                }
            })
            .unwrap_or(false);
        if changed {
            self.notify_ime_and_selection(window, cx);
            cx.notify();
        }
    }
}

impl EntityInputHandler for DocumentCanvasView {
    fn accepts_text_input(&self, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(ws) = self.workspace.upgrade() else {
            return false;
        };
        canvas_accepts_text_input(&ws.read(cx).state.session)
    }

    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let ws = self.workspace.upgrade()?;
        DocumentImeController::text_for_range(
            &ws.read(cx).state.session,
            range_utf16,
            adjusted_range,
        )
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let ws = self.workspace.upgrade()?;
        DocumentImeController::selected_text_range(&ws.read(cx).state.session)
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed = self
            .workspace
            .update(cx, |ws, ws_cx| {
                let ok = DocumentImeController::set_selected_text_range(
                    &mut ws.state.session,
                    range_utf16,
                );
                if ok {
                    ws_cx.notify();
                }
                ok
            })
            .unwrap_or(false);
        if changed {
            self.notify_ime_and_selection(window, cx);
            cx.notify();
        }
    }

    fn text_length_utf16(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        let ws = self.workspace.upgrade()?;
        DocumentImeController::text_length_utf16(&ws.read(cx).state.session)
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let ws = self.workspace.upgrade()?;
        DocumentImeController::marked_text_range(&ws.read(cx).state.session)
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_ime_bridge_update(window, cx, DocumentImeController::unmark_text);
    }

    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_read_only_workspace(cx) {
            return;
        }
        let handled = self
            .workspace
            .update(cx, |ws, ws_cx| {
                let mut backend = ArboardClipboard;
                let mode = ws.state.settings.default_paste_mode.to_paste_mode();
                match paste_from_backend(&mut ws.state.session, mode, &mut backend) {
                    Ok(outcome) => {
                        if outcome.changed {
                            ws.invalidate_document_caches();
                            ws_cx.notify();
                        }
                        true
                    }
                    Err(NativeIoError::ClipboardUnavailable(_)) => false,
                    Err(err) => {
                        ws.state.chrome.last_status_banner = Some(err.to_string());
                        ws_cx.notify();
                        true
                    }
                }
            })
            .unwrap_or(false);

        if handled {
            self.notify_ime_and_selection(window, cx);
            cx.notify();
            return;
        }
        if let Some(text) = item.text() {
            self.replace_text_in_range(None, &text, window, cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only_workspace(cx) {
            return;
        }
        self.apply_ime_bridge_update(window, cx, |session| {
            DocumentImeController::replace_text_in_range(session, range, text)
        });
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only_workspace(cx) {
            return;
        }
        self.apply_ime_bridge_update(window, cx, |session| {
            DocumentImeController::replace_and_mark_text_in_range(
                session,
                range_utf16,
                new_text,
                new_selected_range,
            )
        });
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let geom = self.frame.as_ref()?.geometry.clone();
        self.workspace
            .update(cx, |ws, _| {
                DocumentImeController::bounds_for_range(
                    &mut ws.state.session,
                    &geom,
                    range_utf16,
                    element_bounds,
                    (0.0, 0.0),
                )
            })
            .ok()
            .flatten()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let geom = self.frame.as_ref()?.geometry.clone();
        let origin = self.last_canvas_origin_px.get();
        let element_bounds = Bounds {
            origin: gpui_kit::point(px(origin.0 as f32), px(origin.1 as f32)),
            size: size(
                px(geom.total_width_px.max(1.0) as f32),
                px(geom.total_height_px.max(1.0) as f32),
            ),
        };
        self.workspace
            .update(cx, |ws, _| {
                DocumentImeController::character_index_for_point(
                    &mut ws.state.session,
                    &geom,
                    point,
                    element_bounds,
                    (0.0, 0.0),
                )
            })
            .ok()
            .flatten()
    }
}

impl DocumentCanvasView {
    fn build_text_drop_caret_overlay(&self, cx: &App) -> Option<TextDropCaretOverlay> {
        let CanvasPointerDrag::TextMove(drag) = self.pointer_drag.as_ref()? else {
            return None;
        };
        if !drag.activated {
            return None;
        }
        let (target_pos, caret) = drag.target_caret.as_ref()?;
        let ws_ent = self.workspace.upgrade()?;
        let session = &ws_ent.read(cx).state.session;
        if is_text_move_self_drop(
            session,
            &drag.source_story,
            &drag.source_selection,
            target_pos,
            drag.copy_mode,
        ) {
            return None;
        }
        let key = if drag.copy_mode {
            "canvas.dragCopyTooltip"
        } else {
            "canvas.dragMoveTooltip"
        };
        let tooltip = SharedString::from(catalog(session.locale()).translate(key));
        Some(TextDropCaretOverlay {
            caret: *caret,
            pointer_window_pt_px: drag.current_window_pt_px,
            tooltip,
        })
    }
}

impl Render for DocumentCanvasView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_focus_subscriptions(window, cx);
        let is_bottom = self.pane == SplitPaneFocus::Bottom;
        let Some(frame) = self.frame.clone() else {
            return div()
                .id(if is_bottom {
                    "document-canvas-empty-bottom"
                } else {
                    "document-canvas-empty"
                })
                .size_full()
                .into_any_element();
        };

        let total_w = frame.geometry.total_width_px.max(1.0) as f32;
        let total_h = frame.geometry.total_height_px.max(1.0) as f32;
        let drag_preview = match &self.pointer_drag {
            Some(CanvasPointerDrag::Drawing {
                page_index,
                handle,
                initial_rect,
                current_delta_pt,
                ..
            }) => {
                let preview = if handle.is_crop_handle() {
                    preview_crop_drag(
                        *initial_rect,
                        *handle,
                        *current_delta_pt,
                        frame.selected_drawing_crop,
                    )
                } else {
                    preview_drawing_drag(*initial_rect, *handle, *current_delta_pt)
                };
                Some((*page_index, preview))
            }
            _ => None,
        };
        let table_resize_preview = match &self.pointer_drag {
            Some(CanvasPointerDrag::TableResize {
                page_index,
                preview,
                ..
            }) => Some((*page_index, (**preview).clone())),
            _ => None,
        };
        let hovered_table_inserter = if table_resize_preview.is_none() {
            self.hovered_table_inserter
        } else {
            None
        };
        let text_drop_caret = self.build_text_drop_caret_overlay(cx);
        let menu_snapshot = Rc::clone(&self.context_menu_snapshot);
        let ws_menu = self.workspace.clone();
        let canvas_menu = cx.entity().downgrade();

        let comment_icon_overlays = self.render_comment_icon_overlays(&frame, cx);
        let table_overlays = self.render_table_handle_overlays(&frame, cx);
        let hf_pill_overlays = self.render_header_footer_pill_overlays(&frame, cx);
        let textbox_badge_overlays = self.render_textbox_badge_overlays(&frame);
        let form_picker_overlay = self.render_inline_form_picker_overlay(&frame, cx);
        let elem = DocumentCanvasElement {
            frame,
            pane: self.pane,
            overlay_extras: CanvasOverlayExtras {
                drawing_preview: drag_preview,
                table_resize_preview,
                hovered_table_inserter,
                hovered_hf_target: self.hovered_hf_target,
                text_drop_caret,
            },
            caret_visible: self.caret_visible
                && self.focus_handle.is_focused(window)
                && !self.is_read_only_workspace(cx),
            focus_handle: self.focus_handle.clone(),
            canvas_entity: cx.entity(),
            workspace: self.workspace.clone(),
            last_canvas_origin_px: Rc::clone(&self.last_canvas_origin_px),
            cached_a11y: Rc::clone(&self.cached_a11y),
        };

        div()
            .id(if is_bottom {
                "document-canvas-surface-bottom"
            } else {
                "document-canvas-surface"
            })
            .relative()
            .role(Role::Document)
            .aria_label("Document workspace")
            .w(px(total_w))
            .h(px(total_h))
            .cursor(self.hover_cursor)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_modifiers_changed(cx.listener(Self::on_modifiers_changed))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_left_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, event: &MouseUpEvent, window, cx| {
                    view.on_mouse_up(event, window, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, event: &MouseUpEvent, window, cx| {
                    view.on_mouse_up(event, window, cx);
                }),
            )
            .context_menu(move |menu, window, cx| {
                let snap = menu_snapshot.borrow().clone();
                build_canvas_context_menu(
                    menu,
                    &snap,
                    ws_menu.clone(),
                    canvas_menu.clone(),
                    window,
                    cx,
                )
            })
            .child(elem)
            .children(comment_icon_overlays)
            .children(table_overlays)
            .children(hf_pill_overlays)
            .children(textbox_badge_overlays)
            .children(form_picker_overlay)
            .into_any_element()
    }
}

#[derive(Debug, Clone)]
struct TextDropCaretOverlay {
    caret: CaretRect,
    pointer_window_pt_px: (f64, f64),
    tooltip: SharedString,
}

#[derive(Debug, Clone)]
struct CanvasOverlayExtras {
    drawing_preview: Option<(usize, kurbo::Rect)>,
    table_resize_preview: Option<(usize, TableResizePreview)>,
    hovered_table_inserter: Option<(usize, TableHandleKind)>,
    hovered_hf_target: Option<(usize, HeaderFooterKind)>,
    text_drop_caret: Option<TextDropCaretOverlay>,
}

struct DocumentCanvasElement {
    frame: CanvasRenderFrame,
    pane: SplitPaneFocus,
    overlay_extras: CanvasOverlayExtras,
    caret_visible: bool,
    focus_handle: FocusHandle,
    canvas_entity: Entity<DocumentCanvasView>,
    workspace: WeakEntity<AppWorkspaceView>,
    last_canvas_origin_px: Rc<Cell<(f64, f64)>>,
    cached_a11y: Rc<RefCell<Option<A11yCacheEntry>>>,
}

struct DocumentCanvasPrepaint {
    a11y_snapshot: A11yDocumentSnapshot,
}

impl IntoElement for DocumentCanvasElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for DocumentCanvasElement {
    type RequestLayoutState = ();
    type PrepaintState = DocumentCanvasPrepaint;

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::Name(
            document_canvas_element_id(self.pane).into(),
        ))
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn a11y_role(&self) -> Option<Role> {
        Some(Role::TextInput)
    }

    fn write_a11y_info(&self, node: &mut accesskit::Node) {
        node.set_label("Document editor surface");
        node.add_action(accesskit::Action::Focus);
    }

    fn a11y_synthetic_children(
        &mut self,
        prepaint: &mut Self::PrepaintState,
        builder: &mut A11ySubtreeBuilder,
    ) {
        emit_canvas_a11y_children(&prepaint.a11y_snapshot, self.frame.os_scale, builder);
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = gpui_kit::Style::default();
        style.size.width = px(self.frame.geometry.total_width_px.max(1.0) as f32).into();
        style.size.height = px(self.frame.geometry.total_height_px.max(1.0) as f32).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let origin = (
            f64::from(f32::from(bounds.origin.x)),
            f64::from(f32::from(bounds.origin.y)),
        );
        self.last_canvas_origin_px.set(origin);
        let a11y_snapshot = if window.is_a11y_active() {
            resolve_a11y_snapshot_cached(
                &self.cached_a11y,
                &self.workspace,
                &self.frame,
                origin,
                cx,
            )
        } else {
            A11yDocumentSnapshot::default()
        };
        DocumentCanvasPrepaint { a11y_snapshot }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.handle_input(
            &self.focus_handle,
            ElementInputHandler::new(bounds, self.canvas_entity.clone()),
            cx,
        );
        paint_canvas_sheets_and_tiles(&self.frame, bounds, window);
        paint_header_footer_dim_veils(&self.frame, bounds, window);
        paint_canvas_overlays(
            &self.frame,
            &self.overlay_extras,
            self.caret_visible,
            bounds,
            window,
            cx,
        );
        paint_canvas_page_borders(&self.frame, bounds, window);
    }
}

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
