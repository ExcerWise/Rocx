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

/// Computes deterministic non-overlapping vertical margin comment cards aligned to `anchor_y_pt * zoom`.
///
/// Suppressed cleanly in [`MarkupViewMode::NoMarkup`] / [`MarkupViewMode::Original`], when
/// `!filter.show_comments`, for hidden authors, or when the viewport outer margin lacks room.
#[must_use]
pub fn layout_margin_comment_balloons(
    threads: &[CommentThread],
    anchors: &[(usize, PageCommentAnchor)],
    geometry: &DocumentViewportGeometry,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    active_comment_id: Option<&str>,
    is_rtl: bool,
) -> Vec<CanvasCommentBalloon> {
    if matches!(mode, MarkupViewMode::NoMarkup | MarkupViewMode::Original)
        || !filter.show_comments
        || threads.is_empty()
        || anchors.is_empty()
        || geometry.pages.is_empty()
    {
        return Vec::new();
    }

    let threads_by_id: BTreeMap<&str, &CommentThread> = threads
        .iter()
        .filter(|t| filter.is_author_visible(&t.root.author))
        .map(|t| (t.root.id.as_str(), t))
        .collect();
    if threads_by_id.is_empty() {
        return Vec::new();
    }

    let mut seen_ids = BTreeSet::new();
    let mut balloons = Vec::new();
    for (page_index, anchor) in anchors {
        if !anchor.anchor_y_pt.is_finite() || !seen_ids.insert(anchor.comment_id.as_str()) {
            continue;
        }
        let Some(thread) = threads_by_id.get(anchor.comment_id.as_str()).copied() else {
            continue;
        };
        let Some(page) = geometry.page_screen_rect(*page_index) else {
            continue;
        };
        let Some((card_x_px, card_width_px)) = balloon_horizontal_placement(geometry, page, is_rtl)
        else {
            continue;
        };
        let preview_text =
            collapse_and_truncate_preview(&thread.root.text, BALLOON_PREVIEW_MAX_CHARS);
        let reply_count = thread.replies.len();
        let card_height_px = compute_balloon_height_px(&preview_text, reply_count, thread.done);
        let clamped_y_pt = anchor
            .anchor_y_pt
            .clamp(page.visible_y_min_pt, page.visible_y_max_pt);
        let anchor_y_px = page.screen_y_px + (clamped_y_pt - page.visible_y_min_pt) * geometry.zoom;
        balloons.push(CanvasCommentBalloon {
            comment_id: thread.root.id.clone(),
            author: thread.root.author.clone(),
            preview_text,
            reply_count,
            resolved: thread.done,
            color_index: thread.author_color,
            active: active_comment_id == Some(thread.root.id.as_str()),
            page_index: *page_index,
            anchor_y_px,
            card_x_px,
            card_y_px: anchor_y_px,
            card_width_px,
            card_height_px,
        });
    }

    balloons.sort_by(|a, b| {
        a.page_index
            .cmp(&b.page_index)
            .then_with(|| a.anchor_y_px.total_cmp(&b.anchor_y_px))
            .then_with(|| a.comment_id.cmp(&b.comment_id))
    });
    resolve_balloon_vertical_positions(&mut balloons, geometry.total_height_px);
    balloons
}

fn band_clear_of_other_pages(
    geometry: &DocumentViewportGeometry,
    page: &PageViewportRect,
    x: f64,
    width: f64,
) -> bool {
    let page_y0 = page.screen_y_px;
    let page_y1 = page.screen_y_px + page.screen_height_px;
    let x1 = x + width;
    !geometry.pages.iter().any(|other| {
        if other.page_index == page.page_index {
            return false;
        }
        let oy0 = other.screen_y_px;
        let oy1 = other.screen_y_px + other.screen_height_px;
        let ox0 = other.screen_x_px;
        let ox1 = other.screen_x_px + other.screen_width_px;
        oy0 < page_y1
            && oy1 > page_y0
            && ox0 < x1 + BALLOON_PAGE_GAP_PX
            && ox1 + BALLOON_PAGE_GAP_PX > x
    })
}

fn balloon_side_placement(
    geometry: &DocumentViewportGeometry,
    page: &PageViewportRect,
    place_left: bool,
) -> Option<(f64, f64)> {
    if place_left {
        let available = page.screen_x_px - BALLOON_PAGE_GAP_PX - BALLOON_OUTER_PADDING_PX;
        if available < BALLOON_MIN_WIDTH_PX {
            return None;
        }
        let width = available.min(BALLOON_MAX_WIDTH_PX);
        let x = page.screen_x_px - BALLOON_PAGE_GAP_PX - width;
        band_clear_of_other_pages(geometry, page, x, width).then_some((x, width))
    } else {
        let page_right = page.screen_x_px + page.screen_width_px;
        let available =
            geometry.total_width_px - page_right - BALLOON_PAGE_GAP_PX - BALLOON_OUTER_PADDING_PX;
        if available < BALLOON_MIN_WIDTH_PX {
            return None;
        }
        let width = available.min(BALLOON_MAX_WIDTH_PX);
        let x = page_right + BALLOON_PAGE_GAP_PX;
        band_clear_of_other_pages(geometry, page, x, width).then_some((x, width))
    }
}

fn balloon_horizontal_placement(
    geometry: &DocumentViewportGeometry,
    page: &PageViewportRect,
    is_rtl: bool,
) -> Option<(f64, f64)> {
    balloon_side_placement(geometry, page, is_rtl)
        .or_else(|| balloon_side_placement(geometry, page, !is_rtl))
}

fn collapse_and_truncate_preview(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    let mut truncated = false;
    for word in raw.split_whitespace() {
        if !out.is_empty() {
            if count + 1 >= max_chars {
                truncated = true;
                break;
            }
            out.push(' ');
            count += 1;
        }
        for ch in word.chars().filter(|c| !c.is_control()) {
            if count >= max_chars {
                truncated = true;
                break;
            }
            out.push(ch);
            count += 1;
        }
        if truncated {
            break;
        }
    }
    if truncated {
        out.push('…');
    }
    out
}

fn compute_balloon_height_px(preview: &str, reply_count: usize, resolved: bool) -> f64 {
    let mut height = 56.0;
    if preview.chars().count() > 30 {
        height += 14.0;
    }
    if reply_count > 0 || resolved {
        height += 14.0;
    }
    height
}

fn resolve_balloon_vertical_positions(
    balloons: &mut Vec<CanvasCommentBalloon>,
    total_height_px: f64,
) {
    if balloons.is_empty() {
        return;
    }
    let min_y = BALLOON_OUTER_PADDING_PX;
    let max_bottom = (total_height_px - BALLOON_OUTER_PADDING_PX).max(min_y);

    let mut cursor_y = min_y;
    for b in balloons.iter_mut() {
        let max_y = (max_bottom - b.card_height_px).max(min_y);
        let desired = b.anchor_y_px.clamp(min_y, max_y);
        b.card_y_px = desired.max(cursor_y);
        cursor_y = b.card_y_px + b.card_height_px + BALLOON_GAP_PX;
    }

    if let Some(last) = balloons.last_mut()
        && last.card_y_px + last.card_height_px > max_bottom
    {
        last.card_y_px = (max_bottom - last.card_height_px).max(min_y);
        for idx in (0..balloons.len().saturating_sub(1)).rev() {
            let max_allowed =
                balloons[idx + 1].card_y_px - BALLOON_GAP_PX - balloons[idx].card_height_px;
            balloons[idx].card_y_px = balloons[idx].card_y_px.min(max_allowed).max(min_y);
        }
    }

    let mut next_allowed = min_y;
    balloons.retain_mut(|b| {
        let y = b.card_y_px.max(next_allowed);
        if y + b.card_height_px > max_bottom + 0.5 {
            return false;
        }
        b.card_y_px = y;
        next_allowed = y + b.card_height_px + BALLOON_GAP_PX;
        true
    });
}

/// Computes deterministic non-overlapping comment icons positioned along each page's right border.
///
/// Suppressed cleanly in [`MarkupViewMode::NoMarkup`] / [`MarkupViewMode::Original`], when
/// `!filter.show_comments`, or for hidden authors.
#[must_use]
pub fn layout_page_border_comment_icons(
    threads: &[CommentThread],
    anchors: &[(usize, PageCommentAnchor)],
    geometry: &DocumentViewportGeometry,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    active_comment_id: Option<&str>,
) -> Vec<CanvasCommentIcon> {
    if matches!(mode, MarkupViewMode::NoMarkup | MarkupViewMode::Original)
        || !filter.show_comments
        || threads.is_empty()
        || anchors.is_empty()
        || geometry.pages.is_empty()
    {
        return Vec::new();
    }

    let threads_by_id: BTreeMap<&str, &CommentThread> = threads
        .iter()
        .filter(|t| filter.is_author_visible(&t.root.author))
        .map(|t| (t.root.id.as_str(), t))
        .collect();
    if threads_by_id.is_empty() {
        return Vec::new();
    }

    let mut seen_ids = BTreeSet::new();
    let mut icons = Vec::new();
    for (page_index, anchor) in anchors {
        if !anchor.anchor_y_pt.is_finite() || !seen_ids.insert(anchor.comment_id.as_str()) {
            continue;
        }
        let Some(thread) = threads_by_id.get(anchor.comment_id.as_str()).copied() else {
            continue;
        };
        let Some(page) = geometry.page_screen_rect(*page_index) else {
            continue;
        };
        let page_right = page.screen_x_px + page.screen_width_px;
        let ideal_x = page_right - (COMMENT_BORDER_ICON_SIZE_PX * 0.5);
        let max_x = (geometry.total_width_px
            - COMMENT_BORDER_ICON_SIZE_PX
            - COMMENT_BORDER_ICON_GAP_PX)
            .max(0.0);
        let icon_x_px = ideal_x.min(max_x).max(page.screen_x_px);
        let clamped_y_pt = anchor
            .anchor_y_pt
            .clamp(page.visible_y_min_pt, page.visible_y_max_pt);
        let anchor_y_px = page.screen_y_px + (clamped_y_pt - page.visible_y_min_pt) * geometry.zoom;
        let icon_y_px = anchor_y_px - (COMMENT_BORDER_ICON_SIZE_PX * 0.5);
        icons.push(CanvasCommentIcon {
            comment_id: thread.root.id.clone(),
            author: thread.root.author.clone(),
            preview_text: collapse_and_truncate_preview(&thread.root.text, BALLOON_PREVIEW_MAX_CHARS),
            reply_count: thread.replies.len(),
            resolved: thread.done,
            color_index: thread.author_color,
            active: active_comment_id == Some(thread.root.id.as_str()),
            page_index: *page_index,
            anchor_y_px,
            icon_x_px,
            icon_y_px,
            icon_size_px: COMMENT_BORDER_ICON_SIZE_PX,
        });
    }

    icons.sort_by(|a, b| {
        a.page_index
            .cmp(&b.page_index)
            .then_with(|| a.anchor_y_px.total_cmp(&b.anchor_y_px))
            .then_with(|| a.comment_id.cmp(&b.comment_id))
    });
    resolve_comment_icon_vertical_positions(&mut icons, geometry);
    icons
}

fn resolve_comment_icon_vertical_positions(
    icons: &mut [CanvasCommentIcon],
    geometry: &DocumentViewportGeometry,
) {
    let mut start = 0usize;
    while start < icons.len() {
        let page_idx = icons[start].page_index;
        let mut end = start + 1;
        while end < icons.len() && icons[end].page_index == page_idx {
            end += 1;
        }
        if let Some(page) = geometry.page_screen_rect(page_idx) {
            let min_y = page.screen_y_px + COMMENT_BORDER_ICON_GAP_PX;
            let max_bottom = (page.screen_y_px + page.screen_height_px - COMMENT_BORDER_ICON_GAP_PX)
                .max(min_y);
            let slice = &mut icons[start..end];
            let mut cursor_y = min_y;
            for icon in slice.iter_mut() {
                let max_y = (max_bottom - icon.icon_size_px).max(min_y);
                let desired = icon.icon_y_px.clamp(min_y, max_y);
                icon.icon_y_px = desired.max(cursor_y);
                cursor_y = icon.icon_y_px + icon.icon_size_px + COMMENT_BORDER_ICON_GAP_PX;
            }
            if let Some(last) = slice.last_mut()
                && last.icon_y_px + last.icon_size_px > max_bottom
            {
                last.icon_y_px = (max_bottom - last.icon_size_px).max(min_y);
                for idx in (0..slice.len().saturating_sub(1)).rev() {
                    let max_allowed = slice[idx + 1].icon_y_px
                        - COMMENT_BORDER_ICON_GAP_PX
                        - slice[idx].icon_size_px;
                    slice[idx].icon_y_px = slice[idx].icon_y_px.min(max_allowed).max(min_y);
                }
            }
        }
        start = end;
    }
}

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

/// Returns `true` when ruler edits and pointer drags must be blocked (`ReadMode`, `PrintPreview`,
/// `Outline`, or enforced `ReadOnly` document protection).
#[must_use]
pub fn is_ruler_read_only(session: &EditorSession) -> bool {
    is_canvas_read_only(session) || session.view_mode() == DocumentViewMode::Outline
}

/// Cycles `RulerTabAlignment` along `Left -> Center -> Right -> Decimal -> Bar -> Left`.
#[must_use]
pub const fn next_ruler_tab_alignment(alignment: RulerTabAlignment) -> RulerTabAlignment {
    match alignment {
        RulerTabAlignment::Left => RulerTabAlignment::Center,
        RulerTabAlignment::Center => RulerTabAlignment::Right,
        RulerTabAlignment::Right => RulerTabAlignment::Decimal,
        RulerTabAlignment::Decimal => RulerTabAlignment::Bar,
        RulerTabAlignment::Bar => RulerTabAlignment::Left,
    }
}

/// Returns the JSON wire string expected by `"paragraph.tabs"` for `alignment`.
#[must_use]
pub const fn ruler_tab_alignment_wire(alignment: RulerTabAlignment) -> &'static str {
    match alignment {
        RulerTabAlignment::Left => "left",
        RulerTabAlignment::Center => "center",
        RulerTabAlignment::Right => "right",
        RulerTabAlignment::Decimal => "decimal",
        RulerTabAlignment::Bar => "bar",
    }
}

/// Returns the `rocx-i18n` localization key naming `alignment`.
#[must_use]
pub const fn ruler_tab_alignment_i18n_key(alignment: RulerTabAlignment) -> &'static str {
    match alignment {
        RulerTabAlignment::Left => "ruler.tabLeft",
        RulerTabAlignment::Center => "ruler.tabCenter",
        RulerTabAlignment::Right => "ruler.tabRight",
        RulerTabAlignment::Decimal => "ruler.tabDecimal",
        RulerTabAlignment::Bar => "ruler.tabBar",
    }
}

/// Maps `RulerTabAlignment` to layout `TabStopAlignment` for ruler rendering.
#[must_use]
pub const fn ruler_tab_alignment_to_stop(alignment: RulerTabAlignment) -> TabStopAlignment {
    match alignment {
        RulerTabAlignment::Left => TabStopAlignment::Left,
        RulerTabAlignment::Center => TabStopAlignment::Center,
        RulerTabAlignment::Right => TabStopAlignment::Right,
        RulerTabAlignment::Decimal => TabStopAlignment::Decimal,
        RulerTabAlignment::Bar => TabStopAlignment::Bar,
    }
}

/// Formats localized tooltip combining the active tab stop alignment name and cycler hint.
#[must_use]
pub fn ruler_tab_alignment_tooltip(cat: &Catalog, alignment: RulerTabAlignment) -> String {
    format!(
        "{} — {}",
        cat.translate(ruler_tab_alignment_i18n_key(alignment)),
        cat.translate("ruler.tabAlignmentTooltip")
    )
}

fn safe_clamp_f64(val: f64, min: f64, max: f64, fallback: f64) -> f64 {
    let lo = if min.is_finite() { min } else { 0.0 };
    let hi = if max.is_finite() { max.max(lo) } else { lo };
    if val.is_finite() {
        val.clamp(lo, hi)
    } else if fallback.is_finite() {
        fallback.clamp(lo, hi)
    } else {
        lo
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

const fn is_continuous_view_mode(mode: DocumentViewMode) -> bool {
    matches!(mode, DocumentViewMode::WebLayout | DocumentViewMode::Draft)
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

fn sanitize_viewport_zoom(zoom: f64) -> f64 {
    if zoom.is_finite() && zoom > 0.0 {
        zoom.clamp(0.1, 8.0)
    } else {
        1.0
    }
}

fn sanitize_viewport_width(viewport_width_px: f64) -> f64 {
    if viewport_width_px.is_finite() && viewport_width_px > 0.0 {
        viewport_width_px
    } else {
        800.0
    }
}

fn compute_visible_y_band(page: &rocx_layout::PageLayout, hide_whitespace: bool) -> (f64, f64) {
    if !page.height_pt.is_finite() || page.height_pt <= 0.0 {
        return (0.0, 0.0);
    }
    if !hide_whitespace {
        return (0.0, page.height_pt);
    }
    let raw_min = if page.content_rect.y0.is_finite() {
        page.content_rect.y0.clamp(0.0, page.height_pt)
    } else {
        0.0
    };
    let raw_max = if page.content_rect.y1.is_finite() {
        page.content_rect.y1.clamp(0.0, page.height_pt)
    } else {
        page.height_pt
    };
    if raw_max > raw_min + 1.0 {
        (raw_min, raw_max)
    } else {
        (0.0, page.height_pt)
    }
}

fn prepare_page_metrics(
    layout: &DocumentLayout,
    zoom: f64,
    hide_ws: bool,
) -> Vec<PreparedPageMetrics> {
    layout
        .pages
        .iter()
        .map(|page| {
            let (vis_y_min_pt, vis_y_max_pt) = compute_visible_y_band(page, hide_ws);
            PreparedPageMetrics {
                page_index: page.page_index,
                display_page_number: page.display_page_number,
                width_pt: page.width_pt,
                height_pt: page.height_pt,
                screen_w: page.width_pt * zoom,
                screen_h: (vis_y_max_pt - vis_y_min_pt) * zoom,
                vis_y_min_pt,
                vis_y_max_pt,
            }
        })
        .collect()
}

fn place_book_page(
    m: &PreparedPageMetrics,
    y: f64,
    spine_x: f64,
    is_left_slot: bool,
) -> PageViewportRect {
    let screen_x_px = if is_left_slot {
        spine_x - m.screen_w
    } else {
        spine_x + BOOK_SPINE_GAP_PX
    };
    PageViewportRect {
        page_index: m.page_index,
        width_pt: m.width_pt,
        height_pt: m.height_pt,
        screen_x_px,
        screen_y_px: y,
        screen_width_px: m.screen_w,
        screen_height_px: m.screen_h,
        visible_y_min_pt: m.vis_y_min_pt,
        visible_y_max_pt: m.vis_y_max_pt,
        is_book_left: is_left_slot,
        is_book_right: !is_left_slot,
    }
}

fn build_book_view_pages(
    metrics: &[PreparedPageMetrics],
    safe_vp_w: f64,
    safe_zoom: f64,
    side_padding: f64,
    gap_px: f64,
    is_rtl: bool,
) -> (Vec<PageViewportRect>, f64, f64) {
    let slot_w = metrics.iter().map(|m| m.screen_w).fold(0.0_f64, f64::max);
    let spread_w = slot_w * 2.0 + BOOK_SPINE_GAP_PX;
    let total_width_px = safe_vp_w.max(spread_w + side_padding * 2.0);
    let spread_x0 = ((total_width_px - spread_w) * 0.5).max(side_padding);
    let spine_x = spread_x0 + slot_w;

    let mut pages = Vec::with_capacity(metrics.len());
    let mut cursor_y = PAGE_PADDING_TOP_PT * safe_zoom;

    let even_start = metrics
        .first()
        .is_some_and(|first| first.display_page_number.is_multiple_of(2));
    let paired_slice = if even_start {
        metrics
    } else {
        if let Some(cover) = metrics.first() {
            pages.push(place_book_page(cover, cursor_y, spine_x, is_rtl));
            cursor_y += cover.screen_h + gap_px;
        }
        metrics.get(1..).unwrap_or_default()
    };
    for pair in paired_slice.chunks(2) {
        let row_h = pair.iter().map(|m| m.screen_h).fold(0.0_f64, f64::max);
        if let Some(first) = pair.first() {
            pages.push(place_book_page(first, cursor_y, spine_x, !is_rtl));
        }
        if let Some(second) = pair.get(1) {
            pages.push(place_book_page(second, cursor_y, spine_x, is_rtl));
        }
        cursor_y += row_h + gap_px;
    }

    let total_height_px = cursor_y - gap_px + PAGE_PADDING_BOTTOM_PT * safe_zoom;
    (pages, total_width_px, total_height_px)
}

fn plan_grid_rows(
    metrics: &[PreparedPageMetrics],
    avail_w: f64,
    gap_px: f64,
    config: ViewportLayoutConfig,
) -> Vec<Range<usize>> {
    if let Some(cols) = config.forced_columns {
        let step = cols.max(1);
        return (0..metrics.len())
            .step_by(step)
            .map(|start| start..(start + step).min(metrics.len()))
            .collect();
    }
    if config.spread_mode == PageSpreadMode::SinglePage {
        return (0..metrics.len()).map(|i| i..(i + 1)).collect();
    }
    let mut rows = Vec::new();
    let mut row_start = 0usize;
    let mut row_w = 0.0_f64;
    for (idx, m) in metrics.iter().enumerate() {
        if idx > row_start && row_w + gap_px + m.screen_w > avail_w {
            rows.push(row_start..idx);
            row_start = idx;
            row_w = m.screen_w;
        } else {
            row_w = if idx == row_start {
                m.screen_w
            } else {
                row_w + gap_px + m.screen_w
            };
        }
    }
    if row_start < metrics.len() {
        rows.push(row_start..metrics.len());
    }
    rows
}

fn row_width_px(row: &[PreparedPageMetrics], gap_px: f64) -> f64 {
    if row.is_empty() {
        return 0.0;
    }
    let sum_w: f64 = row.iter().map(|m| m.screen_w).sum();
    sum_w + gap_px * ((row.len() - 1) as f64)
}

fn place_grid_row(
    row: &[PreparedPageMetrics],
    row_x0: f64,
    row_w: f64,
    cursor_y: f64,
    gap_px: f64,
    is_rtl: bool,
    out: &mut Vec<PageViewportRect>,
) {
    if is_rtl {
        let mut right_edge = row_x0 + row_w;
        for m in row {
            right_edge -= m.screen_w;
            out.push(PageViewportRect {
                page_index: m.page_index,
                width_pt: m.width_pt,
                height_pt: m.height_pt,
                screen_x_px: right_edge,
                screen_y_px: cursor_y,
                screen_width_px: m.screen_w,
                screen_height_px: m.screen_h,
                visible_y_min_pt: m.vis_y_min_pt,
                visible_y_max_pt: m.vis_y_max_pt,
                is_book_left: false,
                is_book_right: false,
            });
            right_edge -= gap_px;
        }
    } else {
        let mut left_edge = row_x0;
        for m in row {
            out.push(PageViewportRect {
                page_index: m.page_index,
                width_pt: m.width_pt,
                height_pt: m.height_pt,
                screen_x_px: left_edge,
                screen_y_px: cursor_y,
                screen_width_px: m.screen_w,
                screen_height_px: m.screen_h,
                visible_y_min_pt: m.vis_y_min_pt,
                visible_y_max_pt: m.vis_y_max_pt,
                is_book_left: false,
                is_book_right: false,
            });
            left_edge += m.screen_w + gap_px;
        }
    }
}

fn build_grid_view_pages(
    metrics: &[PreparedPageMetrics],
    safe_vp_w: f64,
    safe_zoom: f64,
    side_padding: f64,
    gap_px: f64,
    hide_ws: bool,
    config: ViewportLayoutConfig,
) -> (Vec<PageViewportRect>, f64, f64) {
    let avail_w = (safe_vp_w - side_padding * 2.0).max(0.0);
    let rows = plan_grid_rows(metrics, avail_w, gap_px, config);
    let max_row_w = rows
        .iter()
        .map(|r| row_width_px(&metrics[r.clone()], gap_px))
        .fold(0.0_f64, f64::max);
    let total_width_px = safe_vp_w.max(max_row_w + side_padding * 2.0);

    let flush_vertical = hide_ws || side_padding == 0.0;
    let top_pad = if flush_vertical {
        0.0
    } else {
        PAGE_PADDING_TOP_PT * safe_zoom
    };
    let row_gap = if flush_vertical { 0.0 } else { gap_px };
    let bottom_pad = if flush_vertical {
        0.0
    } else {
        PAGE_PADDING_BOTTOM_PT * safe_zoom
    };

    let mut pages = Vec::with_capacity(metrics.len());
    let mut cursor_y = top_pad;
    for range in rows {
        let row = &metrics[range];
        let row_w = row_width_px(row, gap_px);
        let row_h = row.iter().map(|m| m.screen_h).fold(0.0_f64, f64::max);
        let row_x0 = ((total_width_px - row_w) * 0.5).max(side_padding);
        place_grid_row(
            row,
            row_x0,
            row_w,
            cursor_y,
            gap_px,
            config.is_rtl,
            &mut pages,
        );
        cursor_y += row_h + row_gap;
    }
    let total_height_px = cursor_y - row_gap + bottom_pad;
    (pages, total_width_px, total_height_px)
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

impl RulerState {
    /// Extracts active page margins, paragraph indents, columns, table dividers, and tab stops at current caret.
    #[must_use]
    pub fn from_state(state: &DocumentWindowState, layout: &DocumentLayout) -> Option<Self> {
        let pkg = state.session.package();
        let theme = ThemeCatalog::from_package(pkg);
        let compat = CompatibilityProfile::from_package(pkg);
        let cascade = StyleCascade::from_package(pkg, &theme, &compat);
        Self::from_state_with_cascade(state, layout, &cascade)
    }

    /// Extracts active page margins, paragraph indents, columns, table dividers, and tab stops using a cached [`StyleCascade`].
    #[must_use]
    pub fn from_state_with_cascade(
        state: &DocumentWindowState,
        layout: &DocumentLayout,
        cascade: &StyleCascade,
    ) -> Option<Self> {
        let caret = state.session.ordered_selection().start.clone();
        let active_page = layout
            .pages
            .iter()
            .find(|p| page_contains_paragraph(p, caret.paragraph_id))
            .or_else(|| layout.pages.first())?;

        let pkg = state.session.package();
        let part = pkg.part(&caret.part_id);
        let para_elem = part.and_then(|p| find_element_by_id(&p.root, caret.paragraph_id, 0));
        let p_pr = para_elem.and_then(|p| {
            p.children
                .iter()
                .filter_map(|n| n.as_element())
                .find(|e| e.is_wml("pPr"))
        });
        let p_style_id = p_pr.and_then(|pr| {
            pr.children
                .iter()
                .filter_map(|n| n.as_element())
                .find(|e| e.is_wml("pStyle"))
                .and_then(|s| s.wml_attr("val"))
        });

        let resolved = cascade.resolve_paragraph(p_style_id, p_pr.map(|v| &**v), None);
        let cleared_tab_positions_twips = extract_cleared_tab_positions(p_pr.map(|v| &**v));

        let left_margin_pt = active_page.content_rect.x0.max(0.0);
        let right_margin_pt = (active_page.width_pt - active_page.content_rect.x1).max(0.0);
        let top_margin_pt = active_page.content_rect.y0.max(0.0);
        let bottom_margin_pt = (active_page.height_pt - active_page.content_rect.y1).max(0.0);

        let columns = extract_columns_info(active_page, pkg.main_part(), caret.paragraph_id);
        let (table_columns, table_rows) =
            extract_active_table_info(active_page, part, caret.paragraph_id);

        Some(Self {
            unit: RulerUnit::from_measurement_system(state.measurement_system),
            page_index: active_page.page_index,
            page_width_pt: active_page.width_pt,
            page_height_pt: active_page.height_pt,
            left_margin_pt,
            right_margin_pt,
            top_margin_pt,
            bottom_margin_pt,
            first_line_indent_pt: resolved.indent_first_line_pt,
            hanging_indent_pt: resolved.indent_hanging_pt,
            left_indent_pt: resolved.indent_left_pt,
            right_indent_pt: resolved.indent_right_pt,
            active_tab_alignment: RulerTabAlignment::Left,
            tab_stops: resolved.tab_stops.to_vec(),
            cleared_tab_positions_twips,
            columns,
            table_columns,
            table_rows,
        })
    }

    /// Advances `active_tab_alignment` along `Left -> Center -> Right -> Decimal -> Bar -> Left`.
    pub fn cycle_tab_alignment(&mut self) -> RulerTabAlignment {
        self.active_tab_alignment = next_ruler_tab_alignment(self.active_tab_alignment);
        self.active_tab_alignment
    }

    /// Returns a [`RulerState`] whose page dimensions and margins reflect `page_index` in `layout`.
    #[must_use]
    pub fn for_page(&self, layout: &DocumentLayout, page_index: usize) -> Self {
        if self.page_index == page_index {
            return self.clone();
        }
        let Some(page) = layout.pages.get(page_index) else {
            return self.clone();
        };
        let mut out = self.clone();
        out.page_index = page.page_index;
        out.page_width_pt = page.width_pt;
        out.page_height_pt = page.height_pt;
        out.left_margin_pt = page.content_rect.x0.max(0.0);
        out.right_margin_pt = (page.width_pt - page.content_rect.x1).max(0.0);
        out.top_margin_pt = page.content_rect.y0.max(0.0);
        out.bottom_margin_pt = (page.height_pt - page.content_rect.y1).max(0.0);
        out.table_columns = None;
        out.table_rows.clear();
        out
    }

    /// Printable width between left and right page margins in points.
    #[must_use]
    pub fn content_width_pt(&self) -> f64 {
        (self.page_width_pt - self.left_margin_pt - self.right_margin_pt).max(0.0)
    }

    /// Visual page X position in points of the active first-line indent triangle.
    #[must_use]
    pub fn first_line_marker_pt(&self) -> f64 {
        self.left_margin_pt + self.left_indent_pt + self.first_line_indent_pt
            - self.hanging_indent_pt
    }

    /// Visual page X position in points of the active left-indent block/triangle.
    #[must_use]
    pub fn left_indent_marker_pt(&self) -> f64 {
        self.left_margin_pt + self.left_indent_pt
    }

    /// Visual page X position in points of the active right-indent triangle.
    #[must_use]
    pub fn right_indent_marker_pt(&self) -> f64 {
        self.page_width_pt - self.right_margin_pt - self.right_indent_pt
    }

    /// Hit-tests `(x_from_page_left_pt, y_px)` against upper/lower indent bands on the horizontal ruler.
    #[must_use]
    pub fn hit_test_indent_handle(
        &self,
        x_from_page_left_pt: f64,
        y_px: f64,
        zoom: f64,
    ) -> Option<RulerDragHandle> {
        let tolerance_pt = 6.0 / zoom.max(MIN_ZOOM);
        let in_upper_band = y_px <= RULER_THICKNESS_PX * 0.5;
        if in_upper_band {
            if (x_from_page_left_pt - self.first_line_marker_pt()).abs() <= tolerance_pt {
                return Some(RulerDragHandle::FirstLineIndent);
            }
            return None;
        }
        if (x_from_page_left_pt - self.left_indent_marker_pt()).abs() <= tolerance_pt {
            return Some(RulerDragHandle::LeftIndent);
        }
        if (x_from_page_left_pt - self.right_indent_marker_pt()).abs() <= tolerance_pt {
            return Some(RulerDragHandle::RightIndent);
        }
        None
    }

    /// Hit-tests `(x_from_page_left_pt, y_px)` across indents, tab stops, table columns, section
    /// column dividers, and left/right page margins on the horizontal ruler.
    #[must_use]
    pub fn hit_test_horizontal_handle(
        &self,
        x_from_page_left_pt: f64,
        y_px: f64,
        zoom: f64,
    ) -> Option<RulerDragHandle> {
        if !x_from_page_left_pt.is_finite() || !y_px.is_finite() {
            return None;
        }
        let tol = 6.0 / zoom.max(MIN_ZOOM);
        if let Some(indent) = self.hit_test_indent_band_strict(x_from_page_left_pt, y_px, tol) {
            return Some(indent);
        }
        if y_px >= 9.0
            && let Some(tab) = self.hit_test_tab_stop(x_from_page_left_pt, tol)
        {
            return Some(tab);
        }
        if let Some(tbl_col) = self.hit_test_table_column_boundary(x_from_page_left_pt, y_px, tol) {
            return Some(tbl_col);
        }
        if let Some(col_div) = self.hit_test_column_boundary(x_from_page_left_pt, tol) {
            return Some(col_div);
        }
        self.hit_test_horizontal_margin(x_from_page_left_pt, y_px, tol)
    }

    /// Resolves a double-click action at `(x_from_page_left_pt, y_px)` on the horizontal ruler.
    #[must_use]
    pub fn resolve_double_click_action(
        &self,
        x_from_page_left_pt: f64,
        y_px: f64,
        zoom: f64,
        grid_spacing_pt: f64,
        snap_to_grid: bool,
        alt_bypass: bool,
    ) -> HorizontalRulerDoubleClickAction {
        if let Some(handle) = self.hit_test_horizontal_handle(x_from_page_left_pt, y_px, zoom) {
            match handle {
                RulerDragHandle::FirstLineIndent
                | RulerDragHandle::LeftIndent
                | RulerDragHandle::RightIndent => {
                    return HorizontalRulerDoubleClickAction::OpenParagraphIndents;
                }
                RulerDragHandle::LeftMargin | RulerDragHandle::RightMargin => {
                    return HorizontalRulerDoubleClickAction::OpenPageSetup;
                }
                RulerDragHandle::TabStop { index } => {
                    if let Some(stop) = self.tab_stops.get(index) {
                        return HorizontalRulerDoubleClickAction::OpenTabsAt {
                            position_pt: stop.position_pt,
                        };
                    }
                }
                RulerDragHandle::ColumnBoundary { .. }
                | RulerDragHandle::TableColumnBoundary { .. } => {
                    return HorizontalRulerDoubleClickAction::OpenPageSetup;
                }
                RulerDragHandle::TopMargin
                | RulerDragHandle::BottomMargin
                | RulerDragHandle::TableRowBoundary { .. } => {
                    return HorizontalRulerDoubleClickAction::OpenPageSetup;
                }
            }
        }
        let printable_end = self.page_width_pt - self.right_margin_pt;
        if x_from_page_left_pt < self.left_margin_pt || x_from_page_left_pt > printable_end {
            return HorizontalRulerDoubleClickAction::OpenPageSetup;
        }
        let snapped_x = self.snap_pointer_x_for_grid(
            x_from_page_left_pt,
            grid_spacing_pt,
            snap_to_grid,
            alt_bypass,
        );
        let rel_pt = (snapped_x - self.left_margin_pt)
            .clamp(0.0, (printable_end - self.left_margin_pt).max(0.0));
        HorizontalRulerDoubleClickAction::OpenTabsAt {
            position_pt: rel_pt,
        }
    }

    fn hit_test_indent_band_strict(
        &self,
        x_pt: f64,
        y_px: f64,
        tol: f64,
    ) -> Option<RulerDragHandle> {
        if y_px <= 9.0 && (x_pt - self.first_line_marker_pt()).abs() <= tol {
            return Some(RulerDragHandle::FirstLineIndent);
        }
        if y_px >= 13.0 {
            if (x_pt - self.left_indent_marker_pt()).abs() <= tol {
                return Some(RulerDragHandle::LeftIndent);
            }
            if (x_pt - self.right_indent_marker_pt()).abs() <= tol {
                return Some(RulerDragHandle::RightIndent);
            }
        }
        None
    }

    fn hit_test_tab_stop(&self, x_pt: f64, tol: f64) -> Option<RulerDragHandle> {
        let mut best: Option<(usize, f64)> = None;
        for (idx, stop) in self.tab_stops.iter().enumerate() {
            if stop.alignment == TabStopAlignment::Clear {
                continue;
            }
            let stop_x = self.left_margin_pt + stop.position_pt;
            let dist = (x_pt - stop_x).abs();
            if dist <= tol && best.is_none_or(|(_, d)| dist < d) {
                best = Some((idx, dist));
            }
        }
        best.map(|(index, _)| RulerDragHandle::TabStop { index })
    }

    fn hit_test_table_column_boundary(
        &self,
        x_pt: f64,
        y_px: f64,
        tol: f64,
    ) -> Option<RulerDragHandle> {
        let tbl = self.table_columns.as_ref()?;
        let right_margin_x = self.page_width_pt - self.right_margin_pt;
        let mut x = tbl.left_pt;
        let mut best: Option<(usize, f64)> = None;
        for (col_index, &w) in tbl.col_widths_pt.iter().enumerate() {
            x += w;
            let is_last_on_margin =
                col_index + 1 == tbl.col_widths_pt.len() && (x - right_margin_x).abs() <= 1.0;
            if is_last_on_margin && (y_px < 6.0 || x_pt > x + 0.5) {
                continue;
            }
            let dist = (x_pt - x).abs();
            if dist <= tol && best.is_none_or(|(_, d)| dist < d) {
                best = Some((col_index, dist));
            }
        }
        best.map(|(col_index, _)| RulerDragHandle::TableColumnBoundary {
            table_id: tbl.table_id,
            col_index,
        })
    }

    fn hit_test_column_boundary(&self, x_pt: f64, tol: f64) -> Option<RulerDragHandle> {
        let info = self.columns.as_ref()?;
        if info.cols.len() < 2 {
            return None;
        }
        let mut best: Option<(usize, f64)> = None;
        for (idx, pair) in info.cols.windows(2).enumerate() {
            let gap_start = pair[0].x1_pt.min(pair[1].x0_pt);
            let gap_end = pair[0].x1_pt.max(pair[1].x0_pt);
            if x_pt >= gap_start - tol && x_pt <= gap_end + tol {
                let dist = (x_pt - (gap_start + gap_end) * 0.5).abs();
                if best.is_none_or(|(_, d)| dist < d) {
                    best = Some((idx, dist));
                }
            }
        }
        best.map(|(col_index, _)| RulerDragHandle::ColumnBoundary { col_index })
    }

    fn hit_test_horizontal_margin(
        &self,
        x_pt: f64,
        y_px: f64,
        tol: f64,
    ) -> Option<RulerDragHandle> {
        let left_dist = (x_pt - self.left_margin_pt).abs();
        let left_indent_shares_edge =
            (self.left_indent_marker_pt() - self.left_margin_pt).abs() <= tol;
        if left_dist <= tol
            && (!left_indent_shares_edge
                || (y_px > 9.0 && y_px < 13.0)
                || x_pt < self.left_margin_pt - 0.5)
        {
            return Some(RulerDragHandle::LeftMargin);
        }
        let right_edge = self.page_width_pt - self.right_margin_pt;
        let right_dist = (x_pt - right_edge).abs();
        let right_indent_shares_edge = (self.right_indent_marker_pt() - right_edge).abs() <= tol;
        if right_dist <= tol
            && (!right_indent_shares_edge || y_px < 13.0 || x_pt > right_edge + 0.5)
        {
            return Some(RulerDragHandle::RightMargin);
        }
        None
    }

    /// Hit-tests `y_from_page_top_pt` against table row boundaries and top/bottom page margins on the vertical ruler.
    #[must_use]
    pub fn hit_test_vertical_handle(
        &self,
        y_from_page_top_pt: f64,
        zoom: f64,
    ) -> Option<RulerDragHandle> {
        if !y_from_page_top_pt.is_finite() {
            return None;
        }
        let tol = 6.0 / zoom.max(MIN_ZOOM);
        let mut best_row: Option<(NodeId, f64)> = None;
        for row in &self.table_rows {
            let dist = (y_from_page_top_pt - row.bottom_pt).abs();
            if dist <= tol && best_row.is_none_or(|(_, d)| dist < d) {
                best_row = Some((row.row_id, dist));
            }
        }
        if let Some((row_id, _)) = best_row {
            return Some(RulerDragHandle::TableRowBoundary { row_id });
        }
        if (y_from_page_top_pt - self.top_margin_pt).abs() <= tol {
            return Some(RulerDragHandle::TopMargin);
        }
        let bottom_edge = self.page_height_pt - self.bottom_margin_pt;
        if (y_from_page_top_pt - bottom_edge).abs() <= tol {
            return Some(RulerDragHandle::BottomMargin);
        }
        None
    }

    /// Snaps a page-relative horizontal ruler pointer coordinate (`x_from_page_left_pt`) to the
    /// active content-area grid when `enabled` is `true` and `alt_bypass` is `false`.
    #[must_use]
    pub fn snap_pointer_x_for_grid(
        &self,
        x_from_page_left_pt: f64,
        grid_spacing_pt: f64,
        enabled: bool,
        alt_bypass: bool,
    ) -> f64 {
        if !enabled || alt_bypass || !x_from_page_left_pt.is_finite() {
            return x_from_page_left_pt;
        }
        let rel = x_from_page_left_pt - self.left_margin_pt;
        let snapped = self.left_margin_pt + snap_pt_to_grid(rel, grid_spacing_pt, true, false);
        let printable_end = (self.page_width_pt - self.right_margin_pt).max(self.left_margin_pt);
        if x_from_page_left_pt >= self.left_margin_pt && x_from_page_left_pt <= printable_end {
            snapped.clamp(self.left_margin_pt, printable_end)
        } else {
            snapped
        }
    }

    /// Snaps a horizontal pointer coordinate according to `handle` (`LeftMargin`/`RightMargin` snap
    /// relative to the page edge; content handles snap relative to `left_margin_pt`).
    #[must_use]
    pub fn snap_pointer_x_for_handle(
        &self,
        handle: RulerDragHandle,
        x_from_page_left_pt: f64,
        grid_spacing_pt: f64,
        enabled: bool,
        alt_bypass: bool,
    ) -> f64 {
        if !enabled || alt_bypass || !x_from_page_left_pt.is_finite() {
            return x_from_page_left_pt;
        }
        match handle {
            RulerDragHandle::LeftMargin | RulerDragHandle::RightMargin => {
                let snapped = snap_pt_to_grid(x_from_page_left_pt, grid_spacing_pt, true, false);
                safe_clamp_f64(snapped, 0.0, self.page_width_pt, x_from_page_left_pt)
            }
            _ => self.snap_pointer_x_for_grid(
                x_from_page_left_pt,
                grid_spacing_pt,
                enabled,
                alt_bypass,
            ),
        }
    }

    /// Snaps a vertical pointer coordinate according to `handle` (`TopMargin`/`BottomMargin` snap
    /// relative to page top; table row boundaries snap relative to `top_margin_pt`).
    #[must_use]
    pub fn snap_pointer_y_for_handle(
        &self,
        handle: RulerDragHandle,
        y_from_page_top_pt: f64,
        grid_spacing_pt: f64,
        enabled: bool,
        alt_bypass: bool,
    ) -> f64 {
        if !enabled || alt_bypass || !y_from_page_top_pt.is_finite() {
            return y_from_page_top_pt;
        }
        match handle {
            RulerDragHandle::TopMargin | RulerDragHandle::BottomMargin => {
                let snapped = snap_pt_to_grid(y_from_page_top_pt, grid_spacing_pt, true, false);
                safe_clamp_f64(snapped, 0.0, self.page_height_pt, y_from_page_top_pt)
            }
            RulerDragHandle::TableRowBoundary { .. } => {
                let rel = y_from_page_top_pt - self.top_margin_pt;
                let snapped =
                    self.top_margin_pt + snap_pt_to_grid(rel, grid_spacing_pt, true, false);
                let body_end =
                    (self.page_height_pt - self.bottom_margin_pt).max(self.top_margin_pt);
                safe_clamp_f64(snapped, self.top_margin_pt, body_end, y_from_page_top_pt)
            }
            _ => y_from_page_top_pt,
        }
    }

    fn clamped_left_margin_pt(&self, x_pt: f64) -> f64 {
        let max_left = (self.page_width_pt - self.right_margin_pt - RULER_MIN_BODY_DIM_PT).max(0.0);
        safe_clamp_f64(x_pt, 0.0, max_left, self.left_margin_pt)
    }

    fn clamped_right_margin_pt(&self, x_pt: f64) -> f64 {
        let max_right = (self.page_width_pt - self.left_margin_pt - RULER_MIN_BODY_DIM_PT).max(0.0);
        safe_clamp_f64(
            self.page_width_pt - x_pt,
            0.0,
            max_right,
            self.right_margin_pt,
        )
    }

    fn clamped_top_margin_pt(&self, y_pt: f64) -> f64 {
        let max_top =
            (self.page_height_pt - self.bottom_margin_pt - RULER_MIN_BODY_DIM_PT).max(0.0);
        safe_clamp_f64(y_pt, 0.0, max_top, self.top_margin_pt)
    }

    fn clamped_bottom_margin_pt(&self, y_pt: f64) -> f64 {
        let max_bottom =
            (self.page_height_pt - self.top_margin_pt - RULER_MIN_BODY_DIM_PT).max(0.0);
        safe_clamp_f64(
            self.page_height_pt - y_pt,
            0.0,
            max_bottom,
            self.bottom_margin_pt,
        )
    }

    fn compute_column_drag_widths(&self, col_index: usize, x_pt: f64) -> Option<(f64, f64, f64)> {
        let info = self.columns.as_ref()?;
        let left_col = info.cols.get(col_index)?;
        let right_col = info.cols.get(col_index + 1)?;
        let gap = (right_col.x0_pt - left_col.x1_pt).max(0.0);
        let combined = ((right_col.x1_pt - left_col.x0_pt) - gap).max(2.0);
        let min_w = RULER_MIN_COLUMN_WIDTH_PT.min(combined * 0.5);
        let new_left = safe_clamp_f64(
            x_pt - gap * 0.5 - left_col.x0_pt,
            min_w,
            combined - min_w,
            (left_col.x1_pt - left_col.x0_pt).clamp(min_w, combined - min_w),
        );
        let divider_center_pt = left_col.x0_pt + new_left + gap * 0.5;
        Some((
            new_left,
            (combined - new_left).max(min_w),
            divider_center_pt,
        ))
    }

    fn compute_table_col_drag(&self, col_index: usize, x_pt: f64) -> Option<(f64, f64)> {
        let tbl = self.table_columns.as_ref()?;
        if col_index >= tbl.col_widths_pt.len() {
            return None;
        }
        let col_left = tbl.left_pt + tbl.col_widths_pt[..col_index].iter().sum::<f64>();
        if col_index + 1 < tbl.col_widths_pt.len() {
            let combined =
                (tbl.col_widths_pt[col_index] + tbl.col_widths_pt[col_index + 1]).max(2.0);
            let min_w = RULER_MIN_TABLE_COL_WIDTH_PT.min(combined * 0.5);
            let new_w = safe_clamp_f64(
                x_pt - col_left,
                min_w,
                combined - min_w,
                tbl.col_widths_pt[col_index],
            );
            Some((new_w, col_left + new_w))
        } else {
            let max_w = (self.page_width_pt - col_left).max(RULER_MIN_TABLE_COL_WIDTH_PT);
            let new_w = safe_clamp_f64(
                x_pt - col_left,
                RULER_MIN_TABLE_COL_WIDTH_PT,
                max_w,
                tbl.col_widths_pt[col_index],
            );
            Some((new_w, col_left + new_w))
        }
    }

    fn compute_table_row_drag(&self, row_id: NodeId, y_pt: f64) -> Option<(f64, f64)> {
        let row = self.table_rows.iter().find(|r| r.row_id == row_id)?;
        let max_h = (self.page_height_pt - self.bottom_margin_pt - row.top_pt)
            .clamp(RULER_MIN_TABLE_ROW_HEIGHT_PT, 1584.0);
        let cur_h = (row.bottom_pt - row.top_pt).max(RULER_MIN_TABLE_ROW_HEIGHT_PT);
        let new_h = safe_clamp_f64(
            y_pt - row.top_pt,
            RULER_MIN_TABLE_ROW_HEIGHT_PT,
            max_h,
            cur_h,
        );
        Some((new_h, row.top_pt + new_h))
    }

    /// Computes live drag readout offset (in points) for horizontal pointer X.
    #[must_use]
    pub fn drag_offset_for_pointer(
        &self,
        handle: RulerDragHandle,
        x_from_page_left_pt: f64,
    ) -> f64 {
        let max_offset = self.content_width_pt();
        match handle {
            RulerDragHandle::RightIndent => safe_clamp_f64(
                self.page_width_pt - self.right_margin_pt - x_from_page_left_pt,
                0.0,
                max_offset,
                self.right_indent_pt,
            ),
            RulerDragHandle::FirstLineIndent
            | RulerDragHandle::LeftIndent
            | RulerDragHandle::TabStop { .. } => safe_clamp_f64(
                x_from_page_left_pt - self.left_margin_pt,
                0.0,
                max_offset,
                0.0,
            ),
            RulerDragHandle::LeftMargin => self.clamped_left_margin_pt(x_from_page_left_pt),
            RulerDragHandle::RightMargin => self.clamped_right_margin_pt(x_from_page_left_pt),
            RulerDragHandle::ColumnBoundary { col_index } => self
                .compute_column_drag_widths(col_index, x_from_page_left_pt)
                .map_or(0.0, |(w, _, _)| w),
            RulerDragHandle::TableColumnBoundary { col_index, .. } => self
                .compute_table_col_drag(col_index, x_from_page_left_pt)
                .map_or(0.0, |(w, _)| w),
            RulerDragHandle::TopMargin
            | RulerDragHandle::BottomMargin
            | RulerDragHandle::TableRowBoundary { .. } => 0.0,
        }
    }

    /// Computes live page-relative X coordinate (in points) of a dragged horizontal handle.
    #[must_use]
    pub fn drag_page_pos_for_pointer(
        &self,
        handle: RulerDragHandle,
        x_from_page_left_pt: f64,
    ) -> f64 {
        let offset = self.drag_offset_for_pointer(handle, x_from_page_left_pt);
        match handle {
            RulerDragHandle::RightIndent => self.page_width_pt - self.right_margin_pt - offset,
            RulerDragHandle::FirstLineIndent
            | RulerDragHandle::LeftIndent
            | RulerDragHandle::TabStop { .. } => self.left_margin_pt + offset,
            RulerDragHandle::LeftMargin => offset,
            RulerDragHandle::RightMargin => self.page_width_pt - offset,
            RulerDragHandle::ColumnBoundary { col_index } => self
                .compute_column_drag_widths(col_index, x_from_page_left_pt)
                .map_or(x_from_page_left_pt, |(_, _, center)| center),
            RulerDragHandle::TableColumnBoundary { col_index, .. } => self
                .compute_table_col_drag(col_index, x_from_page_left_pt)
                .map_or(x_from_page_left_pt, |(_, edge)| edge),
            RulerDragHandle::TopMargin
            | RulerDragHandle::BottomMargin
            | RulerDragHandle::TableRowBoundary { .. } => x_from_page_left_pt,
        }
    }

    /// Computes live drag readout offset (in points) for vertical pointer Y.
    #[must_use]
    pub fn drag_offset_for_vertical_pointer(
        &self,
        handle: RulerDragHandle,
        y_from_page_top_pt: f64,
    ) -> f64 {
        match handle {
            RulerDragHandle::TopMargin => self.clamped_top_margin_pt(y_from_page_top_pt),
            RulerDragHandle::BottomMargin => self.clamped_bottom_margin_pt(y_from_page_top_pt),
            RulerDragHandle::TableRowBoundary { row_id } => self
                .compute_table_row_drag(row_id, y_from_page_top_pt)
                .map_or(0.0, |(h, _)| h),
            _ => 0.0,
        }
    }

    /// Computes live page-relative Y coordinate (in points) of a dragged vertical handle.
    #[must_use]
    pub fn drag_page_pos_for_vertical_pointer(
        &self,
        handle: RulerDragHandle,
        y_from_page_top_pt: f64,
    ) -> f64 {
        match handle {
            RulerDragHandle::TopMargin => self.clamped_top_margin_pt(y_from_page_top_pt),
            RulerDragHandle::BottomMargin => {
                self.page_height_pt - self.clamped_bottom_margin_pt(y_from_page_top_pt)
            }
            RulerDragHandle::TableRowBoundary { row_id } => self
                .compute_table_row_drag(row_id, y_from_page_top_pt)
                .map_or(y_from_page_top_pt, |(_, bottom)| bottom),
            _ => y_from_page_top_pt,
        }
    }

    /// Computes command JSON for `paragraph.indent` when releasing an indent drag at `x_from_page_left_pt`.
    #[must_use]
    pub fn indent_command_for_drag(
        &self,
        handle: RulerDragHandle,
        x_from_page_left_pt: f64,
    ) -> serde_json::Value {
        let max_x = (self.page_width_pt - self.right_margin_pt).max(self.left_margin_pt);
        let clamped_x = safe_clamp_f64(
            x_from_page_left_pt,
            self.left_margin_pt,
            max_x,
            self.left_margin_pt,
        );
        match handle {
            RulerDragHandle::LeftIndent => {
                let left_twips = ((clamped_x - self.left_margin_pt) * 20.0).round() as i64;
                json!({ "leftTwips": left_twips.clamp(0, 31_680) })
            }
            RulerDragHandle::FirstLineIndent => {
                let delta_pt = clamped_x - self.left_indent_marker_pt();
                if delta_pt >= 0.0 {
                    let twips = (delta_pt * 20.0).round() as i64;
                    json!({ "firstLineTwips": twips.clamp(0, 31_680) })
                } else {
                    let twips = ((-delta_pt) * 20.0).round() as i64;
                    json!({ "hangingTwips": twips.clamp(0, 31_680) })
                }
            }
            RulerDragHandle::RightIndent => {
                let right_twips = ((max_x - clamped_x) * 20.0).round() as i64;
                json!({ "rightTwips": right_twips.clamp(0, 31_680) })
            }
            _ => json!({}),
        }
    }

    /// Builds a `section.margins` command JSON payload for a margin drag release.
    #[must_use]
    pub fn margin_command_for_drag(
        &self,
        handle: RulerDragHandle,
        pointer_pt: f64,
    ) -> Option<serde_json::Value> {
        let to_twips = |pt: f64| -> i64 { ((pt * 20.0).round() as i64).clamp(0, 31_680) };
        match handle {
            RulerDragHandle::LeftMargin => {
                Some(json!({ "leftTwips": to_twips(self.clamped_left_margin_pt(pointer_pt)) }))
            }
            RulerDragHandle::RightMargin => {
                Some(json!({ "rightTwips": to_twips(self.clamped_right_margin_pt(pointer_pt)) }))
            }
            RulerDragHandle::TopMargin => {
                Some(json!({ "topTwips": to_twips(self.clamped_top_margin_pt(pointer_pt)) }))
            }
            RulerDragHandle::BottomMargin => {
                Some(json!({ "bottomTwips": to_twips(self.clamped_bottom_margin_pt(pointer_pt)) }))
            }
            _ => None,
        }
    }

    /// Builds a `section.columns` command JSON payload for dragging column gap `col_index`.
    #[must_use]
    pub fn column_command_for_drag(
        &self,
        col_index: usize,
        x_from_page_left_pt: f64,
    ) -> Option<serde_json::Value> {
        let info = self.columns.as_ref()?;
        let n = info.cols.len();
        if n < 2 || col_index + 1 >= n {
            return None;
        }
        let (new_left_pt, new_right_pt, _) =
            self.compute_column_drag_widths(col_index, x_from_page_left_pt)?;
        let mut widths_twips: Vec<i64> = info
            .cols
            .iter()
            .map(|c| (((c.x1_pt - c.x0_pt) * 20.0).round() as i64).clamp(1, 63_360))
            .collect();
        let pair_total_twips = (widths_twips[col_index] + widths_twips[col_index + 1]).max(2);
        let new_left_twips =
            ((new_left_pt * 20.0).round() as i64).clamp(1, (pair_total_twips - 1).max(1));
        let new_right_twips = (pair_total_twips - new_left_twips).clamp(1, 63_360);
        let _ = new_right_pt;
        widths_twips[col_index] = new_left_twips;
        widths_twips[col_index + 1] = new_right_twips;

        let spaces_twips: Vec<i64> = info
            .cols
            .windows(2)
            .map(|pair| {
                let gap = (pair[1].x0_pt - pair[0].x1_pt).max(0.0);
                ((gap * 20.0).round() as i64).clamp(0, 31_680)
            })
            .collect();

        let cols_json: Vec<serde_json::Value> = if info.bidi {
            (0..n)
                .rev()
                .map(|vis_idx| {
                    let mut entry = json!({ "widthTwips": widths_twips[vis_idx] });
                    if vis_idx > 0
                        && let Some(obj) = entry.as_object_mut()
                    {
                        obj.insert("spaceTwips".to_owned(), json!(spaces_twips[vis_idx - 1]));
                    }
                    entry
                })
                .collect()
        } else {
            (0..n)
                .map(|vis_idx| {
                    let mut entry = json!({ "widthTwips": widths_twips[vis_idx] });
                    if vis_idx + 1 < n
                        && let Some(obj) = entry.as_object_mut()
                    {
                        obj.insert("spaceTwips".to_owned(), json!(spaces_twips[vis_idx]));
                    }
                    entry
                })
                .collect()
        };

        let default_space_twips = ((info.default_space_pt * 20.0).round() as i64).clamp(0, 31_680);
        Some(json!({
            "count": n,
            "spaceTwips": default_space_twips,
            "equalWidth": false,
            "separator": info.separator,
            "cols": cols_json,
        }))
    }

    /// Builds a `table.columnWidths` command JSON payload for dragging table column edge `col_index`.
    #[must_use]
    pub fn table_column_command_for_drag(
        &self,
        table_id: NodeId,
        col_index: usize,
        x_from_page_left_pt: f64,
    ) -> Option<serde_json::Value> {
        let tbl = self.table_columns.as_ref()?;
        if tbl.table_id != table_id || col_index >= tbl.col_widths_pt.len() {
            return None;
        }
        let (new_w_pt, _) = self.compute_table_col_drag(col_index, x_from_page_left_pt)?;
        let mut widths_twips: Vec<i64> = tbl
            .col_widths_pt
            .iter()
            .map(|&w| ((w * 20.0).round() as i64).clamp(1, 63_360))
            .collect();
        if col_index + 1 < widths_twips.len() {
            let combined = (widths_twips[col_index] + widths_twips[col_index + 1]).max(2);
            let min_twips = 360_i64.min(combined / 2).max(1);
            let next_i = ((new_w_pt * 20.0).round() as i64)
                .clamp(min_twips, (combined - min_twips).max(min_twips));
            widths_twips[col_index] = next_i;
            widths_twips[col_index + 1] = (combined - next_i).clamp(1, 63_360);
        } else {
            widths_twips[col_index] = ((new_w_pt * 20.0).round() as i64).clamp(360, 63_360);
        }
        Some(json!({
            "tableId": table_id.0,
            "widthsTwips": widths_twips,
        }))
    }

    /// Builds a `table.rowHeight` command JSON payload (`rule: "exact"`, `>= 12 pt`) for row `row_id`.
    #[must_use]
    pub fn table_row_command_for_drag(
        &self,
        row_id: NodeId,
        y_from_page_top_pt: f64,
    ) -> Option<serde_json::Value> {
        let (new_h_pt, _) = self.compute_table_row_drag(row_id, y_from_page_top_pt)?;
        let height_twips = ((new_h_pt * 20.0).round() as i64).clamp(240, 31_680);
        Some(json!({
            "rowId": row_id.0,
            "heightTwips": height_twips,
            "rule": "exact",
        }))
    }

    /// Builds a `paragraph.tabs` payload that removes the tab stop at `index`.
    #[must_use]
    pub fn clear_tab_stop_command(&self, index: usize) -> Option<serde_json::Value> {
        let mut active: Vec<&ResolvedTabStop> = Vec::new();
        for (idx, stop) in self.tab_stops.iter().enumerate() {
            if stop.alignment == TabStopAlignment::Clear || idx == index {
                continue;
            }
            active.push(stop);
        }
        if index >= self.tab_stops.len() {
            return None;
        }
        let mut clear_twips: BTreeSet<i64> = self
            .cleared_tab_positions_twips
            .iter()
            .map(|&p| i64::from(p))
            .collect();
        let mut stops_json = Vec::with_capacity(active.len());
        for stop in active {
            let pos = (stop.position_pt * 20.0).round() as i64;
            clear_twips.insert(pos);
            stops_json.push(serde_json::json!({
                "positionTwips": pos,
                "alignment": tab_alignment_wire(stop.alignment),
                "leader": tab_leader_wire(stop.leader),
            }));
        }
        let in_force: Vec<i64> = clear_twips.into_iter().collect();
        Some(serde_json::json!({
            "stops": stops_json,
            "inForcePositionsTwips": in_force,
        }))
    }

    /// Builds a `format.tabs` / `paragraph.tabs` command JSON payload when clicking horizontal ruler at `x_from_page_left_pt`.
    #[must_use]
    pub fn tab_command_for_ruler_click(
        &self,
        x_from_page_left_pt: f64,
    ) -> Option<serde_json::Value> {
        let printable_end = self.page_width_pt - self.right_margin_pt;
        if !x_from_page_left_pt.is_finite()
            || x_from_page_left_pt < self.left_margin_pt
            || x_from_page_left_pt > printable_end
        {
            return None;
        }
        let rel_pt = x_from_page_left_pt - self.left_margin_pt;
        let target_twips = (rel_pt * 20.0).round() as i64;
        if !(0..=31_680).contains(&target_twips) {
            return None;
        }

        let toggle_tolerance_twips = 120_i64;
        let mut next_stops: Vec<(i64, &'static str, &'static str)> = Vec::new();
        let mut clear_twips: BTreeSet<i64> = self
            .cleared_tab_positions_twips
            .iter()
            .map(|&p| i64::from(p))
            .collect();
        let mut toggled_existing = false;

        for stop in &self.tab_stops {
            let pos_twips = (stop.position_pt * 20.0).round() as i64;
            if stop.alignment == TabStopAlignment::Clear {
                clear_twips.insert(pos_twips);
                continue;
            }
            if !toggled_existing && (pos_twips - target_twips).abs() <= toggle_tolerance_twips {
                toggled_existing = true;
                clear_twips.insert(pos_twips);
                continue;
            }
            next_stops.push((
                pos_twips,
                tab_alignment_wire(stop.alignment),
                tab_leader_wire(stop.leader),
            ));
        }

        if !toggled_existing {
            clear_twips.remove(&target_twips);
            next_stops.push((
                target_twips,
                ruler_tab_alignment_wire(self.active_tab_alignment),
                "none",
            ));
        }
        build_tabs_json_payload(next_stops, clear_twips)
    }

    /// Builds a `paragraph.tabs` command JSON payload when dragging or pulling off `tab_stops[index]`.
    #[must_use]
    pub fn tab_command_for_drag(
        &self,
        index: usize,
        x_from_page_left_pt: f64,
        delete: bool,
    ) -> Option<serde_json::Value> {
        let dragged = self.tab_stops.get(index)?;
        if dragged.alignment == TabStopAlignment::Clear {
            return None;
        }
        let printable_end = (self.page_width_pt - self.right_margin_pt).max(self.left_margin_pt);
        let clamped_x = safe_clamp_f64(
            x_from_page_left_pt,
            self.left_margin_pt,
            printable_end,
            self.left_margin_pt + dragged.position_pt,
        );
        let target_twips =
            (((clamped_x - self.left_margin_pt) * 20.0).round() as i64).clamp(0, 31_680);

        let mut next_stops: Vec<(i64, &'static str, &'static str)> = Vec::new();
        let mut clear_twips: BTreeSet<i64> = self
            .cleared_tab_positions_twips
            .iter()
            .map(|&p| i64::from(p))
            .collect();

        for (i, stop) in self.tab_stops.iter().enumerate() {
            let pos_twips = (stop.position_pt * 20.0).round() as i64;
            if stop.alignment == TabStopAlignment::Clear {
                clear_twips.insert(pos_twips);
                continue;
            }
            if i == index {
                if delete {
                    clear_twips.insert(pos_twips);
                } else {
                    if pos_twips != target_twips {
                        clear_twips.insert(pos_twips);
                    }
                    clear_twips.remove(&target_twips);
                    next_stops.push((
                        target_twips,
                        tab_alignment_wire(stop.alignment),
                        tab_leader_wire(stop.leader),
                    ));
                }
            } else {
                next_stops.push((
                    pos_twips,
                    tab_alignment_wire(stop.alignment),
                    tab_leader_wire(stop.leader),
                ));
            }
        }
        build_tabs_json_payload(next_stops, clear_twips)
    }

    /// Resolves `(command_id, params)` for any active [`RulerDragState`] on release.
    #[must_use]
    pub fn command_for_drag(
        &self,
        drag: &RulerDragState,
        pointer_coord_pt: f64,
    ) -> Option<(&'static str, serde_json::Value)> {
        match drag.handle {
            RulerDragHandle::FirstLineIndent
            | RulerDragHandle::LeftIndent
            | RulerDragHandle::RightIndent => Some((
                "paragraph.indent",
                self.indent_command_for_drag(drag.handle, pointer_coord_pt),
            )),
            RulerDragHandle::LeftMargin
            | RulerDragHandle::RightMargin
            | RulerDragHandle::TopMargin
            | RulerDragHandle::BottomMargin => self
                .margin_command_for_drag(drag.handle, pointer_coord_pt)
                .map(|p| ("section.margins", p)),
            RulerDragHandle::ColumnBoundary { col_index } => self
                .column_command_for_drag(col_index, pointer_coord_pt)
                .map(|p| ("section.columns", p)),
            RulerDragHandle::TableColumnBoundary {
                table_id,
                col_index,
            } => self
                .table_column_command_for_drag(table_id, col_index, pointer_coord_pt)
                .map(|p| ("table.columnWidths", p)),
            RulerDragHandle::TableRowBoundary { row_id } => self
                .table_row_command_for_drag(row_id, pointer_coord_pt)
                .map(|p| ("table.rowHeight", p)),
            RulerDragHandle::TabStop { index } => self
                .tab_command_for_drag(index, pointer_coord_pt, drag.is_pull_off_delete())
                .map(|p| ("paragraph.tabs", p)),
        }
    }

    /// Builds a [`RulerDragGuide`] for rendering dashed drag guide lines & readout tooltips over the active page.
    #[must_use]
    pub fn drag_guide_for_state(&self, drag: RulerDragState) -> RulerDragGuide {
        let axis = if drag.handle.is_vertical() {
            RulerGuideAxis::Horizontal
        } else {
            RulerGuideAxis::Vertical
        };
        let value = drag.current_offset_pt / self.unit.points_per_major_unit();
        let readout = SharedString::from(format!("{value:.2} {}", self.unit.suffix()));
        RulerDragGuide {
            page_index: self.page_index,
            axis,
            pos_pt: drag.current_page_pos_pt,
            readout,
            is_pull_off_delete: drag.is_pull_off_delete(),
        }
    }
}

fn build_tabs_json_payload(
    mut next_stops: Vec<(i64, &'static str, &'static str)>,
    mut clear_twips: BTreeSet<i64>,
) -> Option<serde_json::Value> {
    next_stops.sort_by_key(|(pos, _, _)| *pos);
    for (pos, _, _) in &next_stops {
        clear_twips.remove(pos);
    }
    let stops_json: Vec<serde_json::Value> = next_stops
        .into_iter()
        .map(|(pos, align, leader)| {
            json!({
                "positionTwips": pos,
                "alignment": align,
                "leader": leader,
            })
        })
        .collect();
    let clear_vec: Vec<i64> = clear_twips.into_iter().collect();
    Some(json!({
        "stops": stops_json,
        "inForcePositionsTwips": clear_vec,
    }))
}

fn extract_cleared_tab_positions(p_pr: Option<&OoxmlElement>) -> Vec<i32> {
    let Some(pr) = p_pr else {
        return Vec::new();
    };
    let mut cleared = BTreeSet::new();
    for child in &pr.children {
        let Some(tabs) = child.as_element().filter(|e| e.is_wml("tabs")) else {
            continue;
        };
        for tab_node in &tabs.children {
            let Some(tab) = tab_node.as_element().filter(|e| e.is_wml("tab")) else {
                continue;
            };
            if tab.wml_attr("val") == Some("clear")
                && let Some(pos) = tab
                    .wml_attr("pos")
                    .and_then(|s| s.trim().parse::<i32>().ok())
            {
                cleared.insert(pos);
            }
        }
    }
    cleared.into_iter().collect()
}

fn find_governing_sect_pr_in_body(
    main_part: &rocx_store::OoxmlPart,
    target_para_id: NodeId,
) -> Option<&OoxmlElement> {
    let body = main_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))?;
    let mut seen_target = false;
    for child in &body.children {
        let Some(el) = child.as_element() else {
            continue;
        };
        if el.is_wml("sectPr") {
            return Some(el.as_ref());
        }
        if !seen_target && find_element_by_id(el, target_para_id, 0).is_some() {
            seen_target = true;
        }
        if seen_target
            && el.is_wml("p")
            && let Some(ppr) = el
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.is_wml("pPr"))
            && let Some(sect) = ppr
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.is_wml("sectPr"))
        {
            return Some(sect.as_ref());
        }
    }
    None
}

fn extract_columns_info(
    active_page: &PageLayout,
    main_part: &rocx_store::OoxmlPart,
    caret_para_id: NodeId,
) -> Option<RulerColumnsInfo> {
    let mut bands: Vec<Vec<&rocx_layout::SectionColumnBox>> = Vec::new();
    for col in active_page.columns.iter() {
        if col.column_index == 0 || bands.is_empty() {
            bands.push(vec![col]);
        } else if let Some(last) = bands.last_mut() {
            last.push(col);
        }
    }
    let band = bands
        .iter()
        .find(|b| {
            b.iter()
                .any(|c| block_slice_contains_paragraph(&c.blocks, caret_para_id, 0))
        })
        .or_else(|| bands.last())?;
    if band.len() < 2 {
        return None;
    }

    let mut cols: Vec<RulerSectionColumn> = band
        .iter()
        .map(|c| RulerSectionColumn {
            x0_pt: c.rect.x0,
            x1_pt: c.rect.x1,
        })
        .collect();
    cols.sort_by(|a, b| a.x0_pt.total_cmp(&b.x0_pt));

    let sect_pr = find_governing_sect_pr_in_body(main_part, caret_para_id);
    let cols_elem = sect_pr.and_then(|s| {
        s.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.is_wml("cols"))
    });
    let separator = cols_elem.and_then(|c| c.wml_attr("sep")).is_some_and(|v| {
        !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off"
        )
    });
    let sec_bidi = sect_pr.is_some_and(|s| {
        s.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| c.is_wml("bidi") && c.wml_attr("val").is_none_or(|v| v != "0" && v != "false"))
    });
    let bidi = cols_elem
        .and_then(|c| c.wml_attr("bidi"))
        .map_or(sec_bidi, |v| {
            !matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "off"
            )
        });
    let default_space_pt = cols_elem
        .and_then(|c| c.wml_attr("space"))
        .and_then(|s| s.trim().parse::<i64>().ok())
        .map_or(36.0, |tw| (tw as f64 / 20.0).max(0.0));

    Some(RulerColumnsInfo {
        cols,
        separator,
        bidi,
        default_space_pt,
    })
}

fn find_innermost_table_in_blocks(
    blocks: &[BlockBox],
    target_para: NodeId,
    depth: usize,
) -> Option<&TableBox> {
    if depth >= 16 {
        return None;
    }
    for block in blocks {
        if let BlockBox::Table(tbl) = block
            && block_slice_contains_paragraph(std::slice::from_ref(block), target_para, depth)
        {
            for row in tbl.rows.iter() {
                for cell in row.cells.iter() {
                    if let Some(deeper) =
                        find_innermost_table_in_blocks(&cell.blocks, target_para, depth + 1)
                    {
                        return Some(deeper);
                    }
                }
            }
            return Some(tbl.as_ref());
        }
    }
    None
}

fn find_active_table_on_page(page: &PageLayout, target_para: NodeId) -> Option<&TableBox> {
    page.columns
        .iter()
        .find_map(|c| find_innermost_table_in_blocks(&c.blocks, target_para, 0))
        .or_else(|| {
            page.headers
                .iter()
                .find_map(|h| find_innermost_table_in_blocks(&h.blocks, target_para, 0))
        })
        .or_else(|| {
            page.footers
                .iter()
                .find_map(|f| find_innermost_table_in_blocks(&f.blocks, target_para, 0))
        })
        .or_else(|| find_innermost_table_in_blocks(&page.footnotes, target_para, 0))
        .or_else(|| find_innermost_table_in_blocks(&page.endnotes, target_para, 0))
}

fn read_xml_tbl_grid_widths_pt(part: Option<&rocx_store::OoxmlPart>, table_id: NodeId) -> Vec<f64> {
    let Some(tbl_elem) = part.and_then(|p| find_element_by_id(&p.root, table_id, 0)) else {
        return Vec::new();
    };
    let Some(grid) = tbl_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tblGrid"))
    else {
        return Vec::new();
    };
    grid.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("gridCol"))
        .filter_map(|gc| gc.wml_attr("w").and_then(|s| s.trim().parse::<i64>().ok()))
        .map(|tw| (tw as f64 / 20.0).max(1.0))
        .collect()
}

fn extract_active_table_info(
    active_page: &PageLayout,
    part: Option<&rocx_store::OoxmlPart>,
    caret_para_id: NodeId,
) -> (Option<RulerTableColumnsInfo>, Vec<RulerTableRowInfo>) {
    let Some(tbl) = find_active_table_on_page(active_page, caret_para_id) else {
        return (None, Vec::new());
    };
    let rows: Vec<RulerTableRowInfo> = tbl
        .rows
        .iter()
        .map(|r| RulerTableRowInfo {
            row_id: r.node_id,
            top_pt: r.rect.y0,
            bottom_pt: r.rect.y1,
        })
        .collect();

    let cell_max_cols = tbl
        .rows
        .iter()
        .flat_map(|r| r.cells.iter())
        .map(|c| c.col_index + c.grid_span)
        .max()
        .unwrap_or(0);
    let xml_grid = read_xml_tbl_grid_widths_pt(part, tbl.node_id);
    let num_cols = cell_max_cols.max(xml_grid.len());
    if num_cols == 0 {
        return (None, rows);
    }

    let mut widths: Vec<Option<f64>> = vec![None; num_cols];
    for row in tbl.rows.iter() {
        for cell in row.cells.iter() {
            if cell.grid_span == 1 && cell.col_index < num_cols && widths[cell.col_index].is_none()
            {
                let w = cell.rect.width();
                if w.is_finite() && w > 0.0 {
                    widths[cell.col_index] = Some(w);
                }
            }
        }
    }
    let resolved_sum: f64 = widths.iter().flatten().sum();
    let missing_count = widths.iter().filter(|w| w.is_none()).count();
    let fallback_w = if missing_count > 0 {
        ((tbl.rect.width() - resolved_sum).max(18.0 * missing_count as f64)) / missing_count as f64
    } else {
        18.0
    };
    let col_widths_pt: Vec<f64> = widths
        .into_iter()
        .enumerate()
        .map(|(i, opt)| {
            opt.or_else(|| xml_grid.get(i).copied())
                .unwrap_or(fallback_w)
                .max(1.0)
        })
        .collect();

    let cols_info = RulerTableColumnsInfo {
        table_id: tbl.node_id,
        left_pt: tbl.rect.x0,
        col_widths_pt,
    };
    (Some(cols_info), rows)
}

/// Converts alignment enum to the JSON wire string expected by `"paragraph.tabs"`.
#[must_use]
pub const fn tab_alignment_wire(alignment: TabStopAlignment) -> &'static str {
    match alignment {
        TabStopAlignment::Left => "left",
        TabStopAlignment::Center => "center",
        TabStopAlignment::Right => "right",
        TabStopAlignment::Decimal => "decimal",
        TabStopAlignment::Bar => "bar",
        TabStopAlignment::Clear => "clear",
        TabStopAlignment::Num => "num",
    }
}

/// Converts leader enum to the JSON wire string expected by `"paragraph.tabs"`.
#[must_use]
pub const fn tab_leader_wire(leader: TabStopLeader) -> &'static str {
    match leader {
        TabStopLeader::None => "none",
        TabStopLeader::Dot => "dot",
        TabStopLeader::Hyphen => "hyphen",
        TabStopLeader::Underscore => "underscore",
        TabStopLeader::Heavy => "heavy",
        TabStopLeader::MiddleDot => "middleDot",
    }
}

fn page_contains_paragraph(page: &rocx_layout::PageLayout, target_id: NodeId) -> bool {
    page.columns
        .iter()
        .any(|col| block_slice_contains_paragraph(&col.blocks, target_id, 0))
        || page
            .headers
            .iter()
            .any(|h| block_slice_contains_paragraph(&h.blocks, target_id, 0))
        || page
            .footers
            .iter()
            .any(|f| block_slice_contains_paragraph(&f.blocks, target_id, 0))
        || block_slice_contains_paragraph(&page.footnotes, target_id, 0)
        || block_slice_contains_paragraph(&page.endnotes, target_id, 0)
}

fn block_slice_contains_paragraph(blocks: &[BlockBox], target_id: NodeId, depth: usize) -> bool {
    if depth >= 16 {
        return false;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(p) if p.paragraph_id == target_id => return true,
            BlockBox::Paragraph(_) => {}
            BlockBox::Table(tbl) => {
                for row in tbl.rows.iter() {
                    for cell in row.cells.iter() {
                        if block_slice_contains_paragraph(&cell.blocks, target_id, depth + 1) {
                            return true;
                        }
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
    false
}

fn find_element_by_id(
    elem: &OoxmlElement,
    target_id: NodeId,
    depth: usize,
) -> Option<&OoxmlElement> {
    if elem.id == target_id {
        return Some(elem);
    }
    if depth >= 256 {
        return None;
    }
    for child in &elem.children {
        if let Some(child_elem) = child.as_element()
            && let Some(found) = find_element_by_id(child_elem, target_id, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

/// Paired scheduled tile metadata and resolved cached `RenderImage` passed into GPUI paint.
#[derive(Debug, Clone)]
pub struct PaintTileSlice {
    pub scheduled: ScheduledTile,
    pub image: Option<Arc<RenderImage>>,
}

pub fn patch_tile_image_in_slices(
    slices: &mut [PaintTileSlice],
    key: crate::tile_cache::TileKey,
    image: &Arc<RenderImage>,
) -> bool {
    let mut updated = false;
    for slice in slices {
        if slice.scheduled.key == key {
            slice.image = Some(Arc::clone(image));
            updated = true;
        }
    }
    updated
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

fn classify_extension_kind(resolved: &Path) -> Option<bool> {
    let ext = resolved
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)?;
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "jxl" | "gif" | "bmp" | "tif" | "tiff" | "svg" => {
            Some(true)
        }
        "docx" | "dotx" | "doc" | "md" | "markdown" | "odt" | "fodt" | "hwpx" | "rtf" | "txt"
        | "html" | "htm" | "epub" | "wpd" | "wp" | "pdf" => Some(false),
        _ => None,
    }
}

fn reject_dropped_path(
    path: &Path,
    reason: DroppedPathRejectionReason,
    detail: impl Into<String>,
) -> RejectedDroppedPath {
    RejectedDroppedPath {
        path: path.to_path_buf(),
        reason,
        detail: detail.into(),
    }
}

fn validate_and_classify_single_drop(
    raw_path: &Path,
    sandbox: &PathSandbox,
) -> Result<DroppedFileKind, RejectedDroppedPath> {
    let resolved = sandbox.resolve_read_path(raw_path).map_err(|err| {
        let reason = if matches!(err, CommandError::SandboxViolation(_)) {
            DroppedPathRejectionReason::SandboxBlocked
        } else {
            DroppedPathRejectionReason::IoError
        };
        reject_dropped_path(raw_path, reason, err.to_string())
    })?;
    let raw_meta = std::fs::symlink_metadata(raw_path).map_err(|err| {
        reject_dropped_path(
            raw_path,
            DroppedPathRejectionReason::IoError,
            err.to_string(),
        )
    })?;
    if raw_meta.file_type().is_symlink() {
        return Err(reject_dropped_path(
            raw_path,
            DroppedPathRejectionReason::SymlinkRejected,
            "symbolic link rejected",
        ));
    }
    let res_meta = if resolved == raw_path {
        raw_meta.clone()
    } else {
        std::fs::symlink_metadata(&resolved).map_err(|err| {
            reject_dropped_path(
                raw_path,
                DroppedPathRejectionReason::IoError,
                err.to_string(),
            )
        })?
    };
    if res_meta.file_type().is_symlink() {
        return Err(reject_dropped_path(
            raw_path,
            DroppedPathRejectionReason::SymlinkRejected,
            "resolved symbolic link rejected",
        ));
    }
    if !raw_meta.file_type().is_file() || !res_meta.file_type().is_file() {
        return Err(reject_dropped_path(
            raw_path,
            DroppedPathRejectionReason::NotRegularFile,
            "dropped path is not a regular file",
        ));
    }
    let size_bytes = res_meta.len();
    if size_bytes > MAX_EXTERNAL_DROP_FILE_BYTES {
        return Err(reject_dropped_path(
            raw_path,
            DroppedPathRejectionReason::FileTooLarge {
                size_bytes,
                max_bytes: MAX_EXTERNAL_DROP_FILE_BYTES,
            },
            format!("file size {size_bytes} exceeds {MAX_EXTERNAL_DROP_FILE_BYTES} bytes"),
        ));
    }
    match classify_extension_kind(&resolved) {
        Some(true) => Ok(DroppedFileKind::Image(resolved)),
        Some(false) => Ok(DroppedFileKind::Document(resolved)),
        None => Err(reject_dropped_path(
            raw_path,
            DroppedPathRejectionReason::UnsupportedExtension,
            "unsupported file extension",
        )),
    }
}

/// Validates and classifies externally dropped OS `paths` against `sandbox`, rejecting symlinks,
/// non-regular files, outside-sandbox paths, files exceeding `32 MiB`, and unknown extensions.
#[must_use]
pub fn classify_dropped_paths(paths: &[PathBuf], sandbox: &PathSandbox) -> DroppedPathsPlan {
    let mut plan = DroppedPathsPlan::default();
    for raw_path in paths {
        match validate_and_classify_single_drop(raw_path, sandbox) {
            Ok(DroppedFileKind::Image(resolved)) => plan.images.push(resolved),
            Ok(DroppedFileKind::Document(resolved)) => plan.documents.push(resolved),
            Err(rejected) => plan.rejected.push(rejected),
        }
    }
    plan
}

fn rejection_reason_key(reason: DroppedPathRejectionReason) -> &'static str {
    match reason {
        DroppedPathRejectionReason::SandboxBlocked => "canvas.dropReasonSandbox",
        DroppedPathRejectionReason::SymlinkRejected => "canvas.dropReasonSymlink",
        DroppedPathRejectionReason::NotRegularFile => "canvas.dropReasonNotFile",
        DroppedPathRejectionReason::FileTooLarge { .. } => "canvas.dropReasonTooLarge",
        DroppedPathRejectionReason::UnsupportedExtension => "canvas.dropReasonUnsupported",
        DroppedPathRejectionReason::IoError => "canvas.dropReasonIo",
    }
}

fn truncate_drop_param(value: &str) -> &str {
    const MAX_PARAM_BYTES: usize = 96;
    if value.len() <= MAX_PARAM_BYTES {
        return value;
    }
    let mut end = MAX_PARAM_BYTES;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

/// Formats a localized non-blocking summary banner for rejected dropped paths.
#[must_use]
pub fn format_rejected_drops_banner(rejected: &[RejectedDroppedPath], locale: Locale) -> String {
    let cat = catalog(locale);
    let Some(first) = rejected.first() else {
        return String::new();
    };
    let reason_text = cat.translate(rejection_reason_key(first.reason));
    if rejected.len() == 1 {
        let name = first
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| first.path.display().to_string());
        let bounded_name = truncate_drop_param(&name);
        let bounded_reason = truncate_drop_param(&reason_text);
        cat.format(
            "canvas.dropRejectedSingle",
            &[("name", bounded_name), ("reason", bounded_reason)],
        )
        .unwrap_or_else(|_| cat.translate("canvas.dropRejectedSingle"))
    } else {
        let count_str = rejected.len().to_string();
        let bounded_reason = truncate_drop_param(&reason_text);
        cat.format(
            "canvas.dropRejectedMultiple",
            &[("count", &count_str), ("reason", bounded_reason)],
        )
        .unwrap_or_else(|_| cat.translate("canvas.dropRejectedMultiple"))
    }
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

/// Returns `true` when the platform text-drag-copy modifier (`Option` on macOS, `Ctrl` elsewhere) is held.
#[must_use]
pub const fn is_drag_copy_modifier(modifiers: &Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        modifiers.alt
    } else {
        modifiers.control
    }
}

/// Arms a [`TextMoveDragState`] if `(page_index, page_pt)` falls inside an editable non-collapsed
/// selection.
pub(crate) fn try_arm_text_move_drag(
    session: &mut EditorSession,
    page_index: usize,
    page_pt: (f64, f64),
    anchor_window_pt_px: (f64, f64),
    copy_mode: bool,
) -> Option<TextMoveDragState> {
    if !is_page_point_inside_active_selection(session, page_index, page_pt) {
        return None;
    }
    Some(TextMoveDragState {
        source_story: session.selection().story().clone(),
        source_selection: session.ordered_selection(),
        anchor_page_index: page_index,
        anchor_page_pt: page_pt,
        anchor_window_pt_px,
        current_window_pt_px: anchor_window_pt_px,
        activated: false,
        target_caret: None,
        copy_mode,
    })
}

/// Updates `drag` activation threshold (`>= 4 px`), live `copy_mode`, and projected drop caret.
pub(crate) fn update_text_move_drag(
    drag: &mut TextMoveDragState,
    session: &mut EditorSession,
    geometry: &DocumentViewportGeometry,
    origin_px: (f64, f64),
    window_pt_px: (f64, f64),
    copy_mode: bool,
) {
    drag.current_window_pt_px = window_pt_px;
    drag.copy_mode = copy_mode;
    let dist_px = (window_pt_px.0 - drag.anchor_window_pt_px.0)
        .hypot(window_pt_px.1 - drag.anchor_window_pt_px.1);
    if !drag.activated && dist_px >= TEXT_MOVE_ACTIVATION_THRESHOLD_PX {
        drag.activated = true;
    }
    if drag.activated {
        drag.target_caret = geometry
            .window_to_nearest_page_point(origin_px, (0.0, 0.0), window_pt_px)
            .and_then(|(page_idx, page_pt)| {
                project_text_move_target(
                    session,
                    &drag.source_story,
                    &drag.source_selection.start.part_id,
                    page_idx,
                    page_pt,
                )
            });
    }
}

/// Finalizes a `TextMove` pointer gesture: collapses on `< 4 px` click or commits atomic
/// `edit.moveRange` (ignoring self-drops when `!copy_mode`).
pub(crate) fn finish_text_move_drag(
    drag: TextMoveDragState,
    session: &mut EditorSession,
    geometry: &DocumentViewportGeometry,
    origin_px: (f64, f64),
    final_window_pt_px: Option<(f64, f64)>,
    copy_mode: bool,
) -> Result<TextMoveOutcome, CommandError> {
    if !drag.activated {
        let _ = hit_test_and_select_at_page_point(
            session,
            drag.anchor_page_index,
            drag.anchor_page_pt,
            false,
        );
        return Ok(TextMoveOutcome::CollapsedClick);
    }
    let resolved_target = final_window_pt_px
        .and_then(|wpt| geometry.window_to_nearest_page_point(origin_px, (0.0, 0.0), wpt))
        .and_then(|(page_idx, page_pt)| {
            project_text_move_target(
                session,
                &drag.source_story,
                &drag.source_selection.start.part_id,
                page_idx,
                page_pt,
            )
        })
        .or(drag.target_caret);
    let Some((target_pos, _)) = resolved_target else {
        return Ok(TextMoveOutcome::NoOp);
    };
    if is_text_move_self_drop(
        session,
        &drag.source_story,
        &drag.source_selection,
        &target_pos,
        copy_mode,
    ) {
        return Ok(TextMoveOutcome::NoOp);
    }
    let changed = commit_text_move_range(
        session,
        &drag.source_story,
        &drag.source_selection,
        &target_pos,
        copy_mode,
    )?;
    if !changed {
        return Ok(TextMoveOutcome::NoOp);
    }
    Ok(if copy_mode {
        TextMoveOutcome::Copied
    } else {
        TextMoveOutcome::Moved
    })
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

#[inline]
fn should_select_sdt_control_on_canvas_click(control_kind: &str) -> bool {
    !is_legacy_form_control_kind(control_kind)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CanvasShortcutRoute {
    NewBlank,
    Save,
    NewCommentComposer,
    ActivateSlot(&'static str),
    RunCommand,
}

fn classify_canvas_shortcut_route(req: &CommandRequest) -> CanvasShortcutRoute {
    match req.command.as_str() {
        "file.newBlank" => CanvasShortcutRoute::NewBlank,
        "file.save" => CanvasShortcutRoute::Save,
        "comment.create" if req.params["text"].as_str().is_none_or(str::is_empty) => {
            CanvasShortcutRoute::NewCommentComposer
        }
        "view.printPreview" => CanvasShortcutRoute::ActivateSlot("view.printPreview"),
        "view.toggleFullScreen" => CanvasShortcutRoute::ActivateSlot("view.fullScreen"),
        "view.toggleRibbonCollapsed" => CanvasShortcutRoute::ActivateSlot("view.ribbonCollapsed"),
        "insert.markIndexEntry" if req.params.as_object().is_some_and(|m| m.is_empty()) => {
            CanvasShortcutRoute::ActivateSlot("insert.markIndexEntry")
        }
        "insert.markTcEntry" if req.params.as_object().is_some_and(|m| m.is_empty()) => {
            CanvasShortcutRoute::ActivateSlot("insert.markTcEntry")
        }
        "insert.equation" if req.params.as_object().is_some_and(|m| m.is_empty()) => {
            CanvasShortcutRoute::ActivateSlot("insert.equation")
        }
        "proof.checkDocument" if req.params.as_object().is_none_or(|m| m.is_empty()) => {
            CanvasShortcutRoute::ActivateSlot("tools.spelling")
        }
        "proof.thesaurusLookup" if req.params.as_object().is_none_or(|m| m.is_empty()) => {
            CanvasShortcutRoute::ActivateSlot("tools.thesaurus")
        }
        _ => CanvasShortcutRoute::RunCommand,
    }
}

#[derive(Debug, Clone, PartialEq)]
enum CanvasKeyDownHandling {
    Handle(KeyDispatch),
    LetInputHandlerDeliver,
}

fn dispatch_to_canvas_handling(dispatch: KeyDispatch) -> CanvasKeyDownHandling {
    match dispatch {
        // Printable keys, dead keys, AltGr, and IME text arrive via EntityInputHandler
        // (`WM_CHAR` on Windows / `NSTextInputClient::interpretKeyEvents:` on macOS).
        // Never insert text or prevent_default here so character input is delivered once.
        KeyDispatch::InsertText(_) | KeyDispatch::Ignored => {
            CanvasKeyDownHandling::LetInputHandlerDeliver
        }
        other => CanvasKeyDownHandling::Handle(other),
    }
}

fn classify_canvas_keydown_with_keymap(
    keystroke: &gpui_kit::Keystroke,
    platform: rocx_commands::KeyPlatform,
    ime_active: bool,
    custom: &rocx_commands::CustomKeymap,
) -> CanvasKeyDownHandling {
    dispatch_to_canvas_handling(translate_keystroke_with_keymap(
        keystroke, platform, ime_active, custom,
    ))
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

/// Maps `PageUp` / `PageDown` (with optional `Shift` extension) to a [`PageDirection`].
pub(crate) fn page_navigation_key(
    keystroke: &gpui_kit::Keystroke,
) -> Option<(PageDirection, bool)> {
    let m = &keystroke.modifiers;
    if m.control || m.alt || m.platform || m.function {
        return None;
    }
    let dir = match keystroke.key.as_str() {
        "pageup" | "page_up" => PageDirection::Up,
        "pagedown" | "page_down" => PageDirection::Down,
        _ => return None,
    };
    Some((dir, m.shift))
}

fn compute_drawing_drag_delta(start_page_pt: (f64, f64), page_pt: (f64, f64)) -> (f64, f64) {
    (page_pt.0 - start_page_pt.0, page_pt.1 - start_page_pt.1)
}

fn axis_distance_to_band(coord: f64, band_start: f64, band_span: f64) -> f64 {
    let band_end = band_start + band_span;
    if coord < band_start {
        band_start - coord
    } else if coord > band_end {
        coord - band_end
    } else {
        0.0
    }
}

fn project_drag_target_point(
    geometry: &DocumentViewportGeometry,
    viewport_origin_px: (f64, f64),
    drag: &CanvasPointerDrag,
    window_pt: (f64, f64),
) -> Option<(usize, (f64, f64))> {
    match drag {
        CanvasPointerDrag::TextSelect { .. } | CanvasPointerDrag::TextMove(_) => {
            geometry.window_to_nearest_page_point(viewport_origin_px, (0.0, 0.0), window_pt)
        }
        CanvasPointerDrag::Drawing { page_index, .. }
        | CanvasPointerDrag::TableResize { page_index, .. } => geometry
            .project_window_point_to_page(
                viewport_origin_px,
                (0.0, 0.0),
                *page_index,
                window_pt,
                false,
            )
            .map(|pt| (*page_index, pt)),
    }
}

fn cancel_ime_for_gutter_click(session: &mut rocx_commands::EditorSession) -> bool {
    DocumentImeController::unmark_text(session).unwrap_or(false)
}

impl DocumentCanvasView {
    /// Creates an interactive canvas view bound back to `workspace` for the primary/top pane.
    #[must_use]
    pub fn new(workspace: WeakEntity<AppWorkspaceView>, cx: &mut Context<Self>) -> Self {
        Self::new_for_pane(workspace, SplitPaneFocus::Top, cx)
    }

    /// Creates an interactive canvas view bound back to `workspace` for a specific split pane.
    #[must_use]
    pub fn new_for_pane(
        workspace: WeakEntity<AppWorkspaceView>,
        pane: SplitPaneFocus,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            workspace,
            pane,
            focus_handle: cx.focus_handle(),
            frame: None,
            last_canvas_origin_px: Rc::new(Cell::new((0.0, 0.0))),
            caret_visible: true,
            blink_epoch: 0,
            blink_task: None,
            focus_subs: Vec::new(),
            pointer_drag: None,
            pending_mini_toolbar_on_mouse_up: false,
            hover_cursor: CursorStyle::IBeam,
            hovered_table: None,
            hovered_table_inserter: None,
            hovered_hf_target: None,
            inline_form_picker: None,
            inline_form_picker_input: None,
            context_menu_snapshot: Rc::new(RefCell::new(CanvasContextMenuSnapshot::default())),
            cached_a11y: Rc::new(RefCell::new(None)),
        }
    }

    /// Returns the window-space bounding box of the first visible selection rectangle, if any.
    #[must_use]
    pub(crate) fn selection_window_bounds(&self) -> Option<Bounds<Pixels>> {
        let frame = self.frame.as_ref()?;
        let origin = self.last_canvas_origin_px.get();
        let canvas_bounds = Bounds {
            origin: point(px(origin.0 as f32), px(origin.1 as f32)),
            size: size(
                px(frame.geometry.total_width_px.max(1.0) as f32),
                px(frame.geometry.total_height_px.max(1.0) as f32),
            ),
        };
        for sel in &frame.selection_rects {
            if let Some(page) = frame.geometry.page_screen_rect(sel.page_index)
                && let Some(clipped) = clip_rect_to_visible_band(page, sel.rect)
                && let Some(win_bounds) = page_rect_to_window_bounds(
                    &frame.geometry,
                    canvas_bounds,
                    sel.page_index,
                    clipped,
                )
            {
                return Some(win_bounds);
            }
        }
        None
    }

    /// Updates cached page geometry, tile slices, and overlay primitives from [`AppWorkspaceView`].
    pub fn sync_frame(&mut self, frame: CanvasRenderFrame) {
        if let Some((p_idx, hovered_id)) = self.hovered_table
            && !frame
                .table_handles
                .iter()
                .any(|h| h.page_index == p_idx && h.table_id == hovered_id)
        {
            self.hovered_table = None;
            self.hovered_table_inserter = None;
        }
        self.frame = Some(frame);
    }

    /// Patches one newly rasterized tile image directly into the active frame when `key` matches.
    pub fn update_tile_image(
        &mut self,
        key: crate::tile_cache::TileKey,
        image: Arc<RenderImage>,
    ) -> bool {
        let Some(frame) = self.frame.as_mut() else {
            return false;
        };
        patch_tile_image_in_slices(&mut frame.tiles, key, &image)
    }

    fn activate_split_pane(&self, cx: &mut Context<Self>) {
        let pane = self.pane;
        let _ = self.workspace.update(cx, |ws, _| {
            if ws.state.chrome.active_split_pane != pane {
                ws.state.chrome.active_split_pane = pane;
            }
        });
    }

    fn is_read_only_workspace(&self, cx: &App) -> bool {
        self.workspace
            .upgrade()
            .is_some_and(|ws| is_canvas_read_only(&ws.read(cx).state.session))
    }

    fn ensure_focus_subscriptions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_subs.is_empty() {
            return;
        }
        let on_in = cx.on_focus(&self.focus_handle, window, |view, _window, cx| {
            view.activate_split_pane(cx);
            view.reset_caret_blink(true, cx);
            cx.notify();
        });
        let on_out = cx.on_focus_out(
            &self.focus_handle,
            window,
            |view, _event: FocusOutEvent, window, cx| {
                view.on_canvas_blur(window, cx);
            },
        );
        self.focus_subs.push(on_in);
        self.focus_subs.push(on_out);
    }

    fn on_canvas_blur(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.blink_task = None;
        self.caret_visible = false;
        self.pointer_drag = None;
        self.hovered_table = None;
        self.hovered_table_inserter = None;
        self.hovered_hf_target = None;
        let canceled = self
            .workspace
            .update(cx, |ws, ws_cx| {
                let changed =
                    DocumentImeController::unmark_text(&mut ws.state.session).unwrap_or(false);
                if changed {
                    ws.invalidate_document_caches();
                    ws_cx.notify();
                }
                changed
            })
            .unwrap_or(false);
        if canceled {
            window.notify_text_input_changed(&self.focus_handle);
        }
        cx.notify();
    }

    fn reset_caret_blink(&mut self, focused: bool, cx: &mut Context<Self>) {
        self.caret_visible = focused;
        self.blink_epoch = self.blink_epoch.wrapping_add(1);
        if !focused {
            self.blink_task = None;
            return;
        }
        let epoch = self.blink_epoch;
        let weak = cx.entity().downgrade();
        self.blink_task = Some(cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(530))
                    .await;
                let keep_going = cx.update(|app| {
                    weak.update(app, |view, cx| {
                        if view.blink_epoch != epoch {
                            return false;
                        }
                        view.caret_visible = !view.caret_visible;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false)
                });
                if !keep_going {
                    break;
                }
            }
        }));
    }

    pub(crate) fn notify_ime_and_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_caret_blink(self.focus_handle.is_focused(window), cx);
        window.invalidate_character_coordinates();
        window.notify_text_input_changed(&self.focus_handle);
        window.notify_text_selection_changed(&self.focus_handle);
    }

    pub(crate) fn window_point_to_page(&self, pos: Point<Pixels>) -> Option<(usize, (f64, f64))> {
        let frame = self.frame.as_ref()?;
        let origin = self.last_canvas_origin_px.get();
        let wpt = (f64::from(f32::from(pos.x)), f64::from(f32::from(pos.y)));
        frame.geometry.window_to_page_point(origin, (0.0, 0.0), wpt)
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.activate_split_pane(cx);
        let ime_active = self
            .workspace
            .upgrade()
            .is_some_and(|ws| ws.read(cx).state.session.ime().is_active());
        if !ime_active && self.try_handle_inline_form_key_or_escape(event, window, cx) {
            return;
        }
        if !ime_active && is_escape_key(&event.keystroke.key) {
            if matches!(
                self.pointer_drag,
                Some(CanvasPointerDrag::TableResize { .. } | CanvasPointerDrag::TextMove(_))
            ) {
                self.pointer_drag = None;
                self.hover_cursor = CursorStyle::IBeam;
                cx.stop_propagation();
                window.prevent_default();
                cx.notify();
                return;
            }
            let exited_crop = self
                .workspace
                .update(cx, |ws, ws_cx| {
                    if ws.state.chrome.image_crop_mode {
                        ws.state.chrome.image_crop_mode = false;
                        ws_cx.notify();
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
            if exited_crop {
                self.pointer_drag = None;
                cx.stop_propagation();
                window.prevent_default();
                cx.notify();
                return;
            }
            let dismissed_mini = self
                .workspace
                .update(cx, |ws, ws_cx| {
                    if ws.mini_toolbar.on_escape() {
                        ws_cx.notify();
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
            if dismissed_mini {
                cx.stop_propagation();
                window.prevent_default();
                cx.notify();
                return;
            }
        }
        if !ime_active && let Some((dir, extend)) = page_navigation_key(&event.keystroke) {
            let moved = self
                .workspace
                .update(cx, |ws, ws_cx| {
                    let moved = ws.page_scroll_and_move_caret(dir, extend);
                    if moved {
                        ws_cx.notify();
                    }
                    moved
                })
                .unwrap_or(false);
            if moved {
                self.notify_ime_and_selection(window, cx);
                cx.stop_propagation();
                window.prevent_default();
                cx.notify();
            }
            return;
        }
        let handling = self
            .workspace
            .upgrade()
            .map(|ws| {
                let state = &ws.read(cx).state;
                dispatch_to_canvas_handling(translate_keystroke_with_keymap_and_styles(
                    &event.keystroke,
                    current_key_platform(),
                    ime_active,
                    &state.settings.custom_shortcuts,
                    |chord, plat| state.session.lookup_style_shortcut(chord, plat),
                ))
            })
            .unwrap_or_else(|| {
                classify_canvas_keydown_with_keymap(
                    &event.keystroke,
                    current_key_platform(),
                    ime_active,
                    &rocx_commands::CustomKeymap::default(),
                )
            });
        let CanvasKeyDownHandling::Handle(dispatch) = handling else {
            return;
        };
        if self.is_read_only_workspace(cx) && !is_allowed_read_only_dispatch(&dispatch) {
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        self.dispatch_canvas_key_action(dispatch, window, cx);
    }

    fn dispatch_canvas_key_action(
        &mut self,
        dispatch: KeyDispatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let vis = self
            .workspace
            .upgrade()
            .map(|ent| ent.read(cx).state.chrome.feature_visibility)
            .unwrap_or_default();
        if !is_canvas_dispatch_allowed(&dispatch, &vis) {
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        match dispatch {
            KeyDispatch::CancelIme => self.handle_cancel_ime(window, cx),
            KeyDispatch::Shortcut(req) => match classify_canvas_shortcut_route(&req) {
                CanvasShortcutRoute::NewBlank => {
                    let _ = self.workspace.update(cx, |ws, ws_cx| {
                        ws.trigger_new_blank(window, ws_cx);
                    });
                    cx.stop_propagation();
                    window.prevent_default();
                }
                CanvasShortcutRoute::Save => {
                    let _ = self.workspace.update(cx, |ws, ws_cx| {
                        ws.trigger_save(window, ws_cx);
                    });
                    cx.stop_propagation();
                    window.prevent_default();
                }
                CanvasShortcutRoute::NewCommentComposer => {
                    let _ = self.workspace.update(cx, |ws, ws_cx| {
                        ws.trigger_new_comment_composer(window, ws_cx);
                    });
                    cx.stop_propagation();
                    window.prevent_default();
                }
                CanvasShortcutRoute::ActivateSlot(slot_id) => {
                    let _ = self.workspace.update(cx, |ws, ws_cx| {
                        ws.activate_chrome_slot(slot_id, None, window, ws_cx);
                    });
                    cx.stop_propagation();
                    window.prevent_default();
                }
                CanvasShortcutRoute::RunCommand => self.run_canvas_command(req, window, cx),
            },
            KeyDispatch::HostDialog { dialog, .. } => {
                let _ = self.workspace.update(cx, |ws, ws_cx| {
                    ws.open_dialog_for_kind(dialog, window, ws_cx);
                });
                cx.stop_propagation();
                window.prevent_default();
            }
            KeyDispatch::HostAction { action, .. } => {
                let _ = self.workspace.update(cx, |ws, ws_cx| {
                    ws.trigger_host_action(action, window, ws_cx);
                });
                cx.stop_propagation();
                window.prevent_default();
            }
            KeyDispatch::InsertText(_) | KeyDispatch::Ignored => {}
        }
    }

    fn handle_cancel_ime(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.workspace.update(cx, |ws, ws_cx| {
            if DocumentImeController::unmark_text(&mut ws.state.session).unwrap_or(false) {
                ws.invalidate_document_caches();
            }
            ws_cx.notify();
        });
        self.notify_ime_and_selection(window, cx);
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
    }

    fn run_canvas_command(
        &mut self,
        mut req: CommandRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workspace.update(cx, |ws, ws_cx| {
            let dismiss_mini = !matches!(
                req.command.as_str(),
                "edit.copy" | "edit.selectAll" | "view.zoom_in" | "view.zoom_out" | "view.set_zoom"
            );
            if dismiss_mini {
                ws.mini_toolbar.on_typing();
            }
            resolve_default_paste_shortcut_request(&mut req, ws.state.settings.default_paste_mode);
            let _ = execute_canvas_command_on_workspace(ws, req, ws_cx);
            ws_cx.notify();
        });
        self.notify_ime_and_selection(window, cx);
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
    }

    fn cancel_active_ime_if_needed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let canceled = self
            .workspace
            .update(cx, |ws, ws_cx| {
                let ok = cancel_ime_for_gutter_click(&mut ws.state.session);
                if ok {
                    ws_cx.notify();
                }
                ok
            })
            .unwrap_or(false);
        if canceled {
            self.notify_ime_and_selection(window, cx);
            cx.notify();
        }
    }

    fn try_start_overhang_drawing_handle_drag(
        &mut self,
        pos: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(frame) = self.frame.as_ref() else {
            return false;
        };
        let Some((_, d_page, _, _)) = frame.selected_drawing else {
            return false;
        };
        let origin = self.last_canvas_origin_px.get();
        let wpt = (f64::from(f32::from(pos.x)), f64::from(f32::from(pos.y)));
        let Some(page_pt) =
            frame
                .geometry
                .project_window_point_to_page(origin, (0.0, 0.0), d_page, wpt, false)
        else {
            return false;
        };
        self.try_start_drawing_handle_drag(d_page, page_pt, cx)
    }

    fn on_left_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_split_pane(cx);
        window.focus(&self.focus_handle, cx);
        self.pointer_drag = None;
        self.pending_mini_toolbar_on_mouse_up = false;
        self.inline_form_picker = None;
        let _ = self.workspace.update(cx, |ws, _| {
            ws.state.chrome.ribbon_flyout_tab = None;
            ws.mini_toolbar.dismiss();
            ws.pending_mini_toolbar_show = false;
        });
        if let Some((page_idx, page_pt)) = self.window_point_to_page(event.position) {
            if !self.is_read_only_workspace(cx)
                && self.try_start_drawing_handle_drag(page_idx, page_pt, cx)
            {
                self.cancel_active_ime_if_needed(window, cx);
                return;
            }
            if !self.is_read_only_workspace(cx)
                && self.try_handle_table_mouse_down(page_idx, page_pt, window, cx)
            {
                self.cancel_active_ime_if_needed(window, cx);
                return;
            }
            let primary_mod = if cfg!(target_os = "macos") {
                event.modifiers.platform
            } else {
                event.modifiers.control
            };
            if primary_mod && self.try_follow_hyperlink(page_idx, page_pt, window, cx) {
                return;
            }
            self.apply_text_or_drawing_click(page_idx, page_pt, event, window, cx);
            return;
        }
        self.cancel_active_ime_if_needed(window, cx);
        if !self.is_read_only_workspace(cx)
            && self.try_start_overhang_drawing_handle_drag(event.position, cx)
        {
            return;
        }
        if !self.is_read_only_workspace(cx)
            && self.try_overhang_table_mouse_down(event.position, window, cx)
        {
            return;
        }
        let _ = self.workspace.update(cx, |ws, ws_cx| {
            if ws.state.chrome.image_crop_mode {
                ws.state.chrome.image_crop_mode = false;
                ws_cx.notify();
            }
        });
        self.reset_caret_blink(true, cx);
    }

    fn try_start_drawing_handle_drag(
        &mut self,
        page_idx: usize,
        page_pt: (f64, f64),
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(frame) = self.frame.as_ref() else {
            return false;
        };
        let Some((drawing_id, _, rect, is_floating)) = frame.selected_drawing else {
            return false;
        };
        let Some(handle) = frame.hit_test_selected_drawing_handle(page_idx, page_pt) else {
            return false;
        };
        self.pointer_drag = Some(CanvasPointerDrag::Drawing {
            drawing_id,
            page_index: page_idx,
            handle,
            initial_rect: rect,
            start_page_pt: page_pt,
            current_delta_pt: (0.0, 0.0),
            is_floating,
        });
        self.hover_cursor = handle.cursor_style();
        cx.notify();
        true
    }

    fn try_handle_table_mouse_down(
        &mut self,
        page_idx: usize,
        page_pt: (f64, f64),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(frame) = self.frame.as_ref() else {
            return false;
        };
        let Some(hit) = hit_test_table_handle(
            &frame.table_handles,
            page_idx,
            page_pt,
            frame.geometry.zoom,
            false,
        ) else {
            return false;
        };
        let Some(handles) = frame
            .table_handles
            .iter()
            .find(|h| h.page_index == page_idx && h.table_id == hit.table_id())
            .cloned()
        else {
            return false;
        };
        match hit {
            TableHandleKind::ColumnBorder { .. } | TableHandleKind::RowBorder { .. } => {
                let Some(preview) =
                    preview_table_resize(&handles, hit, page_pt, false, 18.0, false)
                else {
                    return false;
                };
                self.pointer_drag = Some(CanvasPointerDrag::TableResize {
                    table_id: handles.table_id,
                    page_index: page_idx,
                    handle: hit,
                    handles: Box::new(handles),
                    preview: Box::new(preview),
                    start_page_pt: page_pt,
                    current_page_pt: page_pt,
                });
                self.hover_cursor = hit.cursor_style();
                cx.notify();
                true
            }
            TableHandleKind::SelectAll { .. } => {
                self.activate_table_select_all(&handles, window, cx);
                true
            }
            TableHandleKind::InsertRow { .. } | TableHandleKind::InsertColumn { .. } => {
                self.activate_table_insert(&handles, hit, window, cx);
                true
            }
        }
    }

    fn try_overhang_table_mouse_down(
        &mut self,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((page_idx, page_pt)) = self.project_overhang_table_point(pos) else {
            return false;
        };
        self.try_handle_table_mouse_down(page_idx, page_pt, window, cx)
    }

    fn project_overhang_table_point(&self, pos: Point<Pixels>) -> Option<(usize, (f64, f64))> {
        let frame = self.frame.as_ref()?;
        if frame.table_handles.is_empty() {
            return None;
        }
        let origin = self.last_canvas_origin_px.get();
        let wpt = (f64::from(f32::from(pos.x)), f64::from(f32::from(pos.y)));
        let margin_pt = 32.0 / frame.geometry.zoom.max(0.1);
        for &p_idx in &frame.visible_pages {
            let Some(page) = frame.geometry.page_screen_rect(p_idx) else {
                continue;
            };
            let Some(pt) =
                frame
                    .geometry
                    .project_window_point_to_page(origin, (0.0, 0.0), p_idx, wpt, false)
            else {
                continue;
            };
            if pt.0 >= -margin_pt
                && pt.0 <= page.width_pt + margin_pt
                && pt.1 >= page.visible_y_min_pt - margin_pt
                && pt.1 <= page.visible_y_max_pt + margin_pt
                && (hovered_table_and_inserter(
                    &frame.table_handles,
                    p_idx,
                    pt,
                    frame.geometry.zoom,
                )
                .is_some()
                    || hit_test_table_handle(
                        &frame.table_handles,
                        p_idx,
                        pt,
                        frame.geometry.zoom,
                        false,
                    )
                    .is_some())
            {
                return Some((p_idx, pt));
            }
        }
        None
    }

    fn activate_table_select_all(
        &mut self,
        handles: &TableOverlayHandles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_split_pane(cx);
        window.focus(&self.focus_handle, cx);
        let ok = self
            .workspace
            .update(cx, |ws, ws_cx| {
                let changed = !is_canvas_read_only(&ws.state.session)
                    && commit_table_select_all(&mut ws.state.session, handles).unwrap_or(false);
                if changed {
                    ws.state.sync_chrome_from_session();
                    ws_cx.notify();
                }
                changed
            })
            .unwrap_or(false);
        if ok {
            self.notify_ime_and_selection(window, cx);
            cx.notify();
        }
    }

    fn activate_table_insert(
        &mut self,
        handles: &TableOverlayHandles,
        kind: TableHandleKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_split_pane(cx);
        window.focus(&self.focus_handle, cx);
        let ok = self
            .workspace
            .update(cx, |ws, ws_cx| {
                let changed = !is_canvas_read_only(&ws.state.session)
                    && commit_table_insert(&mut ws.state.session, handles, kind).unwrap_or(false);
                if changed {
                    ws.state.sync_chrome_from_session();
                    ws.invalidate_document_caches();
                    ws_cx.notify();
                }
                changed
            })
            .unwrap_or(false);
        if ok {
            self.hovered_table_inserter = None;
            self.notify_ime_and_selection(window, cx);
            cx.notify();
        }
    }

    fn try_follow_hyperlink(
        &mut self,
        page_idx: usize,
        page_pt: (f64, f64),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let link = self
            .workspace
            .update(cx, |ws, ws_cx| {
                let res = click_link_at_page_point(&mut ws.state.session, page_idx, page_pt);
                if matches!(res, Some(SafeClickLink::InternalBookmark(_))) {
                    ws_cx.notify();
                }
                res
            })
            .ok()
            .flatten();
        match link {
            Some(SafeClickLink::ExternalUrl(url)) => {
                cx.open_url(&url);
                true
            }
            Some(SafeClickLink::InternalBookmark(_)) => {
                self.notify_ime_and_selection(window, cx);
                cx.notify();
                true
            }
            None => false,
        }
    }

    fn apply_text_or_drawing_click(
        &mut self,
        page_idx: usize,
        page_pt: (f64, f64),
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.click_count == 1
            && self.try_handle_interactive_form_click(page_idx, page_pt, window, cx)
        {
            self.notify_ime_and_selection(window, cx);
            cx.notify();
            return;
        }
        let drag_started = self
            .workspace
            .update(cx, |ws, ws_cx| {
                if ws.state.session.ime().is_active() {
                    let _ = DocumentImeController::unmark_text(&mut ws.state.session);
                    ws.invalidate_document_caches();
                }
                if let Ok(layout) = ws.state.session.ensure_layout()
                    && let Some(hit) = hit_test_drawing_at_page_point(layout, page_idx, page_pt)
                {
                    if is_canvas_read_only(&ws.state.session) {
                        ws.state.chrome.image_crop_mode = false;
                        return None;
                    }
                    let prev_drawing = ws.state.session.selection().selected_drawing();
                    if prev_drawing != Some(hit.drawing_id) {
                        ws.state.chrome.image_crop_mode = false;
                    }
                    let _ = select_drawing_at_hit(&mut ws.state.session, &hit);
                    ws.open_image_sidebar_for_selection();
                    ws_cx.notify();
                    if hit.is_floating {
                        return Some(CanvasPointerDrag::Drawing {
                            drawing_id: hit.drawing_id,
                            page_index: page_idx,
                            handle: DrawingHandleKind::Anchor,
                            initial_rect: hit.rect,
                            start_page_pt: page_pt,
                            current_delta_pt: (0.0, 0.0),
                            is_floating: hit.is_floating,
                        });
                    }
                    return None;
                }
                if ws.state.chrome.image_crop_mode {
                    ws.state.chrome.image_crop_mode = false;
                    ws_cx.notify();
                }
                if event.click_count == 1 && !event.modifiers.shift {
                    let wpt = (
                        f64::from(f32::from(event.position.x)),
                        f64::from(f32::from(event.position.y)),
                    );
                    if let Some(text_move) = try_arm_text_move_drag(
                        &mut ws.state.session,
                        page_idx,
                        page_pt,
                        wpt,
                        is_drag_copy_modifier(&event.modifiers),
                    ) {
                        return Some(CanvasPointerDrag::TextMove(Box::new(text_move)));
                    }
                }
                if event.click_count == 2
                    && handle_header_footer_double_click(&mut ws.state.session, page_idx, page_pt)
                {
                    ws.state.sync_chrome_from_session();
                    ws.invalidate_document_caches();
                    ws_cx.notify();
                    return None;
                }
                let ok = if event.click_count >= 3 {
                    select_paragraph_at_page_point(&mut ws.state.session, page_idx, page_pt)
                } else if event.click_count == 2 {
                    select_word_at_page_point(&mut ws.state.session, page_idx, page_pt)
                } else {
                    hit_test_and_select_at_page_point(
                        &mut ws.state.session,
                        page_idx,
                        page_pt,
                        event.modifiers.shift,
                    )
                };
                if ok {
                    if let Some(layout) = ws.state.session.cached_layout()
                        && let Some(sdt_ctl) =
                            hit_test_sdt_control_at_page_point(layout, page_idx, page_pt)
                        && should_select_sdt_control_on_canvas_click(&sdt_ctl.control_kind)
                    {
                        let mut next_sel = ws.state.session.selection().clone();
                        next_sel.set_selected_sdt(Some(sdt_ctl.node_id));
                        let _ = ws.state.session.set_selection(next_sel);
                        ws.state.sync_chrome_from_session();
                    }
                    ws_cx.notify();
                    if event.click_count == 1 {
                        return Some(CanvasPointerDrag::TextSelect {
                            anchor: ws.state.session.selection().anchor(),
                        });
                    }
                }
                None
            })
            .ok()
            .flatten();

        if matches!(drag_started, Some(CanvasPointerDrag::TextMove(_))) {
            self.hover_cursor = CursorStyle::Arrow;
        }
        let toggled_hf = self.workspace.upgrade().is_some_and(|ws| {
            let story = ws.read(cx).state.session.selection().story();
            event.click_count == 2
                && matches!(story, StoryScope::HeaderFooter { .. } | StoryScope::Body)
        }) && drag_started.is_none()
            && self
                .frame
                .as_ref()
                .and_then(|f| {
                    f.header_footer_overlays
                        .iter()
                        .find(|o| o.page_index == page_idx)
                })
                .is_some_and(|o| {
                    page_pt.1 < o.content_rect_pt.y0 || page_pt.1 > o.content_rect_pt.y1
                });
        self.pending_mini_toolbar_on_mouse_up = drag_started.is_none()
            && event.click_count >= 2
            && !toggled_hf
            && !self.is_read_only_workspace(cx);
        self.pointer_drag = drag_started;
        self.notify_ime_and_selection(window, cx);
        self.maybe_open_smartart_on_double_click(event, page_idx, page_pt, toggled_hf, window, cx);
        cx.notify();
    }

    fn maybe_open_smartart_on_double_click(
        &mut self,
        event: &MouseDownEvent,
        page_idx: usize,
        page_pt: (f64, f64),
        toggled_hf: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.click_count != 2 || toggled_hf || self.is_read_only_workspace(cx) {
            return;
        }
        let Some(ws) = self.workspace.upgrade() else {
            return;
        };
        let (hit_smartart, hit_barcode, hit_media_ole) = {
            let session = &ws.read(cx).state.session;
            let hit = session.cached_layout().is_some_and(|layout| {
                hit_test_drawing_at_page_point(layout, page_idx, page_pt).is_some()
            });
            (
                hit && rocx_commands::selected_drawing_is_smartart(session),
                hit && rocx_commands::selected_drawing_is_barcode(session),
                hit && rocx_commands::selected_drawing_is_media_or_ole(session),
            )
        };
        if hit_smartart || hit_barcode || hit_media_ole {
            self.pointer_drag = None;
            self.pending_mini_toolbar_on_mouse_up = false;
            let target_dialog = if hit_smartart {
                crate::state::ActiveDialog::SmartArt
            } else if hit_barcode {
                crate::state::ActiveDialog::InsertBarcode
            } else {
                crate::state::ActiveDialog::InsertMediaOle
            };
            ws.update(cx, |ws, ws_cx| {
                ws.open_dialog_for_kind(target_dialog, window, ws_cx);
            });
            cx.stop_propagation();
            return;
        }
        let hit_equation_id = {
            let session = &ws.read(cx).state.session;
            let active_story = session.selection().story().clone();
            session.cached_layout().and_then(|layout| {
                hit_test_equation_at_page_point(layout, page_idx, page_pt).and_then(|hit| {
                    let hit_story = part_id_to_story_scope(session.package(), &hit.part_id)?;
                    (hit_story == active_story).then_some(hit.equation_id.0)
                })
            })
        };
        if let Some(eq_id) = hit_equation_id {
            self.pointer_drag = None;
            self.pending_mini_toolbar_on_mouse_up = false;
            ws.update(cx, |ws, ws_cx| {
                ws.dialog_host.pending_equation_id = Some(eq_id);
                ws.dialog_host.pending_equation_slot = Some("equation.edit");
                ws.open_dialog_for_kind(crate::state::ActiveDialog::Equation, window, ws_cx);
            });
            cx.stop_propagation();
        }
    }

    fn on_right_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_split_pane(cx);
        window.focus(&self.focus_handle, cx);
        let page_hit = self.window_point_to_page(event.position);
        let _ = self.workspace.update(cx, |ws, ws_cx| {
            ws.state.chrome.ribbon_flyout_tab = None;
            ws.mini_toolbar.dismiss();
            ws.pending_mini_toolbar_show = false;
            if ws.state.session.ime().is_active() {
                let _ = DocumentImeController::unmark_text(&mut ws.state.session);
                ws.invalidate_document_caches();
            }
            if let Some((page_idx, page_pt)) = page_hit {
                apply_right_click_hit(&mut ws.state.session, page_idx, page_pt);
            }
            *self.context_menu_snapshot.borrow_mut() =
                build_context_menu_snapshot(&mut ws.state.session);
            ws_cx.notify();
        });
        self.notify_ime_and_selection(window, cx);
        cx.notify();
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.pressed_button == Some(MouseButton::Left)
            && let Some(drag) = self.pointer_drag.clone()
        {
            self.continue_pointer_drag(drag, event.position, &event.modifiers, window, cx);
            return;
        }
        if let Some((page_idx, page_pt)) = self.window_point_to_page(event.position) {
            self.update_table_hover_state(page_idx, page_pt, cx);
            self.update_hf_hover_state(page_idx, page_pt, cx);
            self.update_hover_cursor(page_idx, page_pt, event, cx);
        } else {
            if self.hovered_hf_target.is_some() {
                self.hovered_hf_target = None;
                cx.notify();
            }
            self.update_overhang_hover_cursor(event.position, cx);
        }
    }

    fn on_modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(CanvasPointerDrag::TextMove(drag)) = &mut self.pointer_drag else {
            return;
        };
        let next_copy = is_drag_copy_modifier(&event.modifiers);
        if drag.copy_mode == next_copy {
            return;
        }
        drag.copy_mode = next_copy;
        let drag_snapshot = drag.clone();
        self.hover_cursor = self.text_move_cursor_style(&drag_snapshot, cx);
        cx.notify();
    }

    fn update_table_hover_state(
        &mut self,
        page_idx: usize,
        page_pt: (f64, f64),
        cx: &mut Context<Self>,
    ) {
        let Some(frame) = self.frame.as_ref() else {
            return;
        };
        let next = hovered_table_and_inserter(
            &frame.table_handles,
            page_idx,
            page_pt,
            frame.geometry.zoom,
        );
        let (next_tbl, next_ins) = match next {
            Some((id, ins)) => (Some((page_idx, id)), ins.map(|kind| (page_idx, kind))),
            None => (None, None),
        };
        if next_tbl != self.hovered_table || next_ins != self.hovered_table_inserter {
            self.hovered_table = next_tbl;
            self.hovered_table_inserter = next_ins;
            cx.notify();
        }
    }

    fn update_hf_hover_state(
        &mut self,
        page_idx: usize,
        page_pt: (f64, f64),
        cx: &mut Context<Self>,
    ) {
        let next = self.frame.as_ref().and_then(|frame| {
            if frame.geometry.view_mode != DocumentViewMode::PrintLayout {
                return None;
            }
            let page = frame.geometry.page_screen_rect(page_idx)?;
            let overlay = frame
                .header_footer_overlays
                .iter()
                .find(|o| o.page_index == page_idx)?;
            let pt = kurbo::Point::new(page_pt.0, page_pt.1);
            let in_hdr_pill = overlay.header_pill.as_ref().is_some_and(|p| {
                hf_pill_intersects_visible_band(page, p) && p.pill_rect_pt.contains(pt)
            });
            let in_ftr_pill = overlay.footer_pill.as_ref().is_some_and(|p| {
                hf_pill_intersects_visible_band(page, p) && p.pill_rect_pt.contains(pt)
            });
            if (page_pt.1 < overlay.content_rect_pt.y0 && page_pt.1 >= page.visible_y_min_pt)
                || in_hdr_pill
            {
                Some((page_idx, HeaderFooterKind::Header))
            } else if (page_pt.1 > overlay.content_rect_pt.y1 && page_pt.1 <= page.visible_y_max_pt)
                || in_ftr_pill
            {
                Some((page_idx, HeaderFooterKind::Footer))
            } else {
                None
            }
        });
        if next != self.hovered_hf_target {
            self.hovered_hf_target = next;
            cx.notify();
        }
    }

    fn update_overhang_hover_cursor(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some((page_idx, page_pt)) = self.project_overhang_table_point(pos) {
            self.update_table_hover_state(page_idx, page_pt, cx);
            if let Some(frame) = self.frame.as_ref()
                && let Some(hit) = hit_test_table_handle(
                    &frame.table_handles,
                    page_idx,
                    page_pt,
                    frame.geometry.zoom,
                    false,
                )
            {
                let next = hit.cursor_style();
                if next != self.hover_cursor {
                    self.hover_cursor = next;
                    cx.notify();
                }
                return;
            }
        } else if self.hovered_table.is_some() || self.hovered_table_inserter.is_some() {
            self.hovered_table = None;
            self.hovered_table_inserter = None;
            cx.notify();
        }
        let Some(frame) = self.frame.as_ref() else {
            return;
        };
        let Some((_, d_page, _, _)) = frame.selected_drawing else {
            return;
        };
        let origin = self.last_canvas_origin_px.get();
        let wpt = (f64::from(f32::from(pos.x)), f64::from(f32::from(pos.y)));
        let Some(page_pt) =
            frame
                .geometry
                .project_window_point_to_page(origin, (0.0, 0.0), d_page, wpt, false)
        else {
            return;
        };
        if let Some(handle) = frame.hit_test_selected_drawing_handle(d_page, page_pt) {
            let next = handle.cursor_style();
            if next != self.hover_cursor {
                self.hover_cursor = next;
                cx.notify();
            }
        }
    }

    fn continue_pointer_drag(
        &mut self,
        drag: CanvasPointerDrag,
        pos: Point<Pixels>,
        modifiers: &Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(geometry) = self.frame.as_ref().map(|f| f.geometry.clone()) else {
            return;
        };
        let origin = self.last_canvas_origin_px.get();
        let wpt = (f64::from(f32::from(pos.x)), f64::from(f32::from(pos.y)));
        let alt_bypass = modifiers.alt;
        if let CanvasPointerDrag::TextMove(mut text_drag) = drag {
            let copy_mode = is_drag_copy_modifier(modifiers);
            let _ = self.workspace.update(cx, |ws, _| {
                update_text_move_drag(
                    &mut text_drag,
                    &mut ws.state.session,
                    &geometry,
                    origin,
                    wpt,
                    copy_mode,
                );
            });
            self.hover_cursor = self.text_move_cursor_style(&text_drag, cx);
            self.pointer_drag = Some(CanvasPointerDrag::TextMove(text_drag));
            cx.notify();
            return;
        }
        let Some((page_idx, page_pt)) = project_drag_target_point(&geometry, origin, &drag, wpt)
        else {
            return;
        };
        match drag {
            CanvasPointerDrag::TextSelect { anchor } => {
                let changed = self
                    .workspace
                    .update(cx, |ws, ws_cx| {
                        let ok = extend_selection_during_drag(
                            &mut ws.state.session,
                            &anchor,
                            page_idx,
                            page_pt,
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
            CanvasPointerDrag::TextMove(_) => {}
            CanvasPointerDrag::Drawing {
                drawing_id,
                page_index,
                handle,
                initial_rect,
                start_page_pt,
                is_floating,
                ..
            } => {
                let raw_delta = compute_drawing_drag_delta(start_page_pt, page_pt);
                let (snap_enabled, grid_spacing_pt) = self.snap_settings(cx);
                let origin_pt = self.page_content_origin(page_index, cx);
                let delta = snap_drawing_drag_delta_with_origin(
                    initial_rect,
                    handle,
                    raw_delta,
                    is_floating,
                    DrawingSnapGrid {
                        origin_pt,
                        spacing_pt: grid_spacing_pt,
                        enabled: snap_enabled,
                        alt_bypass,
                    },
                );
                self.pointer_drag = Some(CanvasPointerDrag::Drawing {
                    drawing_id,
                    page_index,
                    handle,
                    initial_rect,
                    start_page_pt,
                    current_delta_pt: delta,
                    is_floating,
                });
                cx.notify();
            }
            CanvasPointerDrag::TableResize {
                table_id,
                page_index,
                handle,
                handles,
                preview: prev_preview,
                start_page_pt,
                ..
            } => {
                let (snap_enabled, grid_spacing_pt) = self.snap_settings(cx);
                let next_preview = preview_table_resize(
                    &handles,
                    handle,
                    page_pt,
                    snap_enabled,
                    grid_spacing_pt,
                    alt_bypass,
                )
                .map(Box::new)
                .unwrap_or(prev_preview);
                self.pointer_drag = Some(CanvasPointerDrag::TableResize {
                    table_id,
                    page_index,
                    handle,
                    handles,
                    preview: next_preview,
                    start_page_pt,
                    current_page_pt: page_pt,
                });
                cx.notify();
            }
        }
    }

    fn page_content_origin(&self, page_index: usize, cx: &App) -> (f64, f64) {
        self.workspace
            .upgrade()
            .and_then(|ws| {
                ws.read(cx)
                    .state
                    .session
                    .cached_layout()
                    .and_then(|layout| layout.pages.get(page_index))
                    .map(|page| (page.content_rect.x0, page.content_rect.y0))
            })
            .unwrap_or((0.0, 0.0))
    }

    fn snap_settings(&self, cx: &App) -> (bool, f64) {
        self.workspace
            .upgrade()
            .map(|ws| {
                let session = &ws.read(cx).state.session;
                (
                    session.snap_to_grid(),
                    f64::from(session.grid_config().sanitized().grid_spacing_pt),
                )
            })
            .unwrap_or((false, 18.0))
    }

    fn update_hover_cursor(
        &mut self,
        page_idx: usize,
        page_pt: (f64, f64),
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        let next = self.compute_hover_cursor(page_idx, page_pt, event, cx);
        if next != self.hover_cursor {
            self.hover_cursor = next;
            cx.notify();
        }
    }

    fn compute_hover_cursor(
        &self,
        page_idx: usize,
        page_pt: (f64, f64),
        event: &MouseMoveEvent,
        cx: &App,
    ) -> CursorStyle {
        if let Some(frame) = self.frame.as_ref()
            && let Some(handle) = frame.hit_test_selected_drawing_handle(page_idx, page_pt)
        {
            return handle.cursor_style();
        }
        if let Some(frame) = self.frame.as_ref()
            && let Some(handle) = hit_test_table_handle(
                &frame.table_handles,
                page_idx,
                page_pt,
                frame.geometry.zoom,
                false,
            )
        {
            return handle.cursor_style();
        }
        if let Some(frame) = self.frame.as_ref()
            && let Some(page) = frame.geometry.page_screen_rect(page_idx)
            && let Some(overlay) = frame
                .header_footer_overlays
                .iter()
                .find(|o| o.page_index == page_idx)
            && let Some(action) = hit_test_header_footer_pill(overlay, page_pt)
            && visible_header_footer_pills_for_page(frame, page, overlay, self.hovered_hf_target)
                .iter()
                .any(|p| {
                    p.primary_action == action
                        || p.secondary_action.as_ref() == Some(&action)
                        || matches!(
                            (&action, p.has_own_part),
                            (HeaderFooterPillAction::Remove { .. }, true)
                        )
                })
        {
            return CursorStyle::PointingHand;
        }
        let primary_mod = if cfg!(target_os = "macos") {
            event.modifiers.platform
        } else {
            event.modifiers.control
        };
        if let Some(ws_ent) = self.workspace.upgrade() {
            let session = &ws_ent.read(cx).state.session;
            if let Some(layout) = session.cached_layout() {
                if primary_mod && hyperlink_at_page_point(layout, page_idx, page_pt).is_some() {
                    return CursorStyle::PointingHand;
                }
                if hit_test_sdt_control_at_page_point(layout, page_idx, page_pt)
                    .is_some_and(|c| is_interactive_form_control_kind(&c.control_kind))
                {
                    return CursorStyle::PointingHand;
                }
                if hit_test_drawing_at_page_point(layout, page_idx, page_pt).is_some() {
                    return CursorStyle::PointingHand;
                }
            }
            if is_page_point_inside_cached_selection(session, page_idx, page_pt) {
                return CursorStyle::Arrow;
            }
        }
        CursorStyle::IBeam
    }

    fn text_move_cursor_style(&self, drag: &TextMoveDragState, cx: &App) -> CursorStyle {
        if !drag.activated {
            return CursorStyle::Arrow;
        }
        if drag.copy_mode {
            return CursorStyle::DragCopy;
        }
        let is_self_drop = self.workspace.upgrade().is_some_and(|ws_ent| {
            let session = &ws_ent.read(cx).state.session;
            drag.target_caret.as_ref().is_some_and(|(target_pos, _)| {
                is_text_move_self_drop(
                    session,
                    &drag.source_story,
                    &drag.source_selection,
                    target_pos,
                    false,
                )
            })
        });
        if is_self_drop {
            CursorStyle::OperationNotAllowed
        } else {
            CursorStyle::Arrow
        }
    }

    fn finish_text_move_on_workspace(
        &mut self,
        drag: TextMoveDragState,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(geometry) = self.frame.as_ref().map(|f| f.geometry.clone()) else {
            return;
        };
        let origin = self.last_canvas_origin_px.get();
        let wpt = (
            f64::from(f32::from(event.position.x)),
            f64::from(f32::from(event.position.y)),
        );
        let copy_mode = is_drag_copy_modifier(&event.modifiers);
        let mut changed_or_collapsed = false;
        let _ = self.workspace.update(cx, |ws, ws_cx| {
            match finish_text_move_drag(
                drag,
                &mut ws.state.session,
                &geometry,
                origin,
                Some(wpt),
                copy_mode,
            ) {
                Ok(TextMoveOutcome::Moved | TextMoveOutcome::Copied) => {
                    ws.state.sync_chrome_from_session();
                    ws.invalidate_document_caches();
                    ws.ensure_caret_visible();
                    ws_cx.notify();
                    changed_or_collapsed = true;
                }
                Ok(TextMoveOutcome::CollapsedClick) => {
                    ws_cx.notify();
                    changed_or_collapsed = true;
                }
                Ok(TextMoveOutcome::NoOp) => {}
                Err(err) => {
                    ws.state.chrome.last_status_banner = Some(err.to_string());
                    ws_cx.notify();
                }
            }
        });
        self.hover_cursor = CursorStyle::IBeam;
        if changed_or_collapsed {
            self.notify_ime_and_selection(window, cx);
        }
    }

    fn maybe_apply_format_painter_on_workspace(&mut self, cx: &mut Context<Self>) {
        let _ = self.workspace.update(cx, |ws, ws_cx| {
            if ws.state.session.format_painter().active
                && !is_canvas_read_only(&ws.state.session)
                && let Ok(cmd_id) = CommandId::new("edit.formatPainterApply")
                && let Ok(outcome) = ws
                    .state
                    .session
                    .execute_command(CommandRequest::new(cmd_id, serde_json::json!({})))
            {
                if outcome.changed {
                    ws.invalidate_document_caches();
                }
                ws.state.sync_chrome_from_session();
                ws_cx.notify();
            }
        });
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let show_on_click = self.pending_mini_toolbar_on_mouse_up;
        self.pending_mini_toolbar_on_mouse_up = false;
        let Some(drag) = self.pointer_drag.take() else {
            if show_on_click {
                self.maybe_apply_format_painter_on_workspace(cx);
                let _ = self.workspace.update(cx, |ws, ws_cx| {
                    ws.pending_mini_toolbar_show = true;
                    ws_cx.notify();
                });
            }
            return;
        };
        match drag {
            CanvasPointerDrag::TextSelect { .. } => {
                self.maybe_apply_format_painter_on_workspace(cx);
                let _ = self.workspace.update(cx, |ws, ws_cx| {
                    ws.pending_mini_toolbar_show = true;
                    ws_cx.notify();
                });
            }
            CanvasPointerDrag::TextMove(text_drag) => {
                self.finish_text_move_on_workspace(*text_drag, event, window, cx);
            }
            CanvasPointerDrag::Drawing {
                drawing_id,
                handle,
                initial_rect,
                current_delta_pt,
                ..
            } if current_delta_pt.0.hypot(current_delta_pt.1) > 1.5 => {
                let _ = self.workspace.update(cx, |ws, ws_cx| {
                    if !is_canvas_read_only(&ws.state.session)
                        && commit_drawing_drag(
                            &mut ws.state.session,
                            drawing_id,
                            handle,
                            initial_rect,
                            current_delta_pt,
                        )
                        .unwrap_or(false)
                    {
                        ws.invalidate_document_caches();
                    }
                    ws_cx.notify();
                });
                self.notify_ime_and_selection(window, cx);
            }
            CanvasPointerDrag::TableResize {
                handle,
                handles,
                preview,
                start_page_pt,
                current_page_pt,
                ..
            } => {
                let moved = match handle {
                    TableHandleKind::ColumnBorder { .. } => {
                        (current_page_pt.0 - start_page_pt.0).abs() > 0.5
                    }
                    TableHandleKind::RowBorder { .. } => {
                        (current_page_pt.1 - start_page_pt.1).abs() > 0.5
                    }
                    _ => false,
                };
                if moved {
                    let _ = self.workspace.update(cx, |ws, ws_cx| {
                        if !is_canvas_read_only(&ws.state.session)
                            && commit_table_resize(&mut ws.state.session, &handles, &preview)
                                .unwrap_or(false)
                        {
                            ws.state.sync_chrome_from_session();
                            ws.invalidate_document_caches();
                        }
                        ws_cx.notify();
                    });
                    self.notify_ime_and_selection(window, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn on_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !(event.modifiers.control || event.modifiers.platform) {
            return;
        }
        cx.stop_propagation();
        window.prevent_default();
        let delta_y = scroll_delta_y(event.delta);
        if !delta_y.is_finite() || delta_y == 0.0 {
            return;
        }
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |ws, ws_cx| {
                let next_zoom = compute_wheel_zoom(ws.state.session.zoom(), delta_y);
                ws.activate_chrome_slot("view.zoom", Some(json!(next_zoom)), window, ws_cx);
            });
        }
    }
}

fn scroll_delta_y(delta: ScrollDelta) -> f32 {
    match delta {
        ScrollDelta::Lines(pt) => pt.y,
        ScrollDelta::Pixels(pt) => f32::from(pt.y),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PastePrepareResult {
    Ready,
    FallbackHost,
    Abort,
}

fn resolve_default_paste_shortcut_request(
    req: &mut CommandRequest,
    default_mode: crate::profile::DefaultPasteMode,
) {
    if req.command.as_str() == "edit.paste"
        && matches!(
            req.params["mode"].as_str(),
            None | Some("keepSourceFormatting")
        )
    {
        if !req.params.is_object() {
            req.params = json!({});
        }
        if let Some(obj) = req.params.as_object_mut() {
            obj.insert(
                "mode".to_owned(),
                serde_json::Value::String(default_mode.as_command_mode().to_owned()),
            );
        }
    }
}

fn prepare_paste_with_backend(
    session: &rocx_commands::EditorSession,
    req: &mut CommandRequest,
    backend: &mut dyn OsClipboardBackend,
    last_status_banner: &mut Option<String>,
) -> PastePrepareResult {
    let mode = match req.params["mode"].as_str() {
        Some("keepTextOnly" | "plainText") => PasteMode::KeepTextOnly,
        Some("mergeFormatting") => PasteMode::MergeFormatting,
        _ => PasteMode::KeepSourceFormatting,
    };
    match prepare_paste_command(session, mode, req.clone(), backend) {
        Ok(prepared) => {
            *req = prepared;
            PastePrepareResult::Ready
        }
        Err(NativeIoError::ClipboardUnavailable(_)) => PastePrepareResult::FallbackHost,
        Err(err) => {
            *last_status_banner = Some(err.to_string());
            PastePrepareResult::Abort
        }
    }
}

fn execute_canvas_command_on_workspace(
    ws: &mut AppWorkspaceView,
    mut req: CommandRequest,
    cx: &App,
) -> bool {
    if req.command.as_str() == "edit.paste" && !inject_os_clipboard_if_needed(ws, &mut req, cx) {
        return false;
    }
    let outcome = match ws.state.session.execute_command(req.clone()) {
        Ok(outcome) => outcome,
        Err(err) => {
            let msg = localized_command_error(ws.state.session.locale(), &err);
            ws.announce_command_error(msg);
            return false;
        }
    };
    ws.announce_toggle_slot_state(req.command.as_str());
    if matches!(req.command.as_str(), "edit.copy" | "edit.cut") {
        sync_os_clipboard_after_copy(ws, cx);
    }
    if req.command.as_str() == "proof.addCustomWord"
        && let Some(word) = outcome.data["word"].as_str()
    {
        let dict_path = ws.state.profile.custom_dictionary_path();
        if !ws.state.session.sandbox().is_confined()
            || ws
                .state
                .session
                .sandbox()
                .resolve_write_path(&dict_path)
                .is_ok()
        {
            let _ = crate::profile::append_custom_word(&dict_path, word);
        }
    }
    if outcome.changed || matches!(req.command.as_str(), "form.nextField" | "form.prevField") {
        ws.state.sync_chrome_from_session();
        ws.invalidate_document_caches();
    }
    if outcome.changed
        || matches!(
            req.command.as_str(),
            "edit.moveCaret" | "form.nextField" | "form.prevField"
        )
    {
        ws.ensure_caret_visible();
    }
    true
}

pub(crate) fn sync_os_clipboard_after_copy(ws: &mut AppWorkspaceView, cx: &App) {
    let mut backend = ArboardClipboard;
    match push_session_clipboard_to_backend(&ws.state.session, &mut backend) {
        Ok(()) => {}
        Err(NativeIoError::ClipboardUnavailable(_)) => {
            if let Some(text) = ws
                .state
                .session
                .last_clipboard()
                .and_then(|c| c.plain_text.as_deref())
            {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
            }
        }
        Err(err) => {
            ws.state.chrome.last_status_banner = Some(err.to_string());
        }
    }
}

pub(crate) fn inject_os_clipboard_if_needed(
    ws: &mut AppWorkspaceView,
    req: &mut CommandRequest,
    cx: &App,
) -> bool {
    let mut backend = ArboardClipboard;
    match prepare_paste_with_backend(
        &ws.state.session,
        req,
        &mut backend,
        &mut ws.state.chrome.last_status_banner,
    ) {
        PastePrepareResult::Ready => true,
        PastePrepareResult::FallbackHost => {
            inject_gpui_text_fallback(&ws.state, req, cx);
            true
        }
        PastePrepareResult::Abort => false,
    }
}

fn inject_gpui_text_fallback(state: &DocumentWindowState, req: &mut CommandRequest, cx: &App) {
    let os_text = cx.read_from_clipboard().and_then(|item| item.text());
    apply_gpui_text_fallback(state, req, os_text);
}

fn apply_gpui_text_fallback(
    state: &DocumentWindowState,
    req: &mut CommandRequest,
    os_text: Option<String>,
) {
    let Some(text) = os_text.filter(|t| !t.is_empty()) else {
        // Explicit empty payload prevents `edit.paste` / `edit.pastePlain` from using stale internal clipboard.
        if let Some(obj) = req.params.as_object_mut() {
            obj.insert(
                "plainText".to_owned(),
                serde_json::Value::String(String::new()),
            );
        }
        return;
    };
    let session_text = state
        .session
        .last_clipboard()
        .and_then(|c| c.plain_text.as_deref());
    if session_text == Some(text.as_str()) {
        return;
    }
    if let Some(obj) = req.params.as_object_mut() {
        obj.insert("plainText".to_owned(), serde_json::Value::String(text));
    }
}

impl Focusable for DocumentCanvasView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// Returns `true` when `session` currently accepts text input via OS character / IME events.
#[must_use]
pub fn canvas_accepts_text_input(session: &rocx_commands::EditorSession) -> bool {
    if is_canvas_read_only(session) {
        return false;
    }
    let edit_ok = CommandId::new("edit.insertText")
        .ok()
        .is_some_and(|cmd| session.can_execute(&cmd).enabled);
    let ime_ok = CommandId::new("ime.start")
        .ok()
        .is_some_and(|cmd| session.can_execute(&cmd).enabled);
    edit_ok && ime_ok
}

impl DocumentCanvasView {
    fn render_table_handle_overlays(
        &self,
        frame: &CanvasRenderFrame,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if frame.table_handles.is_empty() {
            return Vec::new();
        }
        let locale = self
            .workspace
            .upgrade()
            .map_or(Locale::En, |ws| ws.read(cx).state.session.locale());
        let cat = catalog(locale);
        let z = frame.geometry.zoom.max(0.1);
        let is_dragging_table = matches!(
            self.pointer_drag,
            Some(CanvasPointerDrag::TableResize { .. })
        );
        let mut out = Vec::new();
        for handles in &frame.table_handles {
            if !frame.visible_pages.contains(&handles.page_index) {
                continue;
            }
            let Some(page) = frame.geometry.page_screen_rect(handles.page_index) else {
                continue;
            };
            if (page.visible_y_max_pt - page.visible_y_min_pt) * z < TABLE_GRIP_SIZE_PX {
                continue;
            }
            let show_grip = Some((handles.page_index, handles.table_id)) == self.hovered_table
                || Some(handles.table_id) == frame.active_table_id;
            if show_grip {
                out.push(self.render_table_select_all_grip(frame, handles, page, cat, cx));
            }
        }
        if !is_dragging_table
            && let Some((page_idx, inserter_kind)) = self.hovered_table_inserter
            && let Some(pill) =
                hovered_pill_for_table_handle(&frame.table_handles, page_idx, inserter_kind)
            && frame.visible_pages.contains(&page_idx)
            && let Some(handles) = frame
                .table_handles
                .iter()
                .find(|h| h.page_index == page_idx && h.table_id == inserter_kind.table_id())
        {
            out.push(self.render_table_inserter_pill(frame, handles, inserter_kind, pill, cat, cx));
        }
        out
    }

    fn render_table_select_all_grip(
        &self,
        frame: &CanvasRenderFrame,
        handles: &TableOverlayHandles,
        page: &PageViewportRect,
        cat: &Catalog,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let z = frame.geometry.zoom.max(0.1);
        let left_px = (page.screen_x_px + handles.select_all_rect_pt.x0 * z) as f32;
        let top_px =
            (page.screen_y_px + (handles.select_all_rect_pt.y0 - page.visible_y_min_pt) * z) as f32;
        let id_str = if self.pane == SplitPaneFocus::Bottom {
            format!(
                "table-grip-{}-p{}-bottom",
                handles.table_id.0, handles.page_index
            )
        } else {
            format!("table-grip-{}-p{}", handles.table_id.0, handles.page_index)
        };
        let handles_click = handles.clone();
        let help_reg = self
            .workspace
            .upgrade()
            .and_then(|ws| ws.read(cx).help_registry_if_active());
        let grip_tip: SharedString = cat.translate("desktop.selectAll").into();
        h_flex()
            .id(SharedString::from(id_str))
            .absolute()
            .left(px(left_px))
            .top(px(top_px))
            .w(px(TABLE_GRIP_SIZE_PX as f32))
            .h(px(TABLE_GRIP_SIZE_PX as f32))
            .items_center()
            .justify_center()
            .rounded(px(3.0))
            .border_1()
            .border_color(frame.tokens.drawing_outline)
            .bg(frame.tokens.ruler_bg)
            .cursor(CursorStyle::PointingHand)
            .tooltip({
                let tip = grip_tip.clone();
                move |window, cx| Tooltip::new(tip.clone()).build(window, cx)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    view.activate_table_select_all(&handles_click, window, cx);
                }),
            )
            .child(
                lucide_15_icon(IconName::Grip)
                    .size(px(11.0))
                    .text_color(frame.tokens.drawing_outline),
            )
            .when_some(help_reg, |el, reg| {
                el.child(
                    canvas(
                        move |bounds, _, _| {
                            reg.record(
                                bounds,
                                HelpTarget::Workspace(WorkspaceHelpRegion::TableHandles),
                                HELP_PRIORITY_OVERLAY,
                                grip_tip.clone(),
                            );
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                )
            })
            .into_any_element()
    }

    fn render_table_inserter_pill(
        &self,
        frame: &CanvasRenderFrame,
        handles: &TableOverlayHandles,
        kind: TableHandleKind,
        pill: crate::ui::table_handles::TableInserterPill,
        cat: &Catalog,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(page) = frame.geometry.page_screen_rect(handles.page_index) else {
            return div().into_any_element();
        };
        let z = frame.geometry.zoom.max(0.1);
        let left_px = (page.screen_x_px + pill.rect_pt.x0 * z) as f32;
        let top_px = (page.screen_y_px + (pill.rect_pt.y0 - page.visible_y_min_pt) * z) as f32;
        let (tip_key, suffix) = match kind {
            TableHandleKind::InsertRow { row_index, .. } => {
                ("table.addRowHandle", format!("r{row_index}"))
            }
            TableHandleKind::InsertColumn { col_index, .. } => {
                ("table.addColumnHandle", format!("c{col_index}"))
            }
            _ => ("table.addRowHandle", "other".to_owned()),
        };
        let id_str = if self.pane == SplitPaneFocus::Bottom {
            format!(
                "table-add-{}-{}-p{}-bottom",
                handles.table_id.0, suffix, handles.page_index
            )
        } else {
            format!(
                "table-add-{}-{}-p{}",
                handles.table_id.0, suffix, handles.page_index
            )
        };
        let handles_click = handles.clone();
        let help_reg = self
            .workspace
            .upgrade()
            .and_then(|ws| ws.read(cx).help_registry_if_active());
        let pill_tip: SharedString = cat.translate(tip_key).into();
        h_flex()
            .id(SharedString::from(id_str))
            .absolute()
            .left(px(left_px))
            .top(px(top_px))
            .w(px(TABLE_INSERTER_SIZE_PX as f32))
            .h(px(TABLE_INSERTER_SIZE_PX as f32))
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(frame.tokens.drawing_outline)
            .bg(frame.tokens.ruler_bg)
            .cursor(CursorStyle::PointingHand)
            .tooltip({
                let tip = pill_tip.clone();
                move |window, cx| Tooltip::new(tip.clone()).build(window, cx)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    view.activate_table_insert(&handles_click, kind, window, cx);
                }),
            )
            .child(
                lucide_15_icon(IconName::Plus)
                    .size(px(10.0))
                    .text_color(frame.tokens.drawing_outline),
            )
            .when_some(help_reg, |el, reg| {
                el.child(
                    canvas(
                        move |bounds, _, _| {
                            reg.record(
                                bounds,
                                HelpTarget::Workspace(WorkspaceHelpRegion::TableHandles),
                                HELP_PRIORITY_OVERLAY,
                                pill_tip.clone(),
                            );
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                )
            })
            .into_any_element()
    }

    fn dispatch_hf_pill_action(
        &mut self,
        action: HeaderFooterPillAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_split_pane(cx);
        window.focus(&self.focus_handle, cx);
        let ok = self
            .workspace
            .update(cx, |ws, ws_cx| {
                if is_canvas_read_only(&ws.state.session) {
                    return false;
                }
                let changed = execute_header_footer_pill_action(&mut ws.state.session, action);
                if changed {
                    ws.state.sync_chrome_from_session();
                    ws.invalidate_document_caches();
                    ws_cx.notify();
                }
                changed
            })
            .unwrap_or(false);
        if ok {
            self.hovered_hf_target = None;
            self.notify_ime_and_selection(window, cx);
            cx.notify();
        }
    }

    fn render_header_footer_pill_overlays(
        &self,
        frame: &CanvasRenderFrame,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if frame.geometry.view_mode != DocumentViewMode::PrintLayout {
            return Vec::new();
        }
        let mut out = Vec::new();
        for overlay in &frame.header_footer_overlays {
            if !frame.visible_pages.contains(&overlay.page_index) {
                continue;
            }
            let Some(page) = frame.geometry.page_screen_rect(overlay.page_index) else {
                continue;
            };
            for pill in
                visible_header_footer_pills_for_page(frame, page, overlay, self.hovered_hf_target)
            {
                out.push(self.render_single_hf_pill(frame, page, pill, cx));
            }
        }
        out
    }

    fn render_single_hf_pill(
        &self,
        frame: &CanvasRenderFrame,
        page: &PageViewportRect,
        pill: &HeaderFooterPill,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let z = frame.geometry.zoom.max(0.1);
        let left_px = (page.screen_x_px + pill.pill_rect_pt.x0 * z) as f32;
        let top_px = (page.screen_y_px + (pill.pill_rect_pt.y0 - page.visible_y_min_pt) * z) as f32;
        let kind_tag = match pill.kind {
            HeaderFooterKind::Header => "hdr",
            HeaderFooterKind::Footer => "ftr",
        };
        let pane_tag = if self.pane == SplitPaneFocus::Bottom {
            "-bottom"
        } else {
            ""
        };
        let pill_id = format!("hf-pill-{kind_tag}-p{}{pane_tag}", page.page_index);
        let pill_bg = rgb(0x0025_63EB);
        let pill_fg = rgb(0x00FF_FFFF);
        let primary_action = pill.primary_action.clone();
        let mut row = h_flex()
            .id(SharedString::from(pill_id))
            .absolute()
            .left(px(left_px))
            .top(px(top_px))
            .h(px(20.0))
            .px_2()
            .gap_1p5()
            .items_center()
            .rounded_full()
            .bg(pill_bg)
            .text_color(pill_fg)
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .shadow_sm()
            .cursor(CursorStyle::PointingHand)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    view.dispatch_hf_pill_action(primary_action.clone(), window, cx);
                }),
            )
            .child(pill.label.clone());

        if pill.has_own_part {
            let rem_action = HeaderFooterPillAction::Remove {
                kind: pill.kind,
                hf_type: pill.hf_type,
                section_index: pill.section_index,
            };
            let rem_id = format!("hf-pill-rem-{kind_tag}-p{}{pane_tag}", page.page_index);
            row = row.child(
                div()
                    .id(SharedString::from(rem_id))
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |view, _, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                            view.dispatch_hf_pill_action(rem_action.clone(), window, cx);
                        }),
                    )
                    .child(
                        lucide_15_icon(IconName::Trash)
                            .size(px(11.0))
                            .text_color(pill_fg),
                    ),
            );
        }
        if pill.is_active {
            let close_id = format!("hf-pill-close-{kind_tag}-p{}{pane_tag}", page.page_index);
            row = row.child(
                div()
                    .id(SharedString::from(close_id))
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |view, _, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                            view.dispatch_hf_pill_action(HeaderFooterPillAction::Close, window, cx);
                        }),
                    )
                    .child(
                        lucide_15_icon(IconName::X)
                            .size(px(11.0))
                            .text_color(pill_fg),
                    ),
            );
        }
        row.into_any_element()
    }
}

fn badge_rect_within_visible_band(page: &PageViewportRect, rect_pt: kurbo::Rect) -> bool {
    rect_pt.y0.is_finite()
        && rect_pt.y1.is_finite()
        && page.visible_y_min_pt.is_finite()
        && page.visible_y_max_pt.is_finite()
        && page.visible_y_max_pt > page.visible_y_min_pt
        && rect_pt.y0 >= page.visible_y_min_pt
        && rect_pt.y1 <= page.visible_y_max_pt
}

pub(crate) fn visible_textbox_badges_for_page(
    frame: &CanvasRenderFrame,
    page: &PageViewportRect,
) -> Vec<crate::ui::canvas_interaction::TextBoxCanvasBadge> {
    if matches!(
        frame.geometry.view_mode,
        DocumentViewMode::PrintPreview | DocumentViewMode::ReadMode
    ) || !page.visible_y_min_pt.is_finite()
        || !page.visible_y_max_pt.is_finite()
        || page.visible_y_max_pt <= page.visible_y_min_pt
    {
        return Vec::new();
    }
    let mut out = Vec::new();
    for badge in &frame.textbox_badges {
        if badge.page_index != page.page_index {
            continue;
        }
        let chain_badge_rect_pt = badge
            .chain_badge_rect_pt
            .filter(|&r| badge_rect_within_visible_band(page, r));
        let overflow_badge_rect_pt = badge
            .overflow_badge_rect_pt
            .filter(|&r| badge.has_overflow && badge_rect_within_visible_band(page, r));
        if chain_badge_rect_pt.is_none() && overflow_badge_rect_pt.is_none() {
            continue;
        }
        let mut filtered = badge.clone();
        filtered.chain_badge_rect_pt = chain_badge_rect_pt;
        filtered.overflow_badge_rect_pt = overflow_badge_rect_pt;
        out.push(filtered);
    }
    out
}

fn push_textbox_badge_elements(
    frame: &CanvasRenderFrame,
    page: &PageViewportRect,
    badge: &crate::ui::canvas_interaction::TextBoxCanvasBadge,
    pane_tag: &str,
    z: f64,
    out: &mut Vec<AnyElement>,
) {
    if let (Some(chain_id), Some(chain_rect)) = (badge.linked_txbx_id, badge.chain_badge_rect_pt) {
        let seq = badge.linked_txbx_seq.unwrap_or(0);
        let left_px = (page.screen_x_px + chain_rect.x0 * z) as f32;
        let top_px = (page.screen_y_px + (chain_rect.y0 - page.visible_y_min_pt) * z) as f32;
        let id = format!(
            "tbx-chain-{}-p{}{pane_tag}",
            badge.drawing_id.0, badge.page_index
        );
        out.push(
            h_flex()
                .id(SharedString::from(id))
                .absolute()
                .left(px(left_px))
                .top(px(top_px))
                .h(px(15.0))
                .px_1p5()
                .gap_1()
                .items_center()
                .rounded_sm()
                .bg(rgb(0x00EC_F3FF))
                .border_1()
                .border_color(frame.tokens.drawing_outline)
                .text_color(frame.tokens.drawing_outline)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .child(
                    lucide_15_icon(IconName::Link)
                        .size(px(10.0))
                        .text_color(frame.tokens.drawing_outline),
                )
                .child(format!("#{chain_id} · {seq}"))
                .into_any_element(),
        );
    }
    if let Some(ov_rect) = badge.overflow_badge_rect_pt {
        let left_px = (page.screen_x_px + ov_rect.x0 * z) as f32;
        let top_px = (page.screen_y_px + (ov_rect.y0 - page.visible_y_min_pt) * z) as f32;
        let id = format!(
            "tbx-ov-{}-p{}{pane_tag}",
            badge.drawing_id.0, badge.page_index
        );
        out.push(
            div()
                .id(SharedString::from(id))
                .absolute()
                .left(px(left_px))
                .top(px(top_px))
                .w(px(14.0))
                .h(px(14.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_xs()
                .bg(rgb(0x00DC_2626))
                .text_color(rgb(0x00FF_FFFF))
                .child(
                    lucide_15_icon(IconName::Plus)
                        .size(px(10.0))
                        .text_color(rgb(0x00FF_FFFF)),
                )
                .into_any_element(),
        );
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

impl DocumentCanvasView {
    fn try_handle_inline_form_key_or_escape(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if is_escape_key(&event.keystroke.key) && self.inline_form_picker.is_some() {
            self.inline_form_picker = None;
            cx.stop_propagation();
            window.prevent_default();
            cx.notify();
            return true;
        }
        let Some(forward) = form_tab_key_direction(&event.keystroke) else {
            return false;
        };
        let handled = self
            .workspace
            .update(cx, |ws, ws_cx| {
                match try_handle_form_tab_key(&mut ws.state.session, forward) {
                    Ok(true) => {
                        ws.state.sync_chrome_from_session();
                        ws.invalidate_document_caches();
                        ws.ensure_caret_visible();
                        ws_cx.notify();
                        true
                    }
                    Ok(false) => false,
                    Err(err) => {
                        let msg = localized_command_error(ws.state.session.locale(), &err);
                        ws.announce_command_error(msg);
                        true
                    }
                }
            })
            .unwrap_or(false);
        if handled {
            self.inline_form_picker = None;
            self.notify_ime_and_selection(window, cx);
            cx.stop_propagation();
            window.prevent_default();
            cx.notify();
        }
        handled
    }

    fn try_handle_interactive_form_click(
        &mut self,
        page_idx: usize,
        page_pt: (f64, f64),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let outcome = self
            .workspace
            .update(cx, |ws, ws_cx| {
                let layout = ws.state.session.ensure_layout().ok()?;
                let ctl = hit_test_sdt_control_at_page_point(layout, page_idx, page_pt)?;
                if !is_interactive_form_control_kind(&ctl.control_kind) {
                    return None;
                }
                let out = apply_canvas_form_click(&mut ws.state.session, page_idx, page_pt)?;
                match &out {
                    CanvasFormClickOutcome::CheckboxToggled { .. } => {
                        ws.state.sync_chrome_from_session();
                        ws.invalidate_document_caches();
                        ws_cx.notify();
                    }
                    CanvasFormClickOutcome::Blocked { reason_key, .. } => {
                        ws.state.chrome.last_status_banner =
                            Some(catalog(ws.state.session.locale()).translate(reason_key));
                        ws_cx.notify();
                    }
                    CanvasFormClickOutcome::OpenPicker(_)
                    | CanvasFormClickOutcome::Focused { .. } => {
                        ws.state.sync_chrome_from_session();
                        ws_cx.notify();
                    }
                }
                Some(out)
            })
            .ok()
            .flatten();
        match outcome {
            Some(CanvasFormClickOutcome::OpenPicker(picker)) => {
                self.sync_inline_form_picker_input(&picker, window, cx);
                self.inline_form_picker = Some(picker);
                true
            }
            Some(
                CanvasFormClickOutcome::CheckboxToggled { .. }
                | CanvasFormClickOutcome::Blocked { .. },
            ) => {
                self.inline_form_picker = None;
                true
            }
            Some(CanvasFormClickOutcome::Focused { .. }) | None => {
                self.inline_form_picker = None;
                false
            }
        }
    }

    fn sync_inline_form_picker_input(
        &mut self,
        picker: &InlineFormPickerState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if picker.kind == InlineFormPickerKind::DropDownList {
            return;
        }
        let ph_key = if picker.kind == InlineFormPickerKind::Date {
            "formPicker.dateInput"
        } else {
            "formPicker.customValue"
        };
        let ph = self
            .workspace
            .upgrade()
            .map(|ws| catalog(ws.read(cx).state.session.locale()).translate(ph_key))
            .unwrap_or_else(|| "Enter value…".to_owned());
        let entity = match &self.inline_form_picker_input {
            Some(existing) => existing.clone(),
            None => {
                let ent = cx.new(|cx| InputState::new(window, cx));
                self.inline_form_picker_input = Some(ent.clone());
                ent
            }
        };
        let text = picker.input_text.clone();
        entity.update(cx, |input, cx| {
            input.set_placeholder(ph, window, cx);
            input.set_value(text, window, cx);
        });
    }

    fn commit_inline_form_picker_choice(
        &mut self,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = self.inline_form_picker.clone() else {
            return;
        };
        let res = self.workspace.update(cx, |ws, ws_cx| {
            let out = apply_inline_form_picker_choice(&mut ws.state.session, &picker, &value);
            match out {
                Ok(()) => {
                    ws.state.sync_chrome_from_session();
                    ws.invalidate_document_caches();
                    ws_cx.notify();
                    Ok(())
                }
                Err(err) => {
                    let msg = localized_command_error(ws.state.session.locale(), &err);
                    ws.announce_command_error(msg.clone());
                    Err(msg)
                }
            }
        });
        match res {
            Ok(Ok(())) => {
                self.inline_form_picker = None;
                self.notify_ime_and_selection(window, cx);
                cx.notify();
            }
            Ok(Err(msg)) => {
                if let Some(p) = &mut self.inline_form_picker {
                    p.validation_error = Some(msg);
                }
                cx.notify();
            }
            Err(_) => {}
        }
    }

    fn commit_inline_form_picker_date(
        &mut self,
        raw_date: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = self.inline_form_picker.clone() else {
            return;
        };
        let res = self.workspace.update(cx, |ws, ws_cx| {
            let out = apply_inline_form_picker_date(&mut ws.state.session, &picker, &raw_date);
            match out {
                Ok(()) => {
                    ws.state.sync_chrome_from_session();
                    ws.invalidate_document_caches();
                    ws_cx.notify();
                    Ok(())
                }
                Err(err) => {
                    let msg = localized_command_error(ws.state.session.locale(), &err);
                    ws.announce_command_error(msg.clone());
                    Err(msg)
                }
            }
        });
        match res {
            Ok(Ok(())) => {
                self.inline_form_picker = None;
                self.notify_ime_and_selection(window, cx);
                cx.notify();
            }
            Ok(Err(msg)) => {
                if let Some(p) = &mut self.inline_form_picker {
                    p.validation_error = Some(msg);
                }
                cx.notify();
            }
            Err(_) => {}
        }
    }

    fn render_inline_form_picker_overlay(
        &self,
        frame: &CanvasRenderFrame,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let picker = self.inline_form_picker.as_ref()?;
        let page = frame.geometry.page_screen_rect(picker.page_index)?;
        let ws_ent = self.workspace.upgrade()?;
        let cat = catalog(ws_ent.read(cx).state.session.locale());
        let z = frame.geometry.zoom.max(0.1);
        let origin = self.last_canvas_origin_px.get();
        let left_px = (origin.0 + page.screen_x_px + picker.anchor_rect_pt.x0 * z) as f32;
        let top_px = (origin.1
            + page.screen_y_px
            + (picker.anchor_rect_pt.y1 - page.visible_y_min_pt) * z
            + 4.0) as f32;

        let mut card = v_flex()
            .id("inline-form-picker-popover")
            .w(px(260.0))
            .gap_1p5()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .shadow_md()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            });
        if let Some(err) = &picker.validation_error {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .child(err.clone()),
            );
        }
        card = match picker.kind {
            InlineFormPickerKind::DropDownList => self.fill_dropdown_picker(card, picker, cat, cx),
            InlineFormPickerKind::ComboBox => self.fill_combobox_picker(card, picker, cat, cx),
            InlineFormPickerKind::Date => self.fill_date_picker(card, cat, cx),
        };
        let placed = anchored()
            .anchor(Anchor::TopLeft)
            .snap_to_window_with_margin(px(8.0))
            .position(point(px(left_px), px(top_px)))
            .child(card);
        Some(
            deferred(placed)
                .with_priority(POPUP_PRIORITY)
                .into_any_element(),
        )
    }

    fn fill_dropdown_picker(
        &self,
        card: gpui_kit::Stateful<gpui_kit::Div>,
        picker: &InlineFormPickerState,
        cat: &Catalog,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        if picker.items.is_empty() {
            return card.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("formPicker.noItems")),
            );
        }
        let mut list = v_flex().max_h(px(200.0)).overflow_y_scrollbar().gap_0p5();
        for (idx, (disp, val)) in picker.items.iter().enumerate() {
            let active = picker.current_value == *val || picker.current_value == *disp;
            let choice = val.clone();
            let row = div()
                .id(SharedString::from(format!("form-picker-opt-{idx}")))
                .px_2()
                .py_1()
                .rounded_sm()
                .cursor_pointer()
                .text_xs()
                .when(active, |d| d.bg(cx.theme().accent))
                .hover(|d| d.bg(cx.theme().accent))
                .child(disp.clone())
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.commit_inline_form_picker_choice(choice.clone(), window, cx);
                }));
            list = list.child(row);
        }
        card.child(list)
    }

    fn fill_combobox_picker(
        &self,
        mut card: gpui_kit::Stateful<gpui_kit::Div>,
        picker: &InlineFormPickerState,
        cat: &Catalog,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        if let Some(input) = self.inline_form_picker_input.clone() {
            let inp_apply = input.clone();
            card = card.child(
                h_flex()
                    .flex_row_dir(cx)
                    .gap_1()
                    .child(div().flex_1().child(Input::new(&input).xsmall()))
                    .child(
                        Button::new("form-picker-combo-apply")
                            .primary()
                            .xsmall()
                            .label(cat.translate("formPicker.apply"))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                let text = inp_apply.read(cx).value().to_string();
                                view.commit_inline_form_picker_choice(text, window, cx);
                            })),
                    ),
            );
        }
        self.fill_dropdown_picker(card, picker, cat, cx)
    }

    fn fill_date_picker(
        &self,
        mut card: gpui_kit::Stateful<gpui_kit::Div>,
        cat: &Catalog,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        if let Some(input) = self.inline_form_picker_input.clone() {
            let inp_apply = input.clone();
            card = card.child(
                h_flex()
                    .flex_row_dir(cx)
                    .gap_1()
                    .child(div().flex_1().child(Input::new(&input).xsmall()))
                    .child(
                        Button::new("form-picker-date-apply")
                            .primary()
                            .xsmall()
                            .label(cat.translate("formPicker.apply"))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                let text = inp_apply.read(cx).value().to_string();
                                view.commit_inline_form_picker_date(text, window, cx);
                            })),
                    ),
            );
        }
        card.child(
            Button::new("form-picker-date-today")
                .outline()
                .xsmall()
                .label(cat.translate("formPicker.today"))
                .on_click(cx.listener(|view, _, window, cx| {
                    let today = today_iso_date();
                    view.commit_inline_form_picker_date(today, window, cx);
                })),
        )
    }
}

fn form_tab_key_direction(keystroke: &gpui_kit::Keystroke) -> Option<bool> {
    if keystroke.modifiers.control || keystroke.modifiers.alt || keystroke.modifiers.platform {
        return None;
    }
    let lower = keystroke.key.trim().to_ascii_lowercase();
    if lower == "backtab" {
        return Some(false);
    }
    if lower == "tab" {
        return Some(!keystroke.modifiers.shift);
    }
    None
}

fn build_canvas_context_menu(
    menu: PopupMenu,
    snap: &CanvasContextMenuSnapshot,
    ws_weak: WeakEntity<AppWorkspaceView>,
    canvas_weak: WeakEntity<DocumentCanvasView>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(ws_ent) = ws_weak.upgrade() else {
        return menu;
    };
    let (locale, read_only) = {
        let ws = ws_ent.read(cx);
        (
            ws.state.session.locale(),
            is_canvas_read_only(&ws.state.session),
        )
    };
    let cat = catalog(locale);
    if read_only {
        let ws = ws_ent.read(cx);
        return add_slot_menu_item(
            menu,
            &ws.state,
            cat,
            "edit.copy",
            ws_weak.clone(),
            canvas_weak,
        );
    }
    let vis = ws_ent.read(cx).state.chrome.feature_visibility;
    let menu = add_proofing_menu_items(
        menu,
        snap,
        &vis,
        cat,
        (ws_weak.clone(), canvas_weak.clone()),
        window,
        cx,
    );
    let ws = ws_ent.read(cx);
    let menu = add_slot_menu_item(
        menu,
        &ws.state,
        cat,
        "edit.cut",
        ws_weak.clone(),
        canvas_weak.clone(),
    );
    let menu = add_slot_menu_item(
        menu,
        &ws.state,
        cat,
        "edit.copy",
        ws_weak.clone(),
        canvas_weak.clone(),
    );
    let menu = add_slot_menu_item(
        menu,
        &ws.state,
        cat,
        "edit.paste",
        ws_weak.clone(),
        canvas_weak.clone(),
    );
    let menu = add_slot_menu_item(
        menu,
        &ws.state,
        cat,
        "edit.pastePlain",
        ws_weak.clone(),
        canvas_weak.clone(),
    );
    let menu = menu.separator();
    let menu = add_slot_menu_item(
        menu,
        &ws.state,
        cat,
        "format.font",
        ws_weak.clone(),
        canvas_weak.clone(),
    );
    let menu = add_slot_menu_item(
        menu,
        &ws.state,
        cat,
        "format.paragraph",
        ws_weak.clone(),
        canvas_weak.clone(),
    );
    let mut menu = add_slot_menu_item(
        menu,
        &ws.state,
        cat,
        "insert.hyperlink",
        ws_weak.clone(),
        canvas_weak.clone(),
    );
    if snap.has_hyperlink {
        let remove_label = cat.translate("hyperlinkPopup.removeLink");
        let link_id = snap.hyperlink_id;
        let ws_c = ws_weak.clone();
        let cv_c = canvas_weak.clone();
        let can_rm = CommandId::new("insert.removeHyperlink")
            .ok()
            .is_some_and(|cmd| ws.state.session.can_execute(&cmd).enabled);
        menu = menu.item(PopupMenuItem::new(remove_label).disabled(!can_rm).on_click(
            move |_, window, app| {
                let params = match link_id {
                    Some(id) => json!({ "hyperlinkId": id.0 }),
                    None => json!({}),
                };
                run_menu_command("insert.removeHyperlink", params, &ws_c, &cv_c, window, app);
            },
        ));
    }
    let show_review_group = vis.is_enabled(FeatureGroup::Reviewing);
    let menu = if show_review_group || snap.active_comment_id.is_some() {
        add_review_menu_items(
            menu,
            snap,
            &ws.state.settings.custom_shortcuts,
            show_review_group,
            cat,
            (ws_weak.clone(), canvas_weak.clone()),
        )
    } else {
        menu
    };
    let menu = add_table_menu_items(
        menu,
        &ws.state,
        cat,
        snap.in_table,
        ws_weak.clone(),
        canvas_weak.clone(),
    );
    let menu = if vis.is_enabled(FeatureGroup::Forms)
        && active_sdt_for_session(&ws.state.session).is_some()
    {
        add_slot_menu_item(
            menu.separator(),
            &ws.state,
            cat,
            "form.properties",
            ws_weak.clone(),
            canvas_weak.clone(),
        )
    } else {
        menu
    };
    add_drawing_menu_items(menu, &ws.state, cat, snap.has_drawing, ws_weak, canvas_weak)
}

fn add_review_menu_items(
    mut menu: PopupMenu,
    snap: &CanvasContextMenuSnapshot,
    custom_shortcuts: &rocx_commands::CustomKeymap,
    show_review_group: bool,
    cat: &Catalog,
    (ws_weak, canvas_weak): (
        WeakEntity<AppWorkspaceView>,
        WeakEntity<DocumentCanvasView>,
    ),
) -> PopupMenu {
    menu = menu.separator();
    if show_review_group {
        let new_comment_label = cat.translate("comments.newComment");
        let ws_nc = ws_weak.clone();
        let nc_shortcut =
            crate::keymap_bridge::shortcut_label_for_slot("comment.new", custom_shortcuts);
        menu = menu.item(
            crate::keymap_bridge::popup_menu_item_with_shortcut(new_comment_label, nc_shortcut)
                .icon(lucide_15_icon(IconName::MessageSquarePlus))
                .disabled(!snap.can_add_comment)
                .on_click(move |_, window, app| {
                    let _ = ws_nc.update(app, |ws, ws_cx| {
                        ws.trigger_new_comment_composer(window, ws_cx);
                    });
                }),
        );
    }
    if let Some(comment_id) = snap.active_comment_id.as_ref() {
        if snap.active_comment_is_current_user {
            let cid_edit = comment_id.clone();
            let ws_edit = ws_weak.clone();
            menu = menu.item(
                PopupMenuItem::new(cat.translate("comments.editComment"))
                    .icon(lucide_15_icon(IconName::Pencil))
                    .disabled(!snap.can_edit_comment)
                    .on_click(move |_, window, app| {
                        let _ = ws_edit.update(app, |ws, ws_cx| {
                            ws.open_and_edit_comment(&cid_edit, window, ws_cx);
                        });
                    }),
            );
        }
        let cid_rm = comment_id.clone();
        let ws_rm = ws_weak.clone();
        let cv_rm = canvas_weak.clone();
        menu = menu.item(
            PopupMenuItem::new(cat.translate("comments.removeComment"))
                .icon(lucide_15_icon(IconName::Trash))
                .disabled(!snap.can_remove_comment)
                .on_click(move |_, window, app| {
                    let _ = ws_rm.update(app, |ws, ws_cx| {
                        ws.delete_comment_from_pane(cid_rm.clone(), window, ws_cx);
                    });
                    let _ = cv_rm.update(app, |cv, cv_cx| {
                        cv.notify_ime_and_selection(window, cv_cx);
                        cv_cx.notify();
                    });
                }),
        );
    }
    if show_review_group && let Some(group_id) = snap.active_revision_group_id {
        let ws_acc = ws_weak.clone();
        let cv_acc = canvas_weak.clone();
        menu = menu.item(
            PopupMenuItem::new(cat.translate("review.accept"))
                .disabled(!snap.can_accept_change)
                .on_click(move |_, window, app| {
                    run_menu_command(
                        "review.acceptChange",
                        json!({ "groupId": group_id }),
                        &ws_acc,
                        &cv_acc,
                        window,
                        app,
                    );
                }),
        );
        menu = menu.item(
            PopupMenuItem::new(cat.translate("review.reject"))
                .disabled(!snap.can_reject_change)
                .on_click(move |_, window, app| {
                    run_menu_command(
                        "review.rejectChange",
                        json!({ "groupId": group_id }),
                        &ws_weak,
                        &canvas_weak,
                        window,
                        app,
                    );
                }),
        );
    }
    menu
}

fn add_spelling_menu_items(
    mut menu: PopupMenu,
    snap: &CanvasContextMenuSnapshot,
    cat: &Catalog,
    ws_weak: WeakEntity<AppWorkspaceView>,
    canvas_weak: WeakEntity<DocumentCanvasView>,
) -> (PopupMenu, bool) {
    if snap.suggestions.is_empty() && snap.spelling_word.is_none() {
        return (menu, false);
    }
    for suggestion in &snap.suggestions {
        let rep = suggestion.clone();
        let ws_c = ws_weak.clone();
        let cv_c = canvas_weak.clone();
        menu = menu.item(
            PopupMenuItem::new(suggestion.clone()).on_click(move |_, window, app| {
                run_menu_command(
                    "proof.replaceMisspelling",
                    json!({ "replacement": rep }),
                    &ws_c,
                    &cv_c,
                    window,
                    app,
                );
            }),
        );
    }
    let word_opt = snap.spelling_word.clone();
    let ignore_label = cat.translate("proofing.ignoreAll");
    let ws_ig = ws_weak.clone();
    let cv_ig = canvas_weak.clone();
    let w1 = word_opt.clone();
    menu = menu.item(
        PopupMenuItem::new(ignore_label).on_click(move |_, window, app| {
            let params = match &w1 {
                Some(w) => json!({ "word": w }),
                None => json!({}),
            };
            run_menu_command("proof.ignoreWord", params, &ws_ig, &cv_ig, window, app);
        }),
    );

    if let Some(word) = word_opt {
        let add_label = cat.translate("proofing.addToDictionary");
        let ws_add = ws_weak;
        let cv_add = canvas_weak;
        menu = menu.item(
            PopupMenuItem::new(add_label).on_click(move |_, window, app| {
                let _ = ws_add.update(app, |ws, ws_cx| {
                    let _ =
                        add_and_save_custom_word(&ws.state.profile, &word, &mut ws.state.session);
                    ws.invalidate_document_caches();
                    ws_cx.notify();
                });
                let _ = cv_add.update(app, |cv, cv_cx| {
                    cv.notify_ime_and_selection(window, cv_cx);
                    cv_cx.notify();
                });
            }),
        );
    }
    (menu, true)
}

fn add_grammar_menu_items(
    mut menu: PopupMenu,
    snap: &CanvasContextMenuSnapshot,
    cat: &Catalog,
    ws_weak: WeakEntity<AppWorkspaceView>,
    canvas_weak: WeakEntity<DocumentCanvasView>,
) -> (PopupMenu, bool) {
    let Some(issue) = &snap.grammar_issue else {
        return (menu, false);
    };
    let cat_label = match issue.category {
        rocx_proof::ProofCategory::Grammar => cat.translate("proofing.categoryGrammar"),
        rocx_proof::ProofCategory::Style => cat.translate("proofing.categoryStyle"),
        rocx_proof::ProofCategory::Spelling => cat.translate("proofing.categorySpelling"),
        rocx_proof::ProofCategory::Compliance => cat.translate("proofing.categoryCompliance"),
    };
    menu = menu.item(PopupMenuItem::new(format!("[{cat_label}] {}", issue.message)).disabled(true));
    for suggestion in &issue.suggestions {
        let rep = suggestion.clone();
        let pid = issue.paragraph_id;
        let start = issue.utf16_start;
        let end = issue.utf16_end;
        let ws_c = ws_weak.clone();
        let cv_c = canvas_weak.clone();
        menu = menu.item(
            PopupMenuItem::new(suggestion.clone()).on_click(move |_, window, app| {
                run_menu_command(
                    "proof.replaceMisspelling",
                    json!({
                        "paragraphId": pid,
                        "start": start,
                        "end": end,
                        "replacement": rep,
                    }),
                    &ws_c,
                    &cv_c,
                    window,
                    app,
                );
            }),
        );
    }
    let rule_code = issue.rule_code.clone();
    let disable_label = cat.translate("proofing.grammarDisableRule");
    menu = menu.item(
        PopupMenuItem::new(disable_label).on_click(move |_, window, app| {
            run_menu_command(
                "proof.ignoreRule",
                json!({ "ruleId": rule_code }),
                &ws_weak,
                &canvas_weak,
                window,
                app,
            );
        }),
    );
    (menu, true)
}

fn add_synonyms_menu_items(
    mut menu: PopupMenu,
    snap: &CanvasContextMenuSnapshot,
    cat: &Catalog,
    ws_weak: WeakEntity<AppWorkspaceView>,
    canvas_weak: WeakEntity<DocumentCanvasView>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> (PopupMenu, bool) {
    if snap.synonym_word.is_none() {
        return (menu, false);
    }
    let synonyms = snap.synonyms.clone();
    let thesaurus_label = cat.translate("ribbon.slots.thesaurus");
    let th_shortcut = ws_weak.upgrade().and_then(|ent| {
        crate::keymap_bridge::shortcut_label_for_slot(
            "tools.thesaurus",
            &ent.read(cx).state.settings.custom_shortcuts,
        )
    });
    menu = menu.submenu(
        cat.translate("proofing.synonyms"),
        window,
        cx,
        move |mut sub, _, _| {
            for syn in &synonyms {
                let rep = syn.clone();
                let ws_s = ws_weak.clone();
                let cv_s = canvas_weak.clone();
                sub = sub.item(
                    PopupMenuItem::new(syn.clone()).on_click(move |_, win, app| {
                        run_menu_command(
                            "proof.replaceWithSynonym",
                            json!({ "synonym": rep }),
                            &ws_s,
                            &cv_s,
                            win,
                            app,
                        );
                    }),
                );
            }
            if !synonyms.is_empty() {
                sub = sub.separator();
            }
            let ws_th = ws_weak.clone();
            sub.item(
                crate::keymap_bridge::popup_menu_item_with_shortcut(
                    thesaurus_label.clone(),
                    th_shortcut.clone(),
                )
                .icon(lucide_15_icon(slot_icon("tools.thesaurus")))
                .on_click(move |_, win, app| {
                    let _ = ws_th.update(app, |ws, ws_cx| {
                        ws.open_dialog_for_kind(ActiveDialog::Thesaurus, win, ws_cx);
                    });
                }),
            )
        },
    );
    (menu, true)
}

fn compliance_context_menu_labels(
    issue: &crate::ui::canvas_interaction::ContextMenuComplianceDiagnostic,
    cat: &Catalog,
) -> (String, String) {
    let correct_label = cat
        .translate("compliance.contextMenu.correctRule")
        .replace("{rule}", &issue.rule_title);
    let ignore_label = cat.translate("compliance.contextMenu.dontCheckThis");
    (correct_label, ignore_label)
}

fn add_compliance_menu_items(
    mut menu: PopupMenu,
    snap: &CanvasContextMenuSnapshot,
    cat: &Catalog,
    ws_weak: WeakEntity<AppWorkspaceView>,
    canvas_weak: WeakEntity<DocumentCanvasView>,
) -> (PopupMenu, bool) {
    let Some(issue) = &snap.compliance_issue else {
        return (menu, false);
    };
    let (correct_label, ignore_label) = compliance_context_menu_labels(issue, cat);
    let issue_for_correct = issue.clone();
    let ws_correct = ws_weak.clone();
    menu = menu.item(
        PopupMenuItem::new(correct_label).on_click(move |_, window, app| {
            let _ = ws_correct.update(app, |ws, ws_cx| {
                ws.dialog_host.compliance_correct =
                    crate::ui::dialogs::compliance_dialog::ComplianceCorrectDialogState::from_context_issue(
                        &issue_for_correct,
                    );
                ws.dialog_host.pending_preserve_dialog = Some(ActiveDialog::ComplianceCorrect);
                ws.open_dialog_for_kind(ActiveDialog::ComplianceCorrect, window, ws_cx);
            });
        }),
    );

    let pid = issue.paragraph_id;
    let rule_id = issue.rule_id.clone();
    let hash = issue.occurrence_hash;
    menu = menu.item(
        PopupMenuItem::new(ignore_label).on_click(move |_, window, app| {
            run_menu_command(
                "proof.ignoreComplianceOccurrence",
                json!({
                    "paragraphId": pid,
                    "ruleId": rule_id,
                    "occurrenceHash": hash,
                }),
                &ws_weak,
                &canvas_weak,
                window,
                app,
            );
        }),
    );
    (menu, true)
}

fn add_proofing_menu_items(
    menu: PopupMenu,
    snap: &CanvasContextMenuSnapshot,
    vis: &FeatureVisibility,
    cat: &Catalog,
    (ws_weak, canvas_weak): (WeakEntity<AppWorkspaceView>, WeakEntity<DocumentCanvasView>),
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (menu, added_sp) =
        add_spelling_menu_items(menu, snap, cat, ws_weak.clone(), canvas_weak.clone());
    let (menu, added_gr) =
        add_grammar_menu_items(menu, snap, cat, ws_weak.clone(), canvas_weak.clone());
    let (menu, added_comp) = if vis.is_enabled(FeatureGroup::Scientific) {
        add_compliance_menu_items(menu, snap, cat, ws_weak.clone(), canvas_weak.clone())
    } else {
        (menu, false)
    };
    let (menu, added_syn) =
        add_synonyms_menu_items(menu, snap, cat, ws_weak, canvas_weak, window, cx);
    if added_sp || added_gr || added_comp || added_syn {
        menu.separator()
    } else {
        menu
    }
}

fn add_table_menu_items(
    mut menu: PopupMenu,
    state: &DocumentWindowState,
    cat: &Catalog,
    in_table: bool,
    ws_weak: WeakEntity<AppWorkspaceView>,
    canvas_weak: WeakEntity<DocumentCanvasView>,
) -> PopupMenu {
    if !in_table {
        return menu;
    }
    menu = menu.separator();
    for slot_id in [
        "table.insertRowAbove",
        "table.insertRowBelow",
        "table.deleteRow",
        "table.insertColumnLeft",
        "table.insertColumnRight",
        "table.deleteColumn",
        "table.mergeCells",
        "table.splitCell",
        "table.properties",
    ] {
        menu = add_slot_menu_item(
            menu,
            state,
            cat,
            slot_id,
            ws_weak.clone(),
            canvas_weak.clone(),
        );
    }
    menu
}

pub(crate) const fn drawing_context_menu_slots(is_shape: bool) -> &'static [&'static str] {
    if is_shape {
        &["shape.properties", "shape.resize", "shape.delete"]
    } else {
        &["image.resize", "image.crop", "image.delete"]
    }
}

fn add_drawing_menu_items(
    mut menu: PopupMenu,
    state: &DocumentWindowState,
    cat: &Catalog,
    has_drawing: bool,
    ws_weak: WeakEntity<AppWorkspaceView>,
    canvas_weak: WeakEntity<DocumentCanvasView>,
) -> PopupMenu {
    if !has_drawing {
        return menu;
    }
    let vis = state.chrome.feature_visibility;
    let is_shape = rocx_commands::selected_drawing_is_shape(&state.session);
    if !is_shape && rocx_commands::selected_drawing_is_smartart(&state.session) {
        if !vis.is_enabled(FeatureGroup::SmartGraphics) {
            return menu;
        }
        return add_smartart_menu_items(menu.separator(), state, cat, ws_weak, canvas_weak);
    }
    if !is_shape && rocx_commands::selected_drawing_is_media_or_ole(&state.session) {
        if !vis.is_enabled(FeatureGroup::ShapesAndObjects) {
            return menu;
        }
        return add_media_ole_menu_items(menu.separator(), state, cat, ws_weak, canvas_weak);
    }
    if is_shape && !vis.is_enabled(FeatureGroup::ShapesAndObjects) {
        return menu;
    }
    menu = menu.separator();
    if !is_shape
        && rocx_commands::selected_drawing_is_barcode(&state.session)
        && vis.is_enabled(FeatureGroup::SmartGraphics)
    {
        let can_edit = !is_canvas_read_only(&state.session);
        let ws_edit = ws_weak.clone();
        menu = menu.item(
            PopupMenuItem::new(crate::chrome_router::ensure_menu_ellipsis(
                cat.translate("dialogs.barcode.editTitle"),
            ))
            .disabled(!can_edit)
            .on_click(move |_, window, app| {
                let _ = ws_edit.update(app, |ws, ws_cx| {
                    ws.open_dialog_for_kind(
                        crate::state::ActiveDialog::InsertBarcode,
                        window,
                        ws_cx,
                    );
                });
            }),
        );
    }
    for &slot_id in drawing_context_menu_slots(is_shape) {
        if vis.is_slot_visible(slot_id) {
            menu = add_slot_menu_item(
                menu,
                state,
                cat,
                slot_id,
                ws_weak.clone(),
                canvas_weak.clone(),
            );
        }
    }
    menu
}

/// Returns `true` when a translated canvas shortcut dispatch is permitted by `vis`.
#[must_use]
pub(crate) fn is_canvas_dispatch_allowed(dispatch: &KeyDispatch, vis: &FeatureVisibility) -> bool {
    match dispatch {
        KeyDispatch::Shortcut(req) => vis.is_command_visible(req.command.as_str()),
        KeyDispatch::HostDialog { dialog, .. } => vis.is_dialog_visible(*dialog),
        KeyDispatch::InsertText(_)
        | KeyDispatch::HostAction { .. }
        | KeyDispatch::CancelIme
        | KeyDispatch::Ignored => true,
    }
}

fn add_smartart_menu_items(
    menu: PopupMenu,
    state: &DocumentWindowState,
    cat: &Catalog,
    ws_weak: WeakEntity<AppWorkspaceView>,
    canvas_weak: WeakEntity<DocumentCanvasView>,
) -> PopupMenu {
    let can_edit = !is_canvas_read_only(&state.session);
    let ws_edit = ws_weak.clone();
    let menu = menu.item(
        PopupMenuItem::new(crate::chrome_router::ensure_menu_ellipsis(
            cat.translate("dialogs.smartArt.editTitle"),
        ))
        .disabled(!can_edit)
        .on_click(move |_, window, app| {
            let _ = ws_edit.update(app, |ws, ws_cx| {
                ws.open_dialog_for_kind(crate::state::ActiveDialog::SmartArt, window, ws_cx);
            });
        }),
    );
    let del_label = slot_descriptor("image.delete")
        .map(|d| cat.translate(d.label_key))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Delete".to_owned());
    menu.item(
        PopupMenuItem::new(del_label)
            .disabled(!can_edit)
            .on_click(move |_, _, app| {
                if let Ok(cmd_id) = CommandId::new("image.delete") {
                    let _ = ws_weak.update(app, |ws, ws_cx| {
                        let _ = execute_canvas_command_on_workspace(
                            ws,
                            CommandRequest::new(cmd_id, json!({})),
                            ws_cx,
                        );
                    });
                    let _ = canvas_weak.update(app, |_, cv_cx| cv_cx.notify());
                }
            }),
    )
}

fn add_media_ole_menu_items(
    menu: PopupMenu,
    state: &DocumentWindowState,
    cat: &Catalog,
    ws_weak: WeakEntity<AppWorkspaceView>,
    canvas_weak: WeakEntity<DocumentCanvasView>,
) -> PopupMenu {
    let can_edit = !is_canvas_read_only(&state.session);
    let selected_id = state.session.selection().selected_drawing();
    let summary_opt = selected_id.and_then(|nid| {
        rocx_store::list_embedded_objects(state.session.package())
            .into_iter()
            .find(|item| item.node_id == nid)
    });

    let ws_props = ws_weak.clone();
    let mut menu = menu.item(
        PopupMenuItem::new(crate::chrome_router::ensure_menu_ellipsis(
            cat.translate("dialogs.mediaOle.properties"),
        ))
        .disabled(!can_edit)
        .on_click(move |_, window, app| {
            let _ = ws_props.update(app, |ws, ws_cx| {
                ws.open_dialog_for_kind(crate::state::ActiveDialog::InsertMediaOle, window, ws_cx);
            });
        }),
    );

    if let Some(summary) = summary_opt
        && summary.kind != rocx_store::EmbeddedObjectKind::OnlineMedia
    {
        let nid = summary.node_id.0;
        let fname = summary
            .filename
            .clone()
            .unwrap_or_else(|| format!("attachment_{nid}"));
        let ws_ext = ws_weak.clone();
        menu = menu.item(
            PopupMenuItem::new(cat.translate("dialogs.mediaOle.extractButton")).on_click(
                move |_, window, app| {
                    let fname_cloned = fname.clone();
                    let _ = ws_ext.update(app, |ws, ws_cx| {
                        ws.open_native_extract_media_dialog(nid, &fname_cloned, window, ws_cx);
                    });
                },
            ),
        );
    }

    menu.item(
        PopupMenuItem::new(cat.translate("dialogs.mediaOle.removeButton"))
            .disabled(!can_edit)
            .on_click(move |_, _, app| {
                if let Ok(cmd_id) = CommandId::new("media.remove") {
                    let _ = ws_weak.update(app, |ws, ws_cx| {
                        let _ = execute_canvas_command_on_workspace(
                            ws,
                            CommandRequest::new(cmd_id, json!({})),
                            ws_cx,
                        );
                    });
                    let _ = canvas_weak.update(app, |_, cv_cx| cv_cx.notify());
                }
            }),
    )
}

fn add_slot_menu_item(
    menu: PopupMenu,
    state: &DocumentWindowState,
    cat: &Catalog,
    slot_id: &'static str,
    ws_weak: WeakEntity<AppWorkspaceView>,
    canvas_weak: WeakEntity<DocumentCanvasView>,
) -> PopupMenu {
    let slot = HostChromeRouter::slot_state(&state.session, &state.chrome, slot_id);
    let raw_label = slot_descriptor(slot_id)
        .map(|d| cat.translate(d.label_key))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| slot_id.to_owned());
    let label = if crate::chrome_router::slot_opens_dialog_in_menu(slot_id) {
        crate::chrome_router::ensure_menu_ellipsis(raw_label)
    } else {
        raw_label
    };
    let shortcut =
        crate::keymap_bridge::shortcut_label_for_slot(slot_id, &state.settings.custom_shortcuts);
    menu.item(
        crate::keymap_bridge::popup_menu_item_with_shortcut(label, shortcut)
            .disabled(!slot.enabled)
            .on_click(move |_, window, app| {
                if let Some(dialog) = dialog_for_slot(slot_id) {
                    let _ = ws_weak.update(app, |ws, ws_cx| {
                        ws.open_dialog_for_kind(dialog, window, ws_cx);
                    });
                    return;
                }
                let _ = ws_weak.update(app, |ws, ws_cx| {
                    if matches!(slot_id, "edit.paste" | "edit.pastePlain") {
                        if let Ok(cmd_id) = CommandId::new("edit.paste") {
                            let mode = if slot_id == "edit.pastePlain" {
                                "keepTextOnly"
                            } else {
                                ws.state.settings.default_paste_mode.as_command_mode()
                            };
                            let _ = execute_canvas_command_on_workspace(
                                ws,
                                CommandRequest::new(cmd_id, json!({ "mode": mode })),
                                ws_cx,
                            );
                        }
                    } else {
                        let mut cb = NoopChromeCallbacks;
                        let res =
                            HostChromeRouter::activate_slot(&mut ws.state, slot_id, None, &mut cb);
                        if let ChromeActivationResult::HostActionRequested { action, .. } = res {
                            ws.trigger_host_action(action, window, ws_cx);
                        } else if let ChromeActivationResult::Error { message, .. } = res {
                            ws.state.chrome.last_status_banner = Some(message);
                        } else {
                            if matches!(slot_id, "edit.cut" | "edit.copy") {
                                sync_os_clipboard_after_copy(ws, ws_cx);
                            }
                            ws.invalidate_document_caches();
                        }
                    }
                    ws_cx.notify();
                });
                let _ = canvas_weak.update(app, |cv, cv_cx| {
                    cv.notify_ime_and_selection(window, cv_cx);
                    cv_cx.notify();
                });
            }),
    )
}

fn run_menu_command(
    command: &str,
    params: serde_json::Value,
    ws_weak: &WeakEntity<AppWorkspaceView>,
    canvas_weak: &WeakEntity<DocumentCanvasView>,
    window: &mut Window,
    app: &mut App,
) {
    let Ok(cmd) = CommandId::new(command) else {
        return;
    };
    let _ = ws_weak.update(app, |ws, ws_cx| {
        let _ = execute_canvas_command_on_workspace(ws, CommandRequest::new(cmd, params), ws_cx);
        ws_cx.notify();
    });
    let _ = canvas_weak.update(app, |cv, cv_cx| {
        cv.notify_ime_and_selection(window, cv_cx);
        cv_cx.notify();
    });
}

fn apply_right_click_hit(session: &mut EditorSession, page_idx: usize, page_pt: (f64, f64)) {
    if let Ok(layout) = session.ensure_layout()
        && let Some(hit) = hit_test_drawing_at_page_point(layout, page_idx, page_pt)
    {
        if !is_canvas_read_only(session) {
            let _ = select_drawing_at_hit(session, &hit);
        }
    } else if session.selection().is_caret_collapsed() {
        let _ = hit_test_and_select_at_page_point(session, page_idx, page_pt, false);
    }
}

const fn document_canvas_element_id(pane: SplitPaneFocus) -> &'static str {
    match pane {
        SplitPaneFocus::Top => "docx-canvas-surface",
        SplitPaneFocus::Bottom => "docx-canvas-surface-bottom",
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

fn resolve_a11y_snapshot_for_session(
    cache_cell: &RefCell<Option<A11yCacheEntry>>,
    session: &EditorSession,
    visible_pages: &[usize],
    geometry: &DocumentViewportGeometry,
    os_scale: f32,
    origin: (f64, f64),
) -> A11yDocumentSnapshot {
    let Some(layout) = session.cached_layout() else {
        *cache_cell.borrow_mut() = None;
        return A11yDocumentSnapshot::default();
    };
    let sel = session.selection();
    let key = A11ySnapshotCacheKey {
        doc_id: session.document_id().clone(),
        revision: session.store().revision(),
        layout_ptr: std::ptr::from_ref(layout.as_ref()) as usize,
        markup_mode: session.markup_mode(),
        markup_filter_hash: session.markup_filter().fingerprint(),
        visible_pages: visible_pages.to_vec(),
        anchor: sel.anchor(),
        focus: sel.focus(),
        geometry_signature: (
            geometry.total_width_px.to_bits(),
            geometry.total_height_px.to_bits(),
            os_scale.to_bits(),
            geometry.pages.len(),
        ),
        viewport_config: geometry.config,
    };
    if let Some((cached_key, cached_origin, cached_snap)) = cache_cell.borrow().as_ref()
        && *cached_key == key
    {
        let mut snap = cached_snap.clone();
        let dx = (origin.0 - cached_origin.0) as f32;
        let dy = (origin.1 - cached_origin.1) as f32;
        snap.translate_by(dx, dy);
        return snap;
    }
    let built =
        build_a11y_document_snapshot(session, layout, visible_pages, Some(geometry), origin);
    *cache_cell.borrow_mut() = Some((key, origin, built.clone()));
    built
}

fn resolve_a11y_snapshot_cached(
    cache_cell: &RefCell<Option<A11yCacheEntry>>,
    workspace: &WeakEntity<AppWorkspaceView>,
    frame: &CanvasRenderFrame,
    origin: (f64, f64),
    cx: &App,
) -> A11yDocumentSnapshot {
    let Some(ws_ent) = workspace.upgrade() else {
        return A11yDocumentSnapshot::default();
    };
    let ws = ws_ent.read(cx);
    resolve_a11y_snapshot_for_session(
        cache_cell,
        &ws.state.session,
        &frame.visible_pages,
        &frame.geometry,
        frame.os_scale,
        origin,
    )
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

fn paint_canvas_sheets_and_tiles(
    frame: &CanvasRenderFrame,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let viewport_clip = window.content_mask().bounds;
    let paint_shadow = frame.geometry.shows_sheet_shadow();
    for page in &frame.geometry.pages {
        let sheet = page_bounds_in_window(bounds, page);
        if sheet.intersect(&viewport_clip).is_empty() {
            continue;
        }
        paint_page_sheet(window, sheet, paint_shadow, frame.tokens);
    }
    for slice in &frame.tiles {
        let Some(image) = slice.image.as_ref() else {
            continue;
        };
        let tile_bounds = Bounds {
            origin: point(
                bounds.origin.x + px(slice.scheduled.screen_x_px as f32),
                bounds.origin.y + px(slice.scheduled.screen_y_px as f32),
            ),
            size: size(
                px(slice.scheduled.screen_width_px as f32),
                px(slice.scheduled.screen_height_px as f32),
            ),
        };
        let paint_bounds = frame
            .geometry
            .page_screen_rect(slice.scheduled.key.page_index)
            .map_or(tile_bounds, |page| {
                tile_bounds.intersect(&page_bounds_in_window(bounds, page))
            });
        if paint_bounds.size.width <= Pixels::ZERO || paint_bounds.size.height <= Pixels::ZERO {
            continue;
        }
        let _ = window.paint_image(
            paint_bounds,
            tile_bounds,
            Corners::default(),
            Arc::clone(image),
            0,
            false,
        );
    }
}

fn clip_rect_to_visible_band(page: &PageViewportRect, rect_pt: kurbo::Rect) -> Option<kurbo::Rect> {
    let y0 = rect_pt.y0.max(page.visible_y_min_pt);
    let y1 = rect_pt.y1.min(page.visible_y_max_pt);
    if y1 <= y0 {
        return None;
    }
    Some(kurbo::Rect::new(rect_pt.x0, y0, rect_pt.x1, y1))
}

fn paint_canvas_overlays(
    frame: &CanvasRenderFrame,
    extras: &CanvasOverlayExtras,
    caret_visible: bool,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    for sel in &frame.selection_rects {
        if let Some(page) = frame.geometry.page_screen_rect(sel.page_index)
            && let Some(clipped) = clip_rect_to_visible_band(page, sel.rect)
            && let Some(quad_bounds) =
                page_rect_to_window_bounds(&frame.geometry, bounds, sel.page_index, clipped)
        {
            window.paint_quad(fill(quad_bounds, frame.tokens.selection_fill));
        }
    }
    for ime in &frame.ime_rects {
        if let Some(page) = frame.geometry.page_screen_rect(ime.page_index)
            && let Some(clipped) = clip_rect_to_visible_band(page, ime.rect)
            && let Some(ime_bounds) =
                page_rect_to_window_bounds(&frame.geometry, bounds, ime.page_index, clipped)
        {
            let line_bounds = Bounds {
                origin: point(
                    ime_bounds.origin.x,
                    ime_bounds.origin.y + ime_bounds.size.height - px(2.0),
                ),
                size: size(ime_bounds.size.width.max(px(2.0)), px(2.0)),
            };
            window.paint_quad(fill(line_bounds, frame.tokens.ime_underline));
        }
    }
    if caret_visible
        && let Some(caret) = &frame.caret_rect
        && let Some(page) = frame.geometry.page_screen_rect(caret.page_index)
    {
        let top_pt = caret.top_pt.max(page.visible_y_min_pt);
        let bot_pt = (caret.top_pt + caret.height_pt).min(page.visible_y_max_pt);
        if bot_pt > top_pt {
            let zoom = frame.geometry.zoom;
            let x = bounds.origin.x + px((page.screen_x_px + caret.x_pt * zoom) as f32);
            let y = bounds.origin.y
                + px((page.screen_y_px + (top_pt - page.visible_y_min_pt) * zoom) as f32);
            let h = ((bot_pt - top_pt) * zoom).max(1.0) as f32;
            let caret_bounds = Bounds {
                origin: point(x, y),
                size: size(px(1.5), px(h)),
            };
            window.paint_quad(fill(caret_bounds, frame.tokens.caret));
        }
    }
    paint_drawing_overlay(frame, extras.drawing_preview, bounds, window);
    paint_header_footer_dividers(frame, extras.hovered_hf_target, bounds, window);
    paint_text_drop_caret_overlay(frame, extras.text_drop_caret.as_ref(), bounds, window, cx);
    paint_table_inserter_guide(frame, extras.hovered_table_inserter, bounds, window);
    paint_ruler_drag_overlay(frame, bounds, window, cx);
    paint_table_resize_overlay(
        frame,
        extras.table_resize_preview.as_ref(),
        bounds,
        window,
        cx,
    );
}

pub(crate) fn drop_caret_window_bounds_px(
    frame: &CanvasRenderFrame,
    caret: rocx_layout::CaretRect,
    bounds: Bounds<Pixels>,
) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
    let zoom = frame.geometry.zoom;
    if !caret.x_pt.is_finite()
        || !caret.top_pt.is_finite()
        || !caret.height_pt.is_finite()
        || caret.height_pt <= 0.0
        || !zoom.is_finite()
        || zoom <= 0.0
    {
        return None;
    }
    let page = frame.geometry.page_screen_rect(caret.page_index)?;
    if !page.screen_x_px.is_finite()
        || !page.screen_y_px.is_finite()
        || !page.visible_y_min_pt.is_finite()
        || !page.visible_y_max_pt.is_finite()
    {
        return None;
    }
    let top_pt = caret.top_pt.max(page.visible_y_min_pt);
    let bot_pt = (caret.top_pt + caret.height_pt).min(page.visible_y_max_pt);
    if bot_pt <= top_pt {
        return None;
    }
    let x = bounds.origin.x + px((page.screen_x_px + caret.x_pt * zoom) as f32);
    let y =
        bounds.origin.y + px((page.screen_y_px + (top_pt - page.visible_y_min_pt) * zoom) as f32);
    let h = ((bot_pt - top_pt) * zoom).max(1.0) as f32;
    let bar = Bounds {
        origin: point(x, y),
        size: size(px(2.0), px(h)),
    };
    let serif = Bounds {
        origin: point(x - px(2.0), y),
        size: size(px(6.0), px(2.0)),
    };
    Some((bar, serif))
}

fn paint_text_drop_caret_overlay(
    frame: &CanvasRenderFrame,
    overlay_opt: Option<&TextDropCaretOverlay>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(overlay) = overlay_opt else {
        return;
    };
    let Some((bar, serif)) = drop_caret_window_bounds_px(frame, overlay.caret, bounds) else {
        return;
    };
    let accent = frame.tokens.drawing_outline;
    window.paint_quad(fill(bar, accent));
    window.paint_quad(fill(serif, accent));
    if overlay.pointer_window_pt_px.0.is_finite() && overlay.pointer_window_pt_px.1.is_finite() {
        let clip = window.content_mask().bounds;
        paint_ruler_drag_readout_pill(
            window,
            cx,
            clip,
            (
                overlay.pointer_window_pt_px.0 + 14.0,
                overlay.pointer_window_pt_px.1 + 16.0,
            ),
            &overlay.tooltip,
            frame.tokens,
        );
    }
}

fn paint_table_inserter_guide(
    frame: &CanvasRenderFrame,
    inserter: Option<(usize, TableHandleKind)>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let Some((page_idx, kind)) = inserter else {
        return;
    };
    let Some(pill) = hovered_pill_for_table_handle(&frame.table_handles, page_idx, kind) else {
        return;
    };
    let Some(page) = frame.geometry.page_screen_rect(page_idx) else {
        return;
    };
    let zoom = frame.geometry.zoom.max(0.1);
    let mut color = frame.tokens.drawing_outline;
    color.a = 0.75;
    let rect_pt = match kind {
        TableHandleKind::InsertRow { .. } => {
            if pill.boundary_pt < page.visible_y_min_pt || pill.boundary_pt > page.visible_y_max_pt
            {
                return;
            }
            let h = 1.5 / zoom;
            kurbo::Rect::new(
                pill.guide_span_pt.0,
                pill.boundary_pt - h * 0.5,
                pill.guide_span_pt.1,
                pill.boundary_pt + h * 0.5,
            )
        }
        TableHandleKind::InsertColumn { .. } => {
            let y0 = pill.guide_span_pt.0.max(page.visible_y_min_pt);
            let y1 = pill.guide_span_pt.1.min(page.visible_y_max_pt);
            if y1 <= y0 {
                return;
            }
            let w = 1.5 / zoom;
            kurbo::Rect::new(
                pill.boundary_pt - w * 0.5,
                y0,
                pill.boundary_pt + w * 0.5,
                y1,
            )
        }
        _ => return,
    };
    if let Some(quad_bounds) =
        page_rect_to_window_bounds(&frame.geometry, bounds, page_idx, rect_pt)
    {
        let viewport_clip = window.content_mask().bounds;
        let hide_ws_mask =
            drawing_overlay_band_mask(&frame.geometry, bounds, viewport_clip, page_idx)
                .map(|clipped| ContentMask { bounds: clipped });
        window.with_content_mask(hide_ws_mask, |window| {
            window.paint_quad(fill(quad_bounds, color));
        });
    }
}

fn paint_table_resize_overlay(
    frame: &CanvasRenderFrame,
    preview_opt: Option<&(usize, TableResizePreview)>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some((page_idx, preview)) = preview_opt else {
        return;
    };
    let Some(page) = frame.geometry.page_screen_rect(*page_idx) else {
        return;
    };
    let sheet = page_bounds_in_window(bounds, page);
    let viewport_clip = window.content_mask().bounds;
    let visible_sheet = sheet.intersect(&viewport_clip);
    if visible_sheet.is_empty() {
        return;
    }
    let hide_ws_mask = drawing_overlay_band_mask(&frame.geometry, bounds, viewport_clip, *page_idx)
        .map(|clipped| ContentMask { bounds: clipped });
    let mut guide_color = frame.tokens.drawing_outline;
    guide_color.a = 0.85;
    let zoom = frame.geometry.zoom;
    let unit = frame.ruler_unit;

    window.with_content_mask(hide_ws_mask, |window| match preview {
        TableResizePreview::Column {
            guide_x_pt,
            readout_pt,
            ..
        } if guide_x_pt.is_finite() => {
            let line_x = f64::from(f32::from(sheet.origin.x)) + *guide_x_pt * zoom;
            let y0 = f64::from(f32::from(visible_sheet.origin.y));
            let y1 = y0 + f64::from(f32::from(visible_sheet.size.height));
            paint_dashed_vertical_line(window, line_x, y0, y1, guide_color);
            let value = *readout_pt / unit.points_per_major_unit();
            let readout = SharedString::from(format!("{value:.2} {}", unit.suffix()));
            paint_ruler_drag_readout_pill(
                window,
                cx,
                visible_sheet,
                (line_x + 5.0, y0 + 6.0),
                &readout,
                frame.tokens,
            );
        }
        TableResizePreview::Row {
            guide_y_pt,
            height_pt,
            ..
        } if guide_y_pt.is_finite()
            && *guide_y_pt >= page.visible_y_min_pt
            && *guide_y_pt <= page.visible_y_max_pt =>
        {
            let line_y =
                f64::from(f32::from(sheet.origin.y)) + (*guide_y_pt - page.visible_y_min_pt) * zoom;
            let x0 = f64::from(f32::from(visible_sheet.origin.x));
            let x1 = x0 + f64::from(f32::from(visible_sheet.size.width));
            paint_dashed_horizontal_line(window, line_y, x0, x1, guide_color);
            let value = *height_pt / unit.points_per_major_unit();
            let readout = SharedString::from(format!("{value:.2} {}", unit.suffix()));
            paint_ruler_drag_readout_pill(
                window,
                cx,
                visible_sheet,
                (x0 + 6.0, line_y + 4.0),
                &readout,
                frame.tokens,
            );
        }
        _ => {}
    });
}

fn paint_ruler_drag_overlay(
    frame: &CanvasRenderFrame,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(guide) = &frame.ruler_drag_guide else {
        return;
    };
    if guide.is_pull_off_delete || !guide.pos_pt.is_finite() {
        return;
    }
    let Some(page) = frame.geometry.page_screen_rect(guide.page_index) else {
        return;
    };
    let sheet = page_bounds_in_window(bounds, page);
    let viewport_clip = window.content_mask().bounds;
    let visible_sheet = sheet.intersect(&viewport_clip);
    if visible_sheet.is_empty() {
        return;
    }
    let mut guide_color = frame.tokens.drawing_outline;
    guide_color.a = 0.85;
    let zoom = frame.geometry.zoom;

    match guide.axis {
        RulerGuideAxis::Vertical => {
            let line_x = f64::from(f32::from(sheet.origin.x)) + guide.pos_pt * zoom;
            let y0 = f64::from(f32::from(visible_sheet.origin.y));
            let y1 = y0 + f64::from(f32::from(visible_sheet.size.height));
            paint_dashed_vertical_line(window, line_x, y0, y1, guide_color);
            paint_ruler_drag_readout_pill(
                window,
                cx,
                visible_sheet,
                (line_x + 5.0, y0 + 6.0),
                &guide.readout,
                frame.tokens,
            );
        }
        RulerGuideAxis::Horizontal => {
            if guide.pos_pt < page.visible_y_min_pt || guide.pos_pt > page.visible_y_max_pt {
                return;
            }
            let line_y = f64::from(f32::from(sheet.origin.y))
                + (guide.pos_pt - page.visible_y_min_pt) * zoom;
            let x0 = f64::from(f32::from(visible_sheet.origin.x));
            let x1 = x0 + f64::from(f32::from(visible_sheet.size.width));
            paint_dashed_horizontal_line(window, line_y, x0, x1, guide_color);
            paint_ruler_drag_readout_pill(
                window,
                cx,
                visible_sheet,
                (x0 + 6.0, line_y + 4.0),
                &guide.readout,
                frame.tokens,
            );
        }
    }
}

fn paint_dashed_vertical_line(window: &mut Window, x: f64, y0: f64, y1: f64, color: Hsla) {
    let mut y = y0;
    for _ in 0..MAX_GUIDE_DASHES {
        if y >= y1 {
            break;
        }
        let dash_h = (y1 - y).min(4.0);
        window.paint_quad(fill(
            Bounds {
                origin: point(px((x - 0.5) as f32), px(y as f32)),
                size: size(px(1.0), px(dash_h as f32)),
            },
            color,
        ));
        y += 8.0;
    }
}

fn paint_dashed_horizontal_line(window: &mut Window, y: f64, x0: f64, x1: f64, color: Hsla) {
    let mut x = x0;
    for _ in 0..MAX_GUIDE_DASHES {
        if x >= x1 {
            break;
        }
        let dash_w = (x1 - x).min(4.0);
        window.paint_quad(fill(
            Bounds {
                origin: point(px(x as f32), px((y - 0.5) as f32)),
                size: size(px(dash_w as f32), px(1.0)),
            },
            color,
        ));
        x += 8.0;
    }
}

fn paint_ruler_drag_readout_pill(
    window: &mut Window,
    cx: &mut App,
    clip_bounds: Bounds<Pixels>,
    desired_origin: (f64, f64),
    readout: &SharedString,
    tokens: DocumentSurfaceTokens,
) {
    if readout.is_empty() {
        return;
    }
    let text_font = window.text_style().font();
    let text_color = cx.theme().foreground;
    let runs = [TextRun {
        len: readout.len(),
        font: text_font,
        color: text_color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }];
    let shaped = window
        .text_system()
        .shape_line(readout.clone(), px(10.0), &runs, None);
    let pill_w = (f64::from(f32::from(shaped.width)) + 10.0).max(28.0);
    let pill_h = 16.0;
    let clip_x0 = f64::from(f32::from(clip_bounds.origin.x));
    let clip_y0 = f64::from(f32::from(clip_bounds.origin.y));
    let clip_x1 = clip_x0 + f64::from(f32::from(clip_bounds.size.width));
    let clip_y1 = clip_y0 + f64::from(f32::from(clip_bounds.size.height));
    let px_x = safe_clamp_f64(
        desired_origin.0,
        clip_x0 + 2.0,
        clip_x1 - pill_w - 2.0,
        clip_x0 + 2.0,
    );
    let px_y = safe_clamp_f64(
        desired_origin.1,
        clip_y0 + 2.0,
        clip_y1 - pill_h - 2.0,
        clip_y0 + 2.0,
    );
    let pill_bounds = Bounds {
        origin: point(px(px_x as f32), px(px_y as f32)),
        size: size(px(pill_w as f32), px(pill_h as f32)),
    };
    window.paint_quad(PaintQuad {
        bounds: pill_bounds,
        corner_radii: Corners::all(px(3.0)),
        background: tokens.ruler_bg.into(),
        border_widths: Edges::all(px(1.0)),
        border_color: tokens.active_page_border,
        border_style: BorderStyle::Solid,
    });
    let _ = shaped.paint(
        point(px((px_x + 5.0) as f32), px((px_y + 2.0) as f32)),
        px(12.0),
        TextAlign::Left,
        None,
        window,
        cx,
    );
}

const fn rgba8_to_u24(color: rocx_paint_ir::Rgba8) -> u32 {
    ((color.r as u32) << 16) | ((color.g as u32) << 8) | (color.b as u32)
}

fn drawing_overlay_band_mask(
    geometry: &DocumentViewportGeometry,
    bounds: Bounds<Pixels>,
    viewport_clip: Bounds<Pixels>,
    page_index: usize,
) -> Option<Bounds<Pixels>> {
    if !geometry.is_hide_whitespace_active() {
        return None;
    }
    let page = geometry.page_screen_rect(page_index)?;
    let page_band = page_bounds_in_window(bounds, page);
    let vertical_band = Bounds {
        origin: point(viewport_clip.origin.x, page_band.origin.y),
        size: size(viewport_clip.size.width, page_band.size.height),
    };
    Some(vertical_band.intersect(&viewport_clip))
}

fn paint_crop_dimmed_margins(
    uncropped: Bounds<Pixels>,
    cropped: Bounds<Pixels>,
    window: &mut Window,
) {
    let mut dim = gpui_kit::black();
    dim.a = 0.28;
    let ux0 = f32::from(uncropped.origin.x);
    let uy0 = f32::from(uncropped.origin.y);
    let ux1 = ux0 + f32::from(uncropped.size.width);
    let uy1 = uy0 + f32::from(uncropped.size.height);
    let cx0 = f32::from(cropped.origin.x).clamp(ux0, ux1);
    let cy0 = f32::from(cropped.origin.y).clamp(uy0, uy1);
    let cx1 = (f32::from(cropped.origin.x) + f32::from(cropped.size.width)).clamp(cx0, ux1);
    let cy1 = (f32::from(cropped.origin.y) + f32::from(cropped.size.height)).clamp(cy0, uy1);

    let strips = [
        (ux0, uy0, ux1 - ux0, cy0 - uy0),
        (ux0, cy1, ux1 - ux0, uy1 - cy1),
        (ux0, cy0, cx0 - ux0, cy1 - cy0),
        (cx1, cy0, ux1 - cx1, cy1 - cy0),
    ];
    for (x, y, w, h) in strips {
        if w > 0.5 && h > 0.5 {
            window.paint_quad(fill(
                Bounds {
                    origin: point(px(x), px(y)),
                    size: size(px(w), px(h)),
                },
                dim,
            ));
        }
    }
    let mut frame_border: Hsla = rgb(0x6B7280).into();
    frame_border.a = 0.7;
    window.paint_quad(PaintQuad {
        bounds: uncropped,
        corner_radii: Corners::default(),
        background: gpui_kit::transparent_black().into(),
        border_widths: Edges::all(px(1.0)),
        border_color: frame_border,
        border_style: BorderStyle::Solid,
    });
}

fn crop_bracket_bars(kind: DrawingHandleKind, cx: f32, cy: f32) -> [(f32, f32, f32, f32); 2] {
    let t = 3.0_f32;
    let half_t = t * 0.5;
    let arm = 11.0_f32;
    let mid_arm = 7.0_f32;
    let stem = 4.5_f32;
    match kind {
        DrawingHandleKind::CropTopLeft => [
            (cx - half_t, cy - half_t, arm, t),
            (cx - half_t, cy - half_t, t, arm),
        ],
        DrawingHandleKind::CropTopRight => [
            (cx - arm + half_t, cy - half_t, arm, t),
            (cx - half_t, cy - half_t, t, arm),
        ],
        DrawingHandleKind::CropBottomLeft => [
            (cx - half_t, cy - half_t, arm, t),
            (cx - half_t, cy - arm + half_t, t, arm),
        ],
        DrawingHandleKind::CropBottomRight => [
            (cx - arm + half_t, cy - half_t, arm, t),
            (cx - half_t, cy - arm + half_t, t, arm),
        ],
        DrawingHandleKind::CropTop => [
            (cx - mid_arm, cy - half_t, mid_arm * 2.0, t),
            (cx - half_t, cy - half_t, t, stem),
        ],
        DrawingHandleKind::CropBottom => [
            (cx - mid_arm, cy - half_t, mid_arm * 2.0, t),
            (cx - half_t, cy + half_t - stem, t, stem),
        ],
        DrawingHandleKind::CropLeft => [
            (cx - half_t, cy - mid_arm, t, mid_arm * 2.0),
            (cx - half_t, cy - half_t, stem, t),
        ],
        DrawingHandleKind::CropRight => [
            (cx - half_t, cy - mid_arm, t, mid_arm * 2.0),
            (cx + half_t - stem, cy - half_t, stem, t),
        ],
        _ => [(cx, cy, 0.0, 0.0), (cx, cy, 0.0, 0.0)],
    }
}

fn paint_crop_bracket_handle(
    kind: DrawingHandleKind,
    cx_px: Pixels,
    cy_px: Pixels,
    window: &mut Window,
) {
    let bars = crop_bracket_bars(kind, f32::from(cx_px), f32::from(cy_px));
    let mut halo = gpui_kit::white();
    halo.a = 0.85;
    let bracket: Hsla = rgb(0x111827).into();
    for (x, y, w, h) in bars {
        if w > 0.0 && h > 0.0 {
            window.paint_quad(fill(
                Bounds {
                    origin: point(px(x - 1.0), px(y - 1.0)),
                    size: size(px(w + 2.0), px(h + 2.0)),
                },
                halo,
            ));
        }
    }
    for (x, y, w, h) in bars {
        if w > 0.0 && h > 0.0 {
            window.paint_quad(fill(
                Bounds {
                    origin: point(px(x), px(y)),
                    size: size(px(w), px(h)),
                },
                bracket,
            ));
        }
    }
}

fn paint_crop_mode_overlay(
    frame: &CanvasRenderFrame,
    drawing: (usize, kurbo::Rect, kurbo::Rect, bool),
    box_bounds: Bounds<Pixels>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let (page_idx, initial_rect, active_rect, is_floating) = drawing;
    let uncropped_rect = expanded_uncropped_drawing_rect(initial_rect, frame.selected_drawing_crop);
    if let Some(uncropped_bounds) =
        page_rect_to_window_bounds(&frame.geometry, bounds, page_idx, uncropped_rect)
    {
        paint_crop_dimmed_margins(uncropped_bounds, box_bounds, window);
    }
    window.paint_quad(PaintQuad {
        bounds: box_bounds,
        corner_radii: Corners::default(),
        background: gpui_kit::transparent_black().into(),
        border_widths: Edges::all(px(1.0)),
        border_color: frame.tokens.drawing_outline,
        border_style: BorderStyle::Solid,
    });
    let Some(page) = frame.geometry.page_screen_rect(page_idx) else {
        return;
    };
    for (kind, (hx_pt, hy_pt)) in
        drawing_handle_positions_for_mode(active_rect, is_floating, frame.geometry.zoom, true)
    {
        let cx_px = bounds.origin.x + px((page.screen_x_px + hx_pt * frame.geometry.zoom) as f32);
        let cy_px = bounds.origin.y
            + px((page.screen_y_px + (hy_pt - page.visible_y_min_pt) * frame.geometry.zoom) as f32);
        paint_crop_bracket_handle(kind, cx_px, cy_px, window);
    }
}

fn paint_drawing_overlay_quads(
    frame: &CanvasRenderFrame,
    drawing: (usize, kurbo::Rect, bool),
    box_bounds: Bounds<Pixels>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let (page_idx, active_rect, is_floating) = drawing;
    window.paint_quad(PaintQuad {
        bounds: box_bounds,
        corner_radii: Corners::default(),
        background: gpui_kit::transparent_black().into(),
        border_widths: Edges::all(px(1.5)),
        border_color: frame.tokens.drawing_outline,
        border_style: BorderStyle::Solid,
    });
    for (kind, (hx_pt, hy_pt)) in frame.visible_drawing_handles(active_rect, is_floating) {
        if let Some(page) = frame.geometry.page_screen_rect(page_idx) {
            let cx_px =
                bounds.origin.x + px((page.screen_x_px + hx_pt * frame.geometry.zoom) as f32);
            let cy_px = bounds.origin.y
                + px(
                    (page.screen_y_px + (hy_pt - page.visible_y_min_pt) * frame.geometry.zoom)
                        as f32,
                );
            let size_px = if matches!(kind, DrawingHandleKind::Anchor) {
                px(9.0)
            } else {
                px(7.0)
            };
            let half = size_px * 0.5;
            let handle_bounds = Bounds {
                origin: point(cx_px - half, cy_px - half),
                size: size(size_px, size_px),
            };
            let bg = if matches!(kind, DrawingHandleKind::Rotate | DrawingHandleKind::Anchor) {
                frame.tokens.drawing_outline
            } else {
                frame.tokens.drawing_handle_fill
            };
            window.paint_quad(PaintQuad {
                bounds: handle_bounds,
                corner_radii: Corners::default(),
                background: bg.into(),
                border_widths: Edges::all(px(1.0)),
                border_color: frame.tokens.drawing_outline,
                border_style: BorderStyle::Solid,
            });
        }
    }
}

fn paint_drawing_overlay(
    frame: &CanvasRenderFrame,
    drag_preview: Option<(usize, kurbo::Rect)>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let Some((_, page_idx, rect, is_floating)) = frame.selected_drawing else {
        return;
    };
    let active_rect = match drag_preview {
        Some((p_idx, preview_r)) if p_idx == page_idx => preview_r,
        _ => rect,
    };
    let Some(box_bounds) =
        page_rect_to_window_bounds(&frame.geometry, bounds, page_idx, active_rect)
    else {
        return;
    };
    let viewport_clip = window.content_mask().bounds;
    let hide_ws_mask = if frame.geometry.is_hide_whitespace_active() {
        let Some(clipped) =
            drawing_overlay_band_mask(&frame.geometry, bounds, viewport_clip, page_idx)
        else {
            return;
        };
        if clipped.is_empty() {
            return;
        }
        Some(ContentMask { bounds: clipped })
    } else {
        None
    };
    window.with_content_mask(hide_ws_mask, |window| {
        if frame.image_crop_mode && !frame.selected_drawing_is_shape {
            paint_crop_mode_overlay(
                frame,
                (page_idx, rect, active_rect, is_floating),
                box_bounds,
                bounds,
                window,
            );
        } else {
            paint_drawing_overlay_quads(
                frame,
                (page_idx, active_rect, is_floating),
                box_bounds,
                bounds,
                window,
            );
        }
    });
}

fn compute_book_spine_seams(geometry: &DocumentViewportGeometry) -> Vec<kurbo::Rect> {
    if is_continuous_view_mode(geometry.view_mode)
        || geometry.config.spread_mode != PageSpreadMode::BookView
        || geometry.pages.len() < 2
    {
        return Vec::new();
    }
    let mut seams = Vec::new();
    for pair in geometry.pages.windows(2) {
        if (pair[0].screen_y_px - pair[1].screen_y_px).abs() >= 1.0 {
            continue;
        }
        let (left, right) = if pair[0].is_book_left && pair[1].is_book_right {
            (&pair[0], &pair[1])
        } else if pair[1].is_book_left && pair[0].is_book_right {
            (&pair[1], &pair[0])
        } else {
            continue;
        };
        let seam_x0 = left.screen_x_px + left.screen_width_px;
        let seam_x1 = right.screen_x_px;
        if seam_x1 > seam_x0 {
            let top = left.screen_y_px.min(right.screen_y_px);
            let bottom = (left.screen_y_px + left.screen_height_px)
                .max(right.screen_y_px + right.screen_height_px);
            seams.push(kurbo::Rect::new(seam_x0, top, seam_x1, bottom));
        }
    }
    seams
}

fn compute_hide_whitespace_hairlines(geometry: &DocumentViewportGeometry) -> Vec<kurbo::Rect> {
    if !geometry.is_hide_whitespace_active() || geometry.pages.len() < 2 {
        return Vec::new();
    }
    geometry
        .pages
        .windows(2)
        .map(|pair| {
            let top_page = &pair[0];
            let bot_page = &pair[1];
            let x0 = top_page.screen_x_px.min(bot_page.screen_x_px);
            let x1 = (top_page.screen_x_px + top_page.screen_width_px)
                .max(bot_page.screen_x_px + bot_page.screen_width_px);
            let seam_y = top_page.screen_y_px + top_page.screen_height_px;
            kurbo::Rect::new(x0, seam_y - 1.0, x1, seam_y + 1.0)
        })
        .collect()
}

fn paint_book_spine_seams(
    frame: &CanvasRenderFrame,
    bounds: Bounds<Pixels>,
    viewport_clip: Bounds<Pixels>,
    window: &mut Window,
) {
    if is_continuous_view_mode(frame.geometry.view_mode)
        || frame.geometry.config.spread_mode != PageSpreadMode::BookView
    {
        return;
    }
    let fold_shade = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.0,
        a: 0.08,
    };
    for page in &frame.geometry.pages {
        if !page.is_book_left && !page.is_book_right {
            continue;
        }
        let sheet = page_bounds_in_window(bounds, page);
        if sheet.intersect(&viewport_clip).is_empty() {
            continue;
        }
        let fold_w = px(4.0).min(sheet.size.width);
        let fold_x = if page.is_book_left {
            sheet.origin.x + sheet.size.width - fold_w
        } else {
            sheet.origin.x
        };
        let fold_bounds = Bounds {
            origin: point(fold_x, sheet.origin.y),
            size: size(fold_w, sheet.size.height),
        };
        window.paint_quad(fill(fold_bounds, fold_shade));
    }
    for seam in compute_book_spine_seams(&frame.geometry) {
        let seam_bounds = Bounds {
            origin: point(
                bounds.origin.x + px(seam.x0 as f32),
                bounds.origin.y + px(seam.y0 as f32),
            ),
            size: size(
                px((seam.width()).max(1.0) as f32),
                px((seam.height()).max(1.0) as f32),
            ),
        };
        if !seam_bounds.intersect(&viewport_clip).is_empty() {
            window.paint_quad(fill(seam_bounds, frame.tokens.ruler_border));
        }
    }
}

fn paint_hide_whitespace_hairlines(
    frame: &CanvasRenderFrame,
    bounds: Bounds<Pixels>,
    viewport_clip: Bounds<Pixels>,
    window: &mut Window,
) {
    let hairline_color = frame.tokens.ruler_border;
    for line in compute_hide_whitespace_hairlines(&frame.geometry) {
        let line_bounds = Bounds {
            origin: point(
                bounds.origin.x + px(line.x0 as f32),
                bounds.origin.y + px(line.y0 as f32),
            ),
            size: size(px(line.width().max(1.0) as f32), px(2.0)),
        };
        if !line_bounds.intersect(&viewport_clip).is_empty() {
            window.paint_quad(fill(line_bounds, hairline_color));
        }
    }
}

fn hf_pill_intersects_visible_band(page: &PageViewportRect, pill: &HeaderFooterPill) -> bool {
    !(pill.pill_rect_pt.y1 < page.visible_y_min_pt || pill.pill_rect_pt.y0 > page.visible_y_max_pt)
}

pub(crate) fn visible_header_footer_pills_for_page<'a>(
    frame: &'a CanvasRenderFrame,
    page: &PageViewportRect,
    overlay: &'a HeaderFooterCanvasOverlay,
    hovered_hf_target: Option<(usize, HeaderFooterKind)>,
) -> Vec<&'a HeaderFooterPill> {
    if frame.geometry.view_mode != DocumentViewMode::PrintLayout {
        return Vec::new();
    }
    let page_active_or_hovered = overlay.in_header_footer
        && (overlay.page_index == frame.active_page_index
            || hovered_hf_target.is_some_and(|(p, _)| p == overlay.page_index));
    let show_header = page_active_or_hovered
        || hovered_hf_target == Some((overlay.page_index, HeaderFooterKind::Header));
    let show_footer = page_active_or_hovered
        || hovered_hf_target == Some((overlay.page_index, HeaderFooterKind::Footer));
    let mut out = Vec::new();
    if show_header
        && let Some(ref pill) = overlay.header_pill
        && hf_pill_intersects_visible_band(page, pill)
    {
        out.push(pill);
    }
    if show_footer
        && let Some(ref pill) = overlay.footer_pill
        && hf_pill_intersects_visible_band(page, pill)
    {
        out.push(pill);
    }
    out
}

fn paint_hf_dashed_divider(
    frame: &CanvasRenderFrame,
    bounds: Bounds<Pixels>,
    page_index: usize,
    y_pt: f64,
    x0_pt: f64,
    x1_pt: f64,
    window: &mut Window,
) {
    let Some(page) = frame.geometry.page_screen_rect(page_index) else {
        return;
    };
    if y_pt < page.visible_y_min_pt || y_pt > page.visible_y_max_pt || x1_pt <= x0_pt {
        return;
    }
    let z = frame.geometry.zoom.max(0.1);
    let y_px = bounds.origin.y + px((page.screen_y_px + (y_pt - page.visible_y_min_pt) * z) as f32);
    let start_x = bounds.origin.x + px((page.screen_x_px + x0_pt * z) as f32);
    let end_x = bounds.origin.x + px((page.screen_x_px + x1_pt * z) as f32);
    let color = Hsla {
        a: 0.55,
        ..frame.tokens.drawing_outline
    };
    let mut cur_x = start_x;
    for _ in 0..320 {
        if cur_x >= end_x {
            break;
        }
        let dash_w = px(5.0).min(end_x - cur_x);
        window.paint_quad(fill(
            Bounds {
                origin: point(cur_x, y_px),
                size: size(dash_w, px(1.0)),
            },
            color,
        ));
        cur_x += px(9.0);
    }
}

/// Computes the full-width non-header/footer body band (`[0..page_width_pt, y0..y1]`) to grey out
/// when editing headers or footers, keeping both header and footer regions at normal visibility.
#[must_use]
pub(crate) fn compute_hf_dim_body_rect_pt(
    page_width_pt: f64,
    content_rect_pt: kurbo::Rect,
    in_header_footer: bool,
) -> Option<kurbo::Rect> {
    if !in_header_footer || page_width_pt <= 0.0 || content_rect_pt.y1 <= content_rect_pt.y0 {
        return None;
    }
    Some(kurbo::Rect::new(
        0.0,
        content_rect_pt.y0,
        page_width_pt,
        content_rect_pt.y1,
    ))
}

fn paint_hf_dim_rect(
    frame: &CanvasRenderFrame,
    bounds: Bounds<Pixels>,
    page_index: usize,
    rect_pt: kurbo::Rect,
    window: &mut Window,
) {
    let Some(page) = frame.geometry.page_screen_rect(page_index) else {
        return;
    };
    let Some(clipped) = clip_rect_to_visible_band(page, rect_pt) else {
        return;
    };
    let Some(quad_bounds) =
        page_rect_to_window_bounds(&frame.geometry, bounds, page_index, clipped)
    else {
        return;
    };
    window.paint_quad(fill(quad_bounds, frame.tokens.hf_inactive_dim));
}

fn paint_header_footer_dim_veils(
    frame: &CanvasRenderFrame,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    if frame.geometry.view_mode != DocumentViewMode::PrintLayout {
        return;
    }
    for overlay in &frame.header_footer_overlays {
        let Some(page) = frame.geometry.page_screen_rect(overlay.page_index) else {
            continue;
        };
        if let Some(dim_rect) = compute_hf_dim_body_rect_pt(
            page.width_pt,
            overlay.content_rect_pt,
            overlay.in_header_footer,
        ) {
            paint_hf_dim_rect(frame, bounds, overlay.page_index, dim_rect, window);
        }
    }
}

fn paint_header_footer_dividers(
    frame: &CanvasRenderFrame,
    hovered_hf_target: Option<(usize, HeaderFooterKind)>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    if frame.geometry.view_mode != DocumentViewMode::PrintLayout {
        return;
    }
    for overlay in &frame.header_footer_overlays {
        let show_hdr = (overlay.in_header_footer
            && (overlay.page_index == frame.active_page_index
                || hovered_hf_target.is_some_and(|(p, _)| p == overlay.page_index)))
            || hovered_hf_target == Some((overlay.page_index, HeaderFooterKind::Header));
        let show_ftr = (overlay.in_header_footer
            && (overlay.page_index == frame.active_page_index
                || hovered_hf_target.is_some_and(|(p, _)| p == overlay.page_index)))
            || hovered_hf_target == Some((overlay.page_index, HeaderFooterKind::Footer));

        if show_hdr && let Some(ref hdr) = overlay.header_pill {
            paint_hf_dashed_divider(
                frame,
                bounds,
                overlay.page_index,
                hdr.divider_y_pt,
                overlay.content_rect_pt.x0,
                overlay.content_rect_pt.x1,
                window,
            );
        }
        if show_ftr && let Some(ref ftr) = overlay.footer_pill {
            paint_hf_dashed_divider(
                frame,
                bounds,
                overlay.page_index,
                ftr.divider_y_pt,
                overlay.content_rect_pt.x0,
                overlay.content_rect_pt.x1,
                window,
            );
        }
    }
}

fn paint_canvas_page_borders(
    frame: &CanvasRenderFrame,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let viewport_clip = window.content_mask().bounds;
    if !is_continuous_view_mode(frame.geometry.view_mode) {
        for page in &frame.geometry.pages {
            let sheet = page_bounds_in_window(bounds, page);
            if sheet.intersect(&viewport_clip).is_empty() {
                continue;
            }
            let border_color = if page.page_index == frame.active_page_index {
                frame.tokens.active_page_border
            } else {
                frame.tokens.page_border
            };
            window.paint_quad(PaintQuad {
                bounds: sheet,
                corner_radii: Corners::default(),
                background: gpui_kit::transparent_black().into(),
                border_widths: Edges::all(px(1.0)),
                border_color,
                border_style: BorderStyle::Solid,
            });
        }
        paint_book_spine_seams(frame, bounds, viewport_clip, window);
        paint_hide_whitespace_hairlines(frame, bounds, viewport_clip, window);
    }
}

fn page_bounds_in_window(bounds: Bounds<Pixels>, page: &PageViewportRect) -> Bounds<Pixels> {
    Bounds {
        origin: point(
            bounds.origin.x + px(page.screen_x_px as f32),
            bounds.origin.y + px(page.screen_y_px as f32),
        ),
        size: size(
            px(page.screen_width_px as f32),
            px(page.screen_height_px as f32),
        ),
    }
}

fn page_rect_to_window_bounds(
    geometry: &DocumentViewportGeometry,
    bounds: Bounds<Pixels>,
    page_index: usize,
    rect_pt: kurbo::Rect,
) -> Option<Bounds<Pixels>> {
    let page = geometry.page_screen_rect(page_index)?;
    let z = geometry.zoom;
    Some(Bounds {
        origin: point(
            bounds.origin.x + px((page.screen_x_px + rect_pt.x0 * z) as f32),
            bounds.origin.y
                + px((page.screen_y_px + (rect_pt.y0 - page.visible_y_min_pt) * z) as f32),
        ),
        size: size(
            px((rect_pt.width() * z).max(1.0) as f32),
            px((rect_pt.height() * z).max(1.0) as f32),
        ),
    })
}

const fn ruler_tab_cycler_element_id(pane: SplitPaneFocus) -> &'static str {
    match pane {
        SplitPaneFocus::Top => "ruler-tab-alignment-cycler",
        SplitPaneFocus::Bottom => "ruler-tab-alignment-cycler-bottom",
    }
}

const fn horizontal_ruler_element_id(pane: SplitPaneFocus) -> &'static str {
    match pane {
        SplitPaneFocus::Top => "horizontal-ruler",
        SplitPaneFocus::Bottom => "horizontal-ruler-bottom",
    }
}

const fn vertical_ruler_element_id(pane: SplitPaneFocus) -> &'static str {
    match pane {
        SplitPaneFocus::Top => "vertical-ruler",
        SplitPaneFocus::Bottom => "vertical-ruler-bottom",
    }
}

/// Resolves the active page index for a pane's rulers based on its scroll viewport and caret page.
#[must_use]
pub(crate) fn resolve_pane_ruler_page_index(
    geometry: &DocumentViewportGeometry,
    scroll_y_px: f64,
    viewport_h_px: f64,
    caret_page_index: usize,
) -> usize {
    if geometry.pages.is_empty() {
        return 0;
    }
    let view_top = if scroll_y_px.is_finite() {
        (-scroll_y_px).max(0.0)
    } else {
        0.0
    };
    let view_h = if viewport_h_px.is_finite() && viewport_h_px > 1.0 {
        viewport_h_px
    } else {
        1.0
    };
    let view_bottom = view_top + view_h;

    if let Some(caret_rect) = geometry.page_screen_rect(caret_page_index) {
        let caret_top = caret_rect.screen_y_px;
        let caret_bottom = caret_top + caret_rect.screen_height_px;
        if caret_bottom > view_top && caret_top < view_bottom {
            return caret_page_index;
        }
    }

    let mut best_overlap = 0.0_f64;
    let mut best_overlap_page = None;
    let mut nearest_dist = f64::INFINITY;
    let mut nearest_page = geometry.pages[0].page_index;
    for page in &geometry.pages {
        let page_top = page.screen_y_px;
        let page_bottom = page_top + page.screen_height_px;
        let overlap = (page_bottom.min(view_bottom) - page_top.max(view_top)).max(0.0);
        if overlap > best_overlap {
            best_overlap = overlap;
            best_overlap_page = Some(page.page_index);
        }
        let dist = if view_top < page_top {
            page_top - view_top
        } else if view_top > page_bottom {
            view_top - page_bottom
        } else {
            0.0
        };
        if dist < nearest_dist {
            nearest_dist = dist;
            nearest_page = page.page_index;
        }
    }
    best_overlap_page.unwrap_or(nearest_page)
}

/// Renders toggleable horizontal/vertical rulers and centered scrollable multi-page GPUI canvas.
pub fn render_document_workspace(
    props: DocumentWorkspaceProps,
    scroll_handle: &gpui_kit::ScrollHandle,
    cx: &mut Context<AppWorkspaceView>,
) -> impl IntoElement {
    let tokens = props.tokens;
    let total_w = props.geometry.total_width_px.max(1.0) as f32;
    let total_h = props.geometry.total_height_px.max(1.0) as f32;
    let content_w = total_w + SCROLLBAR_THICKNESS_PX as f32;
    let content_h = total_h + SCROLLBAR_THICKNESS_PX as f32;
    let scroll_offset = scroll_handle.offset();
    let scroll_x = f64::from(f32::from(scroll_offset.x));
    let scroll_y = f64::from(f32::from(scroll_offset.y));

    let pane = props.pane;
    let is_bottom = pane.is_secondary();
    let active_rect = props
        .geometry
        .page_screen_rect(props.active_page_index)
        .or_else(|| props.geometry.pages.first())
        .copied();
    let show_ruler = props.show_ruler && props.ruler.is_some() && active_rect.is_some();

    let help_reg = props.help_registry.clone();
    let canvas_label: SharedString = catalog(props.locale)
        .translate("a11y.landmarkCanvas")
        .into();
    let ruler_label: SharedString = catalog(props.locale).translate("view.ruler").into();
    let scroll_area = div()
        .id(if is_bottom {
            "doc-scroll-viewport-bottom"
        } else {
            "doc-scroll-viewport"
        })
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_scroll()
        .track_scroll(scroll_handle)
        .bg(tokens.workspace_bg)
        .child(
            div()
                .w(px(content_w))
                .h(px(content_h))
                .child(div().w(px(total_w)).h(px(total_h)).child(props.canvas_view)),
        );

    // Scrollbars must sit on a non-scrolling container, or the overflow_scroll element
    // offsets them with its content.
    let viewport = v_flex()
        .id(if is_bottom {
            "doc-scroll-frame-bottom"
        } else {
            "doc-scroll-frame"
        })
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .on_scroll(cx.listener(|view, event: &ScrollEvent, window, cx| {
            if !(event.modifiers.control || event.modifiers.platform) {
                return;
            }
            cx.stop_propagation();
            window.prevent_default();
            let delta_y = scroll_delta_y(event.delta);
            if delta_y.is_finite() && delta_y != 0.0 {
                let next_zoom = compute_wheel_zoom(view.state.session.zoom(), delta_y);
                view.activate_chrome_slot("view.zoom", Some(json!(next_zoom)), window, cx);
            }
        }))
        .child(scroll_area)
        .child(
            div().absolute().inset_0().child(
                Scrollbar::new(scroll_handle)
                    .id(if is_bottom {
                        "doc-canvas-scrollbar-bottom"
                    } else {
                        "doc-canvas-scrollbar"
                    })
                    .axis(ScrollbarAxis::Both)
                    .mode(ScrollbarMode::Always)
                    .viewport_from_layout(),
            ),
        )
        .when_some(help_reg.clone(), |el, reg| {
            let lbl = canvas_label.clone();
            el.child(
                canvas(
                    move |bounds, _, _| {
                        reg.record(
                            bounds,
                            HelpTarget::Workspace(WorkspaceHelpRegion::DocumentCanvas),
                            HELP_PRIORITY_REGION,
                            lbl.clone(),
                        );
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
        });

    if !show_ruler {
        return v_flex().flex_1().min_w_0().min_h_0().child(viewport);
    }

    let (Some(ruler), Some(page_rect)) = (props.ruler, active_rect) else {
        return v_flex().flex_1().min_w_0().min_h_0().child(viewport);
    };
    let zoom = props.geometry.zoom;

    let top_row = h_flex()
        .relative()
        .flex_row_dir(cx)
        .flex_none()
        .h(px(RULER_THICKNESS_PX as f32))
        .w_full()
        .bg(tokens.ruler_bg)
        .border_b_1()
        .border_color(tokens.ruler_border)
        .child(render_tab_alignment_cycler_button(
            pane,
            props.active_tab_alignment,
            props.locale,
            props.read_only,
            tokens,
            cx,
        ))
        .child(render_horizontal_ruler(
            HorizontalRulerArgs {
                pane,
                ruler: ruler.clone(),
                page_rect,
                scroll_x,
                scroll_y,
                zoom,
                drag_state: props.drag_state,
                horizontal_ruler_bounds: props.horizontal_ruler_bounds,
                tokens,
            },
            cx,
        ))
        .when_some(help_reg.clone(), |el, reg| {
            let lbl = ruler_label.clone();
            el.child(
                canvas(
                    move |bounds, _, _| {
                        reg.record(
                            bounds,
                            HelpTarget::Workspace(WorkspaceHelpRegion::Rulers),
                            HELP_PRIORITY_CONTAINER,
                            lbl.clone(),
                        );
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
        });

    // h_flex centers on the cross axis; the scroll viewport must stretch to the
    // available height so it stays bounded and never overflows the ruler or chrome.
    let v_ruler_wrapped = div()
        .relative()
        .flex_none()
        .h_full()
        .child(render_vertical_ruler(
            VerticalRulerArgs {
                pane,
                ruler,
                page_rect,
                scroll_y,
                zoom,
                drag_state: props.drag_state,
                vertical_ruler_bounds: props.vertical_ruler_bounds,
                tokens,
            },
            cx,
        ))
        .when_some(help_reg, |el, reg| {
            let lbl = ruler_label.clone();
            el.child(
                canvas(
                    move |bounds, _, _| {
                        reg.record(
                            bounds,
                            HelpTarget::Workspace(WorkspaceHelpRegion::Rulers),
                            HELP_PRIORITY_CONTAINER,
                            lbl.clone(),
                        );
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
        });

    let body_row = h_flex()
        .flex_row_dir(cx)
        .flex_1()
        .min_h_0()
        .min_w_0()
        .w_full()
        .items_stretch()
        .child(v_ruler_wrapped)
        .child(viewport);

    v_flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .child(top_row)
        .child(body_row)
}

fn render_tab_alignment_cycler_button(
    pane: SplitPaneFocus,
    active_alignment: RulerTabAlignment,
    locale: Locale,
    read_only: bool,
    tokens: DocumentSurfaceTokens,
    cx: &mut Context<AppWorkspaceView>,
) -> impl IntoElement {
    let tooltip = ruler_tab_alignment_tooltip(catalog(locale), active_alignment);
    let stop_align = ruler_tab_alignment_to_stop(active_alignment);
    let glyph_color = if read_only {
        tokens.ruler_tick
    } else {
        tokens.ruler_marker
    };

    Button::new(ruler_tab_cycler_element_id(pane))
        .ghost()
        .flex_none()
        .w(px(RULER_THICKNESS_PX as f32))
        .h(px(RULER_THICKNESS_PX as f32))
        .p_0()
        .rounded_none()
        .border_e(px(1.0), cx)
        .border_color(tokens.ruler_border)
        .disabled(read_only)
        .tooltip(tooltip)
        .on_click(cx.listener(move |view, _, _window, cx| {
            view.state.chrome.active_split_pane = pane;
            view.cycle_ruler_tab_alignment(cx);
        }))
        .child(
            canvas(
                |_bounds, _window, _cx| (),
                move |bounds, (), window, _cx| {
                    let cx_px = f64::from(f32::from(bounds.origin.x))
                        + f64::from(f32::from(bounds.size.width)) * 0.5;
                    let cy_px = f64::from(f32::from(bounds.origin.y))
                        + f64::from(f32::from(bounds.size.height)) * 0.5;
                    paint_tab_marker(window, cx_px, cy_px - 3.5, stop_align, glyph_color);
                },
            )
            .size_full(),
        )
}

fn paint_page_sheet(
    window: &mut Window,
    sheet: Bounds<Pixels>,
    with_shadow: bool,
    tokens: DocumentSurfaceTokens,
) {
    if with_shadow {
        let shadow_bounds = Bounds {
            origin: point(sheet.origin.x + px(2.0), sheet.origin.y + px(3.0)),
            size: size(sheet.size.width + px(2.0), sheet.size.height + px(2.0)),
        };
        window.paint_quad(fill(shadow_bounds, tokens.page_shadow));
    }
    window.paint_quad(fill(sheet, tokens.paper_bg));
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

fn render_horizontal_ruler(
    args: HorizontalRulerArgs,
    cx: &mut Context<AppWorkspaceView>,
) -> impl IntoElement {
    let pane = args.pane;
    let page_screen_left = args.page_rect.screen_x_px + args.scroll_x;
    let page_screen_top =
        args.page_rect.screen_y_px + args.scroll_y - args.page_rect.visible_y_min_pt * args.zoom;
    let zoom = args.zoom;
    let down_ruler = args.ruler.clone();
    let right_ruler = args.ruler.clone();
    let paint_ruler = args.ruler;
    let down_bounds = Rc::clone(&args.horizontal_ruler_bounds);
    let right_bounds = Rc::clone(&args.horizontal_ruler_bounds);
    let prepaint_bounds = args.horizontal_ruler_bounds;
    let drag_state = args.drag_state;
    let tokens = args.tokens;
    let w_menu = cx.entity().downgrade();

    div()
        .id(horizontal_ruler_element_id(pane))
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                view.state.chrome.active_split_pane = pane;
                let recorded = down_bounds.get();
                let (origin_x, origin_y) = if f32::from(recorded.size.width) > 1.0 {
                    (recorded.origin.x, recorded.origin.y)
                } else {
                    let sb = if pane.is_secondary() {
                        view.split_scroll_handle.bounds()
                    } else {
                        view.scroll_handle.bounds()
                    };
                    (sb.origin.x, sb.origin.y - px(RULER_THICKNESS_PX as f32))
                };
                let local_x = f64::from(f32::from(event.position.x - origin_x));
                let local_y = f64::from(f32::from(event.position.y - origin_y));
                let raw_x_pt = (local_x - page_screen_left) / zoom;
                let grid_spacing =
                    f64::from(view.state.session.grid_config().sanitized().grid_spacing_pt);
                let snap = view.state.session.snap_to_grid();
                if event.click_count >= 2 {
                    if is_ruler_read_only(&view.state.session) {
                        return;
                    }
                    let action = down_ruler.resolve_double_click_action(
                        raw_x_pt,
                        local_y,
                        zoom,
                        grid_spacing,
                        snap,
                        event.modifiers.alt,
                    );
                    open_horizontal_ruler_action(view, action, window, cx);
                    return;
                }
                if is_ruler_read_only(&view.state.session) {
                    return;
                }
                if let Some(handle) = down_ruler.hit_test_horizontal_handle(raw_x_pt, local_y, zoom)
                {
                    let x_pt = down_ruler.snap_pointer_x_for_handle(
                        handle,
                        raw_x_pt,
                        grid_spacing,
                        snap,
                        event.modifiers.alt,
                    );
                    view.ruler_drag = Some(RulerDragState {
                        handle,
                        pane,
                        current_offset_pt: down_ruler.drag_offset_for_pointer(handle, x_pt),
                        current_page_pos_pt: down_ruler.drag_page_pos_for_pointer(handle, x_pt),
                        page_screen_left_px: page_screen_left,
                        page_screen_top_px: page_screen_top,
                        start_window_x_px: f64::from(f32::from(event.position.x)),
                        start_window_y_px: f64::from(f32::from(event.position.y)),
                        delta_y_px: 0.0,
                        zoom,
                    });
                    cx.notify();
                    return;
                }
                let x_pt = down_ruler.snap_pointer_x_for_grid(
                    raw_x_pt,
                    grid_spacing,
                    snap,
                    event.modifiers.alt,
                );
                if let Some(payload) = down_ruler.tab_command_for_ruler_click(x_pt) {
                    let mut cb = NoopChromeCallbacks;
                    let _ = HostChromeRouter::activate_slot(
                        &mut view.state,
                        "format.tabs",
                        Some(payload),
                        &mut cb,
                    );
                    view.invalidate_document_caches();
                    cx.notify();
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |view, event: &MouseDownEvent, _window, _cx| {
                view.state.chrome.active_split_pane = pane;
                let recorded = right_bounds.get();
                let (origin_x, origin_y) = if f32::from(recorded.size.width) > 1.0 {
                    (recorded.origin.x, recorded.origin.y)
                } else {
                    let sb = if pane.is_secondary() {
                        view.split_scroll_handle.bounds()
                    } else {
                        view.scroll_handle.bounds()
                    };
                    (sb.origin.x, sb.origin.y - px(RULER_THICKNESS_PX as f32))
                };
                let local_x = f64::from(f32::from(event.position.x - origin_x));
                let local_y = f64::from(f32::from(event.position.y - origin_y));
                let raw_x_pt = (local_x - page_screen_left) / zoom;
                let tab_stop_index =
                    match right_ruler.hit_test_horizontal_handle(raw_x_pt, local_y, zoom) {
                        Some(RulerDragHandle::TabStop { index }) => Some(index),
                        _ => None,
                    };
                let tab_position_pt = if let Some(idx) = tab_stop_index {
                    right_ruler.tab_stops.get(idx).map(|s| s.position_pt)
                } else {
                    let printable_end = right_ruler.page_width_pt - right_ruler.right_margin_pt;
                    (raw_x_pt >= right_ruler.left_margin_pt && raw_x_pt <= printable_end).then(
                        || {
                            (raw_x_pt - right_ruler.left_margin_pt)
                                .clamp(0.0, (printable_end - right_ruler.left_margin_pt).max(0.0))
                        },
                    )
                };
                view.ruler_context_menu = Some(HorizontalRulerContextMenuState {
                    ruler: right_ruler.clone(),
                    tab_stop_index,
                    tab_position_pt,
                });
            }),
        )
        .context_menu(move |menu, _window, cx| {
            build_horizontal_ruler_context_menu(menu, &w_menu, cx)
        })
        .child(
            canvas(
                move |bounds, _window, _cx| {
                    prepaint_bounds.set(bounds);
                },
                move |bounds, (), window, cx| {
                    let spec = HorizontalRulerPaintSpec {
                        ruler: &paint_ruler,
                        page_screen_left,
                        zoom,
                        drag_state,
                        tokens,
                    };
                    paint_horizontal_ruler_contents(window, cx, bounds, &spec);
                },
            )
            .size_full(),
        )
}

fn open_horizontal_ruler_action(
    view: &mut AppWorkspaceView,
    action: HorizontalRulerDoubleClickAction,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    match action {
        HorizontalRulerDoubleClickAction::OpenParagraphIndents => {
            view.dialog_host.pending_paragraph_tab =
                Some(super::dialogs::formatting_dialogs::ParagraphDialogTab::IndentsAndSpacing);
            view.state.chrome.active_dialog = crate::state::ActiveDialog::Paragraph;
        }
        HorizontalRulerDoubleClickAction::OpenPageSetup => {
            view.state.chrome.active_dialog = crate::state::ActiveDialog::PageSetup;
        }
        HorizontalRulerDoubleClickAction::OpenTabsAt { position_pt } => {
            view.dialog_host.pending_paragraph_tab =
                Some(super::dialogs::formatting_dialogs::ParagraphDialogTab::Tabs);
            view.dialog_host.pending_tab_stop_pt = Some(position_pt);
            view.state.chrome.active_dialog = crate::state::ActiveDialog::Paragraph;
        }
    }
    view.sync_active_dialog_to_window(window, cx);
    cx.notify();
}

fn build_horizontal_ruler_context_menu(
    mut menu: PopupMenu,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> PopupMenu {
    let Some(ws_entity) = weak.upgrade() else {
        return menu;
    };
    let ws_ref = ws_entity.read(cx);
    let cat = rocx_i18n::catalog(ws_ref.state.session.locale());
    let read_only = is_ruler_read_only(&ws_ref.state.session);
    let ctx_state = ws_ref.ruler_context_menu.clone();
    if let Some(ref st) = ctx_state
        && let Some(idx) = st.tab_stop_index
        && let Some(payload) = st.ruler.clear_tab_stop_command(idx)
    {
        let w_clear = weak.clone();
        menu = menu.item(
            PopupMenuItem::new(cat.translate("ruler.clearTabStop"))
                .disabled(read_only)
                .on_click(move |_, _, app| {
                    let _ = w_clear.update(app, |view, cx| {
                        let mut cb = NoopChromeCallbacks;
                        let _ = HostChromeRouter::activate_slot(
                            &mut view.state,
                            "format.tabs",
                            Some(payload.clone()),
                            &mut cb,
                        );
                        view.invalidate_document_caches();
                        cx.notify();
                    });
                }),
        );
    }
    let clicked_tab_pt = ctx_state.and_then(|s| s.tab_position_pt);
    let w_tabs = weak.clone();
    menu = menu.item(
        PopupMenuItem::new(crate::chrome_router::ensure_menu_ellipsis(
            cat.translate("dialogs.tabs.title"),
        ))
        .on_click(move |_, window, app| {
            let _ = w_tabs.update(app, |view, cx| {
                let action = HorizontalRulerDoubleClickAction::OpenTabsAt {
                    position_pt: clicked_tab_pt.unwrap_or(36.0),
                };
                open_horizontal_ruler_action(view, action, window, cx);
            });
        }),
    );
    let w_para = weak.clone();
    menu = menu.item(
        PopupMenuItem::new(crate::chrome_router::ensure_menu_ellipsis(
            cat.translate("dialogs.paragraph.title"),
        ))
        .on_click(move |_, window, app| {
            let _ = w_para.update(app, |view, cx| {
                open_horizontal_ruler_action(
                    view,
                    HorizontalRulerDoubleClickAction::OpenParagraphIndents,
                    window,
                    cx,
                );
            });
        }),
    );
    let w_page = weak.clone();
    menu.item(
        PopupMenuItem::new(crate::chrome_router::ensure_menu_ellipsis(
            cat.translate("dialogs.pageSetup.title"),
        ))
        .on_click(move |_, window, app| {
            let _ = w_page.update(app, |view, cx| {
                open_horizontal_ruler_action(
                    view,
                    HorizontalRulerDoubleClickAction::OpenPageSetup,
                    window,
                    cx,
                );
            });
        }),
    )
}

struct HorizontalRulerPaintSpec<'a> {
    ruler: &'a RulerState,
    page_screen_left: f64,
    zoom: f64,
    drag_state: Option<RulerDragState>,
    tokens: DocumentSurfaceTokens,
}

fn paint_horizontal_ruler_contents(
    window: &mut Window,
    cx: &mut App,
    bounds: Bounds<Pixels>,
    spec: &HorizontalRulerPaintSpec<'_>,
) {
    let ruler = spec.ruler;
    let zoom = spec.zoom;
    let tokens = spec.tokens;
    let origin_x = f64::from(f32::from(bounds.origin.x));
    let origin_y = f64::from(f32::from(bounds.origin.y));
    let ruler_h = f64::from(f32::from(bounds.size.height));
    let page_x0 = origin_x + spec.page_screen_left;
    let page_x1 = page_x0 + ruler.page_width_pt * zoom;
    let (eff_left_pt, eff_right_edge_pt) = match spec.drag_state {
        Some(drag) if drag.handle == RulerDragHandle::LeftMargin => (
            drag.current_page_pos_pt,
            ruler.page_width_pt - ruler.right_margin_pt,
        ),
        Some(drag) if drag.handle == RulerDragHandle::RightMargin => {
            (ruler.left_margin_pt, drag.current_page_pos_pt)
        }
        _ => (
            ruler.left_margin_pt,
            ruler.page_width_pt - ruler.right_margin_pt,
        ),
    };
    let content_x0 = page_x0 + eff_left_pt * zoom;
    let content_x1 = page_x0 + eff_right_edge_pt * zoom;

    if content_x0 > page_x0 {
        window.paint_quad(fill(
            Bounds {
                origin: point(px(page_x0 as f32), px(origin_y as f32)),
                size: size(px((content_x0 - page_x0) as f32), px(ruler_h as f32)),
            },
            tokens.ruler_margin_bg,
        ));
    }
    if page_x1 > content_x1 {
        window.paint_quad(fill(
            Bounds {
                origin: point(px(content_x1 as f32), px(origin_y as f32)),
                size: size(px((page_x1 - content_x1) as f32), px(ruler_h as f32)),
            },
            tokens.ruler_margin_bg,
        ));
    }
    paint_horizontal_ruler_column_gaps(
        window,
        bounds,
        ruler,
        page_x0,
        zoom,
        spec.drag_state,
        tokens,
    );
    paint_horizontal_ruler_ticks(
        window,
        cx,
        bounds,
        spec,
        page_x0,
        page_x0 + ruler.left_margin_pt * zoom,
    );
    paint_horizontal_ruler_table_handles(
        window,
        bounds,
        ruler,
        page_x0,
        zoom,
        spec.drag_state,
        tokens,
    );
    paint_horizontal_ruler_markers(
        window,
        bounds,
        ruler,
        page_x0,
        zoom,
        spec.drag_state,
        tokens,
    );
}

fn paint_horizontal_ruler_column_gaps(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    ruler: &RulerState,
    page_x0: f64,
    zoom: f64,
    drag_state: Option<RulerDragState>,
    tokens: DocumentSurfaceTokens,
) {
    let Some(info) = ruler.columns.as_ref() else {
        return;
    };
    if info.cols.len() < 2 {
        return;
    }
    let origin_y = f64::from(f32::from(bounds.origin.y));
    let ruler_h = f64::from(f32::from(bounds.size.height));
    for (idx, pair) in info.cols.windows(2).enumerate() {
        let raw_gap_w = (pair[1].x0_pt - pair[0].x1_pt).max(0.0);
        let (gap_x0_pt, gap_x1_pt) = match drag_state {
            Some(drag) if drag.handle == RulerDragHandle::ColumnBoundary { col_index: idx } => (
                drag.current_page_pos_pt - raw_gap_w * 0.5,
                drag.current_page_pos_pt + raw_gap_w * 0.5,
            ),
            _ => (pair[0].x1_pt, pair[1].x0_pt),
        };
        let gx0 = page_x0 + gap_x0_pt * zoom;
        let gx1 = page_x0 + gap_x1_pt * zoom;
        let gw = (gx1 - gx0).max(2.0);
        window.paint_quad(fill(
            Bounds {
                origin: point(px(gx0 as f32), px(origin_y as f32)),
                size: size(px(gw as f32), px(ruler_h as f32)),
            },
            tokens.ruler_margin_bg,
        ));
        for edge_x in [gx0, gx0 + gw] {
            window.paint_quad(fill(
                Bounds {
                    origin: point(px(edge_x as f32), px((origin_y + 3.0) as f32)),
                    size: size(px(1.0), px((ruler_h - 6.0).max(2.0) as f32)),
                },
                tokens.ruler_border,
            ));
        }
    }
}

fn paint_horizontal_ruler_table_handles(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    ruler: &RulerState,
    page_x0: f64,
    zoom: f64,
    drag_state: Option<RulerDragState>,
    tokens: DocumentSurfaceTokens,
) {
    let Some(tbl) = ruler.table_columns.as_ref() else {
        return;
    };
    let origin_y = f64::from(f32::from(bounds.origin.y));
    let ruler_h = f64::from(f32::from(bounds.size.height));
    let mut x_pt = tbl.left_pt;
    for (col_index, &w) in tbl.col_widths_pt.iter().enumerate() {
        x_pt += w;
        let draw_pt = match drag_state {
            Some(drag)
                if drag.handle
                    == RulerDragHandle::TableColumnBoundary {
                        table_id: tbl.table_id,
                        col_index,
                    } =>
            {
                drag.current_page_pos_pt
            }
            _ => x_pt,
        };
        let hx = page_x0 + draw_pt * zoom;
        let box_bounds = Bounds {
            origin: point(
                px((hx - 3.5) as f32),
                px((origin_y + (ruler_h - 9.0) * 0.5) as f32),
            ),
            size: size(px(7.0), px(9.0)),
        };
        window.paint_quad(PaintQuad {
            bounds: box_bounds,
            corner_radii: Corners::default(),
            background: tokens.ruler_bg.into(),
            border_widths: Edges::all(px(1.0)),
            border_color: tokens.ruler_marker,
            border_style: BorderStyle::Solid,
        });
        window.paint_quad(fill(
            Bounds {
                origin: point(
                    px((hx - 0.5) as f32),
                    px((origin_y + (ruler_h - 5.0) * 0.5) as f32),
                ),
                size: size(px(1.0), px(5.0)),
            },
            tokens.ruler_marker,
        ));
    }
}

fn paint_horizontal_ruler_ticks(
    window: &mut Window,
    cx: &mut App,
    bounds: Bounds<Pixels>,
    spec: &HorizontalRulerPaintSpec<'_>,
    page_x0: f64,
    content_x0: f64,
) {
    let ruler = spec.ruler;
    let zoom = spec.zoom;
    let tokens = spec.tokens;
    let origin_y = f64::from(f32::from(bounds.origin.y));
    let ruler_h = f64::from(f32::from(bounds.size.height));
    let unit_pt = ruler.unit.points_per_major_unit();
    let sub_divs = ruler.unit.subdivisions_per_major_unit();
    let sub_pt = unit_pt / f64::from(sub_divs);
    let min_sub = (-((ruler.left_margin_pt / sub_pt).floor() as i32)).min(0);
    let max_sub = (((ruler.page_width_pt - ruler.left_margin_pt) / sub_pt).ceil() as i32).max(1);
    let text_font = window.text_style().font();

    for idx in min_sub..=max_sub {
        let tick_x = content_x0 + f64::from(idx) * sub_pt * zoom;
        if tick_x < page_x0 || tick_x > page_x0 + ruler.page_width_pt * zoom {
            continue;
        }
        let is_major = idx.rem_euclid(sub_divs as i32) == 0;
        let is_half = !is_major && idx.rem_euclid((sub_divs / 2) as i32) == 0;
        let tick_h = if is_major {
            9.0
        } else if is_half {
            6.0
        } else {
            3.5
        };
        window.paint_quad(fill(
            Bounds {
                origin: point(px(tick_x as f32), px((origin_y + ruler_h - tick_h) as f32)),
                size: size(px(1.0), px(tick_h as f32)),
            },
            tokens.ruler_tick,
        ));
        if is_major && idx != 0 {
            let label_num = (idx / (sub_divs as i32)).abs();
            let text = SharedString::from(label_num.to_string());
            let runs = [TextRun {
                len: text.len(),
                font: text_font.clone(),
                color: tokens.ruler_tick,
                background_color: None,
                underline: None,
                strikethrough: None,
            }];
            let shaped = window.text_system().shape_line(text, px(9.5), &runs, None);
            let _ = shaped.paint(
                point(px((tick_x + 2.0) as f32), px((origin_y + 1.5) as f32)),
                px(11.0),
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    }
}

fn paint_horizontal_ruler_markers(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    ruler: &RulerState,
    page_x0: f64,
    zoom: f64,
    drag_state: Option<RulerDragState>,
    tokens: DocumentSurfaceTokens,
) {
    let origin_y = f64::from(f32::from(bounds.origin.y));
    let ruler_h = f64::from(f32::from(bounds.size.height));
    let mut first_line_x = page_x0 + ruler.first_line_marker_pt() * zoom;
    let mut left_x = page_x0 + ruler.left_indent_marker_pt() * zoom;
    let mut right_x = page_x0 + ruler.right_indent_marker_pt() * zoom;

    if let Some(drag) = drag_state {
        match drag.handle {
            RulerDragHandle::FirstLineIndent => {
                first_line_x = page_x0 + drag.current_page_pos_pt * zoom;
            }
            RulerDragHandle::LeftIndent => {
                left_x = page_x0 + drag.current_page_pos_pt * zoom;
            }
            RulerDragHandle::RightIndent => {
                right_x = page_x0 + drag.current_page_pos_pt * zoom;
            }
            _ => {}
        }
    }

    paint_triangle_marker(
        window,
        first_line_x,
        origin_y + 2.0,
        true,
        tokens.ruler_marker,
    );
    paint_triangle_marker(
        window,
        left_x,
        origin_y + ruler_h - 8.0,
        false,
        tokens.ruler_marker,
    );
    paint_triangle_marker(
        window,
        right_x,
        origin_y + ruler_h - 8.0,
        false,
        tokens.ruler_marker,
    );

    for (idx, stop) in ruler.tab_stops.iter().enumerate() {
        if stop.alignment == TabStopAlignment::Clear {
            continue;
        }
        let tx = match drag_state {
            Some(drag) if drag.handle == RulerDragHandle::TabStop { index: idx } => {
                if drag.is_pull_off_delete() {
                    continue;
                }
                page_x0 + drag.current_page_pos_pt * zoom
            }
            _ => page_x0 + (ruler.left_margin_pt + stop.position_pt) * zoom,
        };
        paint_tab_marker(
            window,
            tx,
            origin_y + ruler_h - 9.0,
            stop.alignment,
            tokens.ruler_marker,
        );
    }
}

fn paint_triangle_marker(
    window: &mut Window,
    center_x: f64,
    top_y: f64,
    points_down: bool,
    color: gpui_kit::Hsla,
) {
    let mut builder = PathBuilder::fill();
    let half_w = 4.5_f32;
    let h = 6.0_f32;
    let cx = center_x as f32;
    let ty = top_y as f32;
    if points_down {
        builder.move_to(point(px(cx - half_w), px(ty)));
        builder.line_to(point(px(cx + half_w), px(ty)));
        builder.line_to(point(px(cx), px(ty + h)));
    } else {
        builder.move_to(point(px(cx), px(ty)));
        builder.line_to(point(px(cx + half_w), px(ty + h)));
        builder.line_to(point(px(cx - half_w), px(ty + h)));
    }
    builder.close();
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

fn paint_tab_marker(
    window: &mut Window,
    x: f64,
    top_y: f64,
    alignment: TabStopAlignment,
    color: gpui_kit::Hsla,
) {
    let stem = Bounds {
        origin: point(px((x - 0.75) as f32), px(top_y as f32)),
        size: size(px(1.5), px(7.0)),
    };
    window.paint_quad(fill(stem, color));
    if alignment == TabStopAlignment::Bar {
        return;
    }
    let foot_x = match alignment {
        TabStopAlignment::Right => x - 5.0,
        TabStopAlignment::Center | TabStopAlignment::Decimal | TabStopAlignment::Num => x - 3.0,
        TabStopAlignment::Left | TabStopAlignment::Bar | TabStopAlignment::Clear => x - 0.75,
    };
    let foot_w = match alignment {
        TabStopAlignment::Center | TabStopAlignment::Decimal | TabStopAlignment::Num => 6.0,
        TabStopAlignment::Left | TabStopAlignment::Right | TabStopAlignment::Clear => 5.0,
        TabStopAlignment::Bar => 1.5,
    };
    window.paint_quad(fill(
        Bounds {
            origin: point(px(foot_x as f32), px((top_y + 5.5) as f32)),
            size: size(px(foot_w as f32), px(1.5)),
        },
        color,
    ));
    if alignment == TabStopAlignment::Decimal {
        window.paint_quad(fill(
            Bounds {
                origin: point(px((x + 2.0) as f32), px((top_y + 2.0) as f32)),
                size: size(px(2.0), px(2.0)),
            },
            color,
        ));
    }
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

fn render_vertical_ruler(
    args: VerticalRulerArgs,
    cx: &mut Context<AppWorkspaceView>,
) -> impl IntoElement {
    let pane = args.pane;
    let zoom = args.zoom;
    let scroll_y = args.scroll_y;
    let page_rect = args.page_rect;
    let page_screen_top = page_rect.screen_y_px + scroll_y - page_rect.visible_y_min_pt * zoom;
    let down_ruler = args.ruler.clone();
    let paint_ruler = args.ruler;
    let down_bounds = Rc::clone(&args.vertical_ruler_bounds);
    let prepaint_bounds = args.vertical_ruler_bounds;
    let drag_state = args.drag_state;
    let tokens = args.tokens;

    div()
        .id(vertical_ruler_element_id(pane))
        .flex_none()
        .w(px(RULER_THICKNESS_PX as f32))
        .h_full()
        .overflow_hidden()
        .bg(tokens.ruler_bg)
        .border_e(px(1.0), cx)
        .border_color(tokens.ruler_border)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |view, event: &MouseDownEvent, _window, cx| {
                view.state.chrome.active_split_pane = pane;
                if is_ruler_read_only(&view.state.session) {
                    return;
                }
                let recorded = down_bounds.get();
                let origin_y = if f32::from(recorded.size.height) > 1.0 {
                    recorded.origin.y
                } else if pane.is_secondary() {
                    view.split_scroll_handle.bounds().origin.y
                } else {
                    view.scroll_handle.bounds().origin.y
                };
                let local_y = f64::from(f32::from(event.position.y - origin_y));
                let raw_y_pt = (local_y - page_screen_top) / zoom;
                let Some(handle) = down_ruler.hit_test_vertical_handle(raw_y_pt, zoom) else {
                    return;
                };
                let grid_spacing =
                    f64::from(view.state.session.grid_config().sanitized().grid_spacing_pt);
                let y_pt = down_ruler.snap_pointer_y_for_handle(
                    handle,
                    raw_y_pt,
                    grid_spacing,
                    view.state.session.snap_to_grid(),
                    event.modifiers.alt,
                );
                view.ruler_drag = Some(RulerDragState {
                    handle,
                    pane,
                    current_offset_pt: down_ruler.drag_offset_for_vertical_pointer(handle, y_pt),
                    current_page_pos_pt: down_ruler
                        .drag_page_pos_for_vertical_pointer(handle, y_pt),
                    page_screen_left_px: 0.0,
                    page_screen_top_px: page_screen_top,
                    start_window_x_px: f64::from(f32::from(event.position.x)),
                    start_window_y_px: f64::from(f32::from(event.position.y)),
                    delta_y_px: 0.0,
                    zoom,
                });
                cx.notify();
            }),
        )
        .child(
            canvas(
                move |bounds, _window, _cx| {
                    prepaint_bounds.set(bounds);
                },
                move |bounds, (), window, cx| {
                    let spec = VerticalRulerPaintSpec {
                        ruler: &paint_ruler,
                        page_rect,
                        scroll_y,
                        zoom,
                        drag_state,
                        tokens,
                    };
                    paint_vertical_ruler_contents(window, cx, bounds, &spec);
                },
            )
            .size_full(),
        )
}

fn paint_vertical_ruler_contents(
    window: &mut Window,
    cx: &mut App,
    bounds: Bounds<Pixels>,
    spec: &VerticalRulerPaintSpec<'_>,
) {
    let ruler = spec.ruler;
    let zoom = spec.zoom;
    let tokens = spec.tokens;
    let is_rtl = LayoutDirection::global(cx).is_rtl();
    let origin_x = f64::from(f32::from(bounds.origin.x));
    let origin_y = f64::from(f32::from(bounds.origin.y));
    let ruler_w = f64::from(f32::from(bounds.size.width));
    let visible_y0 = origin_y + spec.page_rect.screen_y_px + spec.scroll_y;
    let visible_y1 = visible_y0 + spec.page_rect.screen_height_px;
    let page_y0 = visible_y0 - spec.page_rect.visible_y_min_pt * zoom;

    let (eff_top_pt, eff_bot_edge_pt) = match spec.drag_state {
        Some(drag) if drag.handle == RulerDragHandle::TopMargin => (
            drag.current_page_pos_pt,
            ruler.page_height_pt - ruler.bottom_margin_pt,
        ),
        Some(drag) if drag.handle == RulerDragHandle::BottomMargin => {
            (ruler.top_margin_pt, drag.current_page_pos_pt)
        }
        _ => (
            ruler.top_margin_pt,
            ruler.page_height_pt - ruler.bottom_margin_pt,
        ),
    };
    let content_y0 = safe_clamp_f64(
        page_y0 + eff_top_pt * zoom,
        visible_y0,
        visible_y1,
        visible_y0,
    );
    let content_y1 = safe_clamp_f64(
        page_y0 + eff_bot_edge_pt * zoom,
        visible_y0,
        visible_y1,
        visible_y1,
    );

    if content_y0 > visible_y0 {
        window.paint_quad(fill(
            Bounds {
                origin: point(px(origin_x as f32), px(visible_y0 as f32)),
                size: size(px(ruler_w as f32), px((content_y0 - visible_y0) as f32)),
            },
            tokens.ruler_margin_bg,
        ));
    }
    if visible_y1 > content_y1 {
        window.paint_quad(fill(
            Bounds {
                origin: point(px(origin_x as f32), px(content_y1 as f32)),
                size: size(px(ruler_w as f32), px((visible_y1 - content_y1) as f32)),
            },
            tokens.ruler_margin_bg,
        ));
    }

    paint_vertical_ruler_ticks(
        window,
        cx,
        bounds,
        spec,
        is_rtl,
        (visible_y0, visible_y1, page_y0),
    );
    paint_vertical_ruler_table_handles(
        window,
        bounds,
        ruler,
        (page_y0, visible_y0, visible_y1),
        zoom,
        spec.drag_state,
        tokens,
    );
}

fn paint_vertical_ruler_ticks(
    window: &mut Window,
    cx: &mut App,
    bounds: Bounds<Pixels>,
    spec: &VerticalRulerPaintSpec<'_>,
    is_rtl: bool,
    y_span: (f64, f64, f64),
) {
    let (visible_y0, visible_y1, page_y0) = y_span;
    let ruler = spec.ruler;
    let zoom = spec.zoom;
    let tokens = spec.tokens;
    let origin_x = f64::from(f32::from(bounds.origin.x));
    let ruler_w = f64::from(f32::from(bounds.size.width));
    let unit_pt = ruler.unit.points_per_major_unit();
    let sub_divs = ruler.unit.subdivisions_per_major_unit();
    let sub_pt = unit_pt / f64::from(sub_divs);
    let min_sub = (-((ruler.top_margin_pt / sub_pt).floor() as i32)).min(0);
    let max_sub = (((ruler.page_height_pt - ruler.top_margin_pt) / sub_pt).ceil() as i32).max(1);
    let text_font = window.text_style().font();
    let raw_content_y0 = page_y0 + ruler.top_margin_pt * zoom;

    for idx in min_sub..=max_sub {
        let tick_y = raw_content_y0 + f64::from(idx) * sub_pt * zoom;
        if tick_y < visible_y0 || tick_y > visible_y1 {
            continue;
        }
        let is_major = idx.rem_euclid(sub_divs as i32) == 0;
        let is_half = !is_major && idx.rem_euclid((sub_divs / 2) as i32) == 0;
        let tick_w = if is_major {
            9.0
        } else if is_half {
            6.0
        } else {
            3.5
        };
        let tick_x = if is_rtl {
            origin_x
        } else {
            origin_x + ruler_w - tick_w
        };
        window.paint_quad(fill(
            Bounds {
                origin: point(px(tick_x as f32), px(tick_y as f32)),
                size: size(px(tick_w as f32), px(1.0)),
            },
            tokens.ruler_tick,
        ));
        if is_major && idx != 0 {
            let label = SharedString::from((idx / (sub_divs as i32)).abs().to_string());
            let runs = [TextRun {
                len: label.len(),
                font: text_font.clone(),
                color: tokens.ruler_tick,
                background_color: None,
                underline: None,
                strikethrough: None,
            }];
            let shaped = window.text_system().shape_line(label, px(9.0), &runs, None);
            let label_x = if is_rtl {
                origin_x + 11.0
            } else {
                origin_x + 2.0
            };
            let _ = shaped.paint(
                point(px(label_x as f32), px((tick_y + 1.0) as f32)),
                px(10.0),
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    }
}

fn paint_vertical_ruler_table_handles(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    ruler: &RulerState,
    y_span: (f64, f64, f64),
    zoom: f64,
    drag_state: Option<RulerDragState>,
    tokens: DocumentSurfaceTokens,
) {
    if ruler.table_rows.is_empty() {
        return;
    }
    let (page_y0, visible_y0, visible_y1) = y_span;
    let origin_x = f64::from(f32::from(bounds.origin.x));
    let ruler_w = f64::from(f32::from(bounds.size.width));
    for row in &ruler.table_rows {
        let bottom_pt = match drag_state {
            Some(drag)
                if drag.handle == RulerDragHandle::TableRowBoundary { row_id: row.row_id } =>
            {
                drag.current_page_pos_pt
            }
            _ => row.bottom_pt,
        };
        let ry = page_y0 + bottom_pt * zoom;
        if ry < visible_y0 || ry > visible_y1 {
            continue;
        }
        window.paint_quad(PaintQuad {
            bounds: Bounds {
                origin: point(px((origin_x + 3.0) as f32), px((ry - 2.0) as f32)),
                size: size(px((ruler_w - 6.0).max(4.0) as f32), px(4.0)),
            },
            corner_radii: Corners::default(),
            background: tokens.ruler_bg.into(),
            border_widths: Edges::all(px(1.0)),
            border_color: tokens.ruler_marker,
            border_style: BorderStyle::Solid,
        });
    }
}

/// Resolves queued [`rocx_contracts::RedactionMark`] entries against `layout` into
/// `(page_index, rect_pt, style)` tuples suitable for [`rocx_paint_ir::painter::PaintOptions`].
#[must_use]
pub(crate) fn resolve_redaction_preview_rects(
    layout: &DocumentLayout,
    pkg: &rocx_store::OoxmlPackage,
    marks: &[rocx_contracts::RedactionMark],
) -> Vec<(usize, kurbo::Rect, rocx_contracts::RedactionStyle)> {
    rocx_commands::resolve_redaction_rects_for_layout(layout, pkg.main_part_id(), marks)
}

#[cfg(test)]
mod tests;
