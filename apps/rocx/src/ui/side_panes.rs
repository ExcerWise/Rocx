#![forbid(unsafe_code)]

//! Simultaneous resizable and detachable Left + Right workspace side-pane architecture (`L7`).
//!
//! Manages independent `Left` and `Right` docks, a draggable/resizable floating detached pane
//! overlay with [`DetachedWindowBounds`], RTL dock mirroring, right-click dock context menus,
//! and minimum-canvas width clamping (`>= 240 px`).

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, CursorStyle, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Window, canvas, div, px,
};
use rocx_contracts::{NodeId, PaneDockSide};
use rocx_i18n::{Catalog, catalog};
use serde::{Deserialize, Serialize};

use crate::state::ActivePanel;
use crate::ui::help::{HELP_PRIORITY_REGION, HelpTarget};
use crate::ui::image_pane::render_image_settings_pane_body;
use crate::ui::review_panes::{render_comments_pane_body, render_reviewing_pane_body};
use crate::ui::ribbon::{
    SidePaneLogicalDividerEdge, SidePaneProps, render_navigation_pane_body,
    render_style_inspector_pane_body, render_styles_pane_body,
};
use crate::ui::slot_widgets::{CustomUiDispatcher, lucide_15_icon};
use crate::ui::table_pane::render_table_settings_pane_body;
use crate::ui::version_pane::render_version_history_pane_body;

/// Vertical scrollbar track thickness in logical pixels (matches `Scrollbar::width()`).
pub const SIDE_PANE_SCROLLBAR_GUTTER_PX: f32 = 16.0;
/// Minimum allowed width in logical pixels for a docked or detached side pane (includes scrollbar gutter).
pub const MIN_PANE_WIDTH_PX: f32 = 200.0 + SIDE_PANE_SCROLLBAR_GUTTER_PX;
/// Maximum allowed width in logical pixels for a docked or detached side pane (includes scrollbar gutter).
pub const MAX_PANE_WIDTH_PX: f32 = 520.0 + SIDE_PANE_SCROLLBAR_GUTTER_PX;
/// Default width in logical pixels for newly opened side panes (includes scrollbar gutter).
pub const DEFAULT_PANE_WIDTH_PX: f32 = 280.0 + SIDE_PANE_SCROLLBAR_GUTTER_PX;
/// Minimum canvas width in logical pixels preserved between open docks.
pub const MIN_CANVAS_WIDTH_PX: f32 = 240.0;
/// Interactive drag-resize splitter thickness in logical pixels.
pub const DOCK_SPLITTER_WIDTH_PX: f32 = 4.0;
/// Default floating detached window width in logical pixels (includes scrollbar gutter).
pub const DEFAULT_DETACHED_WIDTH_PX: f32 = 300.0 + SIDE_PANE_SCROLLBAR_GUTTER_PX;

/// Returns total physical right padding in logical pixels keeping scrollable side-pane controls clear of the overlay scrollbar.
#[must_use]
pub fn side_pane_scroll_padding_right_px(base_pad_px: f32) -> f32 {
    if !base_pad_px.is_finite() {
        return SIDE_PANE_SCROLLBAR_GUTTER_PX;
    }
    base_pad_px.max(0.0) + SIDE_PANE_SCROLLBAR_GUTTER_PX
}
/// Default floating detached window height in logical pixels.
pub const DEFAULT_DETACHED_HEIGHT_PX: f32 = 460.0;
/// Minimum floating detached window height in logical pixels.
pub const MIN_DETACHED_HEIGHT_PX: f32 = 220.0;
/// Maximum floating detached window height in logical pixels.
pub const MAX_DETACHED_HEIGHT_PX: f32 = 1200.0;

const DETACHED_EDGE_MARGIN_PX: f32 = 8.0;
const DETACHED_DEFAULT_OFFSET_PX: f32 = 24.0;
const DETACHED_RESIZE_HANDLE_PX: f32 = 14.0;

/// Position and dimensions (logical px) of a floating detached side-pane window.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DetachedWindowBounds {
    pub x_px: f32,
    pub y_px: f32,
    pub width_px: f32,
    pub height_px: f32,
}

impl Default for DetachedWindowBounds {
    fn default() -> Self {
        Self {
            x_px: DETACHED_DEFAULT_OFFSET_PX,
            y_px: DETACHED_DEFAULT_OFFSET_PX,
            width_px: DEFAULT_DETACHED_WIDTH_PX,
            height_px: DEFAULT_DETACHED_HEIGHT_PX,
        }
    }
}

impl DetachedWindowBounds {
    /// Constructs bounded floating window coordinates and dimensions.
    #[must_use]
    pub fn new(x_px: f32, y_px: f32, width_px: f32, height_px: f32) -> Self {
        Self {
            x_px,
            y_px,
            width_px,
            height_px,
        }
        .sanitized()
    }

    /// Normalizes non-finite values and clamps width/height within safe desktop bounds.
    #[must_use]
    pub fn sanitized(self) -> Self {
        let width_px = finite_or(self.width_px, DEFAULT_DETACHED_WIDTH_PX)
            .clamp(MIN_PANE_WIDTH_PX, MAX_PANE_WIDTH_PX);
        let height_px = finite_or(self.height_px, DEFAULT_DETACHED_HEIGHT_PX)
            .clamp(MIN_DETACHED_HEIGHT_PX, MAX_DETACHED_HEIGHT_PX);
        let x_px = finite_or(self.x_px, DETACHED_DEFAULT_OFFSET_PX).max(0.0);
        let y_px = finite_or(self.y_px, DETACHED_DEFAULT_OFFSET_PX).max(0.0);
        Self {
            x_px,
            y_px,
            width_px,
            height_px,
        }
    }

    /// Clamps origin and dimensions so the entire floating pane stays inside `viewport_size`.
    #[must_use]
    pub fn clamp_to_viewport(self, viewport_size: (f32, f32)) -> Self {
        let clean = self.sanitized();
        let vp_w = finite_or(viewport_size.0, 1200.0);
        let vp_h = finite_or(viewport_size.1, 800.0);
        if vp_w <= 0.0 || vp_h <= 0.0 {
            return clean;
        }
        let margin = DETACHED_EDGE_MARGIN_PX;
        let max_w = (vp_w - margin * 2.0).max(160.0);
        let max_h = (vp_h - margin * 2.0).max(160.0);
        let min_w = MIN_PANE_WIDTH_PX.min(max_w);
        let min_h = MIN_DETACHED_HEIGHT_PX.min(max_h);
        let width_px = clean.width_px.clamp(min_w, MAX_PANE_WIDTH_PX.min(max_w));
        let height_px = clean
            .height_px
            .clamp(min_h, MAX_DETACHED_HEIGHT_PX.min(max_h));
        let max_x = (vp_w - width_px - margin).max(0.0);
        let max_y = (vp_h - height_px - margin).max(0.0);
        let min_x = margin.min(max_x);
        let min_y = margin.min(max_y);
        Self {
            x_px: clean.x_px.clamp(min_x, max_x),
            y_px: clean.y_px.clamp(min_y, max_y),
            width_px,
            height_px,
        }
    }
}

/// Active floating detached pane state and its remembered origin dock side.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DetachedPaneState {
    pub panel: ActivePanel,
    pub bounds: DetachedWindowBounds,
    pub previous_dock: PaneDockSide,
}

impl Default for DetachedPaneState {
    fn default() -> Self {
        Self {
            panel: ActivePanel::None,
            bounds: DetachedWindowBounds::default(),
            previous_dock: PaneDockSide::Right,
        }
    }
}

impl DetachedPaneState {
    /// Builds a detached pane state from explicit origin `(x, y)` and size `(w, h)`.
    #[must_use]
    pub fn from_origin_and_size(
        panel: ActivePanel,
        origin_px: (f32, f32),
        width_px: f32,
        height_px: f32,
        previous_dock: PaneDockSide,
    ) -> Self {
        Self {
            panel,
            bounds: DetachedWindowBounds::new(origin_px.0, origin_px.1, width_px, height_px),
            previous_dock,
        }
    }

    /// Returns `(x_px, y_px)` origin of the detached pane.
    #[must_use]
    pub const fn origin_px(&self) -> (f32, f32) {
        (self.bounds.x_px, self.bounds.y_px)
    }

    /// Returns the detached pane width in logical pixels.
    #[must_use]
    pub const fn width_px(&self) -> f32 {
        self.bounds.width_px
    }

    /// Returns the detached pane height in logical pixels.
    #[must_use]
    pub const fn height_px(&self) -> f32 {
        self.bounds.height_px
    }

    /// Clamps the floating bounds inside `viewport_size`.
    pub fn clamp_to_viewport(&mut self, viewport_size: (f32, f32)) {
        self.bounds = self.bounds.clamp_to_viewport(viewport_size);
    }

    /// Translates the floating pane by `delta_px`, clamped inside `viewport_size`.
    pub fn drag_by(&mut self, delta_px: (f32, f32), viewport_size: (f32, f32)) {
        let dx = finite_or(delta_px.0, 0.0);
        let dy = finite_or(delta_px.1, 0.0);
        self.bounds.x_px += dx;
        self.bounds.y_px += dy;
        self.clamp_to_viewport(viewport_size);
    }

    /// Resizes the floating pane to `(width_px, height_px)`, clamped inside `viewport_size`.
    pub fn resize_to(&mut self, width_px: f32, height_px: f32, viewport_size: (f32, f32)) {
        self.bounds.width_px = finite_or(width_px, self.bounds.width_px);
        self.bounds.height_px = finite_or(height_px, self.bounds.height_px);
        self.clamp_to_viewport(viewport_size);
    }
}

/// Logical placement of an open side pane inside the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneLocation {
    Docked(PaneDockSide),
    Detached,
}

/// Dual-dock side-pane layout holding simultaneous `Left` + `Right` docks and one optional
/// floating detached pane.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaneDockLayout {
    pub left: ActivePanel,
    pub right: ActivePanel,
    pub left_width_px: f32,
    pub right_width_px: f32,
    pub detached: Option<DetachedPaneState>,
}

impl Default for PaneDockLayout {
    fn default() -> Self {
        Self {
            left: ActivePanel::None,
            right: ActivePanel::None,
            left_width_px: DEFAULT_PANE_WIDTH_PX,
            right_width_px: DEFAULT_PANE_WIDTH_PX,
            detached: None,
        }
    }
}

impl PaneDockLayout {
    /// Returns a primary representative [`ActivePanel`] for backward-compatible host callers.
    #[must_use]
    pub const fn primary_active_panel(&self) -> ActivePanel {
        if !matches!(self.right, ActivePanel::None) {
            self.right
        } else if !matches!(self.left, ActivePanel::None) {
            self.left
        } else if let Some(detached) = self.detached {
            detached.panel
        } else {
            ActivePanel::None
        }
    }

    /// Returns `true` when `panel` is open in `Left`, `Right`, or `Detached`.
    #[must_use]
    pub fn contains(&self, panel: ActivePanel) -> bool {
        self.location_of(panel).is_some()
    }

    /// Returns the current [`PaneLocation`] of `panel`, or `None` when closed.
    #[must_use]
    pub fn location_of(&self, panel: ActivePanel) -> Option<PaneLocation> {
        if panel == ActivePanel::None {
            return None;
        }
        if self.left == panel {
            Some(PaneLocation::Docked(PaneDockSide::Left))
        } else if self.right == panel {
            Some(PaneLocation::Docked(PaneDockSide::Right))
        } else if self.detached.is_some_and(|d| d.panel == panel) {
            Some(PaneLocation::Detached)
        } else {
            None
        }
    }

    /// Returns the panel currently occupying `dock`.
    #[must_use]
    pub const fn panel_at(&self, dock: PaneDockSide) -> ActivePanel {
        match dock {
            PaneDockSide::Left => self.left,
            PaneDockSide::Right => self.right,
        }
    }

    /// Assigns `panel` directly into `dock` slot without deduplication (internal helper).
    fn set_dock_slot(&mut self, dock: PaneDockSide, panel: ActivePanel) {
        match dock {
            PaneDockSide::Left => self.left = panel,
            PaneDockSide::Right => self.right = panel,
        }
    }

    /// Returns the stored width for `dock` clamped within `[MIN_PANE_WIDTH_PX, MAX_PANE_WIDTH_PX]`.
    #[must_use]
    pub fn width_for(&self, dock: PaneDockSide) -> f32 {
        let raw = match dock {
            PaneDockSide::Left => self.left_width_px,
            PaneDockSide::Right => self.right_width_px,
        };
        clamp_stored_pane_width(raw)
    }

    /// Computes effective `(left_px, right_px)` widths for open docks inside `viewport_w_px`,
    /// returning `0.0` for closed docks and preserving `>= MIN_CANVAS_WIDTH_PX`.
    #[must_use]
    pub fn effective_widths(&self, viewport_w_px: f32) -> (f32, f32) {
        let left_open = self.left != ActivePanel::None;
        let right_open = self.right != ActivePanel::None;
        let clean_vp = finite_or(viewport_w_px, 1280.0);
        match (left_open, right_open) {
            (false, false) => (0.0, 0.0),
            (true, false) => {
                let avail = (clean_vp - DOCK_SPLITTER_WIDTH_PX).max(0.0);
                (clamp_single_pane_width(self.left_width_px, avail), 0.0)
            }
            (false, true) => {
                let avail = (clean_vp - DOCK_SPLITTER_WIDTH_PX).max(0.0);
                (0.0, clamp_single_pane_width(self.right_width_px, avail))
            }
            (true, true) => {
                let avail = (clean_vp - DOCK_SPLITTER_WIDTH_PX * 2.0).max(0.0);
                clamp_dual_pane_widths(self.left_width_px, self.right_width_px, avail)
            }
        }
    }

    /// Updates `dock` width from a splitter drag candidate while respecting `[MIN_PANE_WIDTH_PX, MAX_PANE_WIDTH_PX]` and
    /// preserving `>= 240 px` canvas width (shrinking opposite dock slack if needed).
    pub fn resize_dock(&mut self, dock: PaneDockSide, candidate_width_px: f32, viewport_w_px: f32) {
        let candidate = clamp_stored_pane_width(candidate_width_px);
        let clean_vp = finite_or(viewport_w_px, 1280.0);
        let opposite = opposite_dock(dock);
        if self.panel_at(opposite) == ActivePanel::None {
            let avail = (clean_vp - DOCK_SPLITTER_WIDTH_PX).max(0.0);
            let clamped = clamp_single_pane_width(candidate, avail);
            self.set_dock_width(dock, clamped);
            return;
        }
        let avail = (clean_vp - DOCK_SPLITTER_WIDTH_PX * 2.0).max(0.0);
        let budget = (avail - MIN_CANVAS_WIDTH_PX).max(0.0);
        let max_for_dragged = (budget - MIN_PANE_WIDTH_PX)
            .max(MIN_PANE_WIDTH_PX)
            .clamp(MIN_PANE_WIDTH_PX, MAX_PANE_WIDTH_PX);
        let clamped_dragged = candidate.min(max_for_dragged);
        let other_w = self.width_for(opposite);
        let clamped_other = if clamped_dragged + other_w > budget {
            (budget - clamped_dragged).clamp(MIN_PANE_WIDTH_PX, MAX_PANE_WIDTH_PX)
        } else {
            other_w
        };
        self.set_dock_width(dock, clamped_dragged);
        self.set_dock_width(opposite, clamped_other);
    }

    /// Resets `dock` width back to [`DEFAULT_PANE_WIDTH_PX`].
    pub fn reset_dock_width(&mut self, dock: PaneDockSide) {
        self.set_dock_width(dock, DEFAULT_PANE_WIDTH_PX);
    }

    fn set_dock_width(&mut self, dock: PaneDockSide, width_px: f32) {
        let clean = clamp_stored_pane_width(width_px);
        match dock {
            PaneDockSide::Left => self.left_width_px = clean,
            PaneDockSide::Right => self.right_width_px = clean,
        }
    }

    /// Sanitizes loaded layout widths, detached bounds, and deduplicates panels across slots.
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        self.left_width_px = clamp_stored_pane_width(self.left_width_px);
        self.right_width_px = clamp_stored_pane_width(self.right_width_px);
        if self.left != ActivePanel::None && self.right == self.left {
            self.right = ActivePanel::None;
        }
        if let Some(mut detached) = self.detached {
            if detached.panel == ActivePanel::None
                || detached.panel == self.left
                || detached.panel == self.right
            {
                self.detached = None;
            } else {
                detached.bounds = detached.bounds.sanitized();
                self.detached = Some(detached);
            }
        }
        self
    }
}

mod panel;
use self::panel::finite_or;
pub use self::panel::{
    build_dock_context_menu_entries, clamp_dual_pane_widths, clamp_single_pane_width,
    clamp_stored_pane_width, close_detached, close_dock, close_panel_in_layout,
    default_dock_for_panel, detach_panel, detach_panel_with_bounds, detach_specific_panel,
    mirror_dock_side, move_panel_to_dock, move_panel_to_opposite_dock, open_panel_in_dock,
    open_panel_preserving_existing_slot, opposite_dock, panel_title,
    reconcile_image_selection_layout, reconcile_table_caret_layout, redock_panel, redock_panel_to,
    render_detached_pane, render_dock_splitter, render_docked_pane, splitter_width_delta,
    toggle_panel_in_dock,
};

/// Persistent caret/dismissal state tracked for [`reconcile_table_caret_layout`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TableCaretPanelTracker {
    pub last_table_id: Option<NodeId>,
    pub panel_before: Option<ActivePanel>,
    pub dismissed_table_id: Option<NodeId>,
    pub suppressed_by_image: bool,
}

/// Action dispatched by the right-click dock context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockContextAction {
    DockAt(PaneDockSide),
    UndockFloating,
    ClosePane,
}

/// Pure descriptor for one entry in the dock right-click context menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockContextMenuEntry {
    pub action: DockContextAction,
    pub label_key: &'static str,
    pub enabled: bool,
    pub checked: bool,
}

/// Callback invoked when a dock slot action targets a [`PaneDockSide`].
pub type DockCallback = Rc<dyn Fn(PaneDockSide, &mut Window, &mut App)>;
/// Callback invoked when docking/moving a specific [`ActivePanel`] to a target [`PaneDockSide`].
pub type DockPanelTargetCallback = Rc<dyn Fn(ActivePanel, PaneDockSide, &mut Window, &mut App)>;
/// Callback invoked when a splitter drag begins on `dock` at pointer X.
pub type SplitterDragCallback = Rc<dyn Fn(PaneDockSide, f32, &mut Window, &mut App)>;
/// Callback invoked when dragging/resizing the detached floating pane begins at window pointer position.
pub type DetachedMouseCallback = Rc<dyn Fn(Point<Pixels>, &mut Window, &mut App)>;

/// Props passed to [`render_dock_splitter`].
pub struct DockSplitterProps {
    pub dock: PaneDockSide,
    pub border_color: gpui_kit::Hsla,
    pub hover_color: gpui_kit::Hsla,
    pub tooltip: String,
    pub on_drag_start: SplitterDragCallback,
    pub on_reset: DockCallback,
}

/// Shared callbacks wired into docked and detached pane headers and context menus.
#[derive(Clone)]
pub struct PaneSlotActionCallbacks {
    pub on_dock_at: DockPanelTargetCallback,
    pub on_detach: DockCallback,
    pub on_redock: CustomUiDispatcher,
    pub on_close_dock: DockCallback,
    pub on_close_detached: CustomUiDispatcher,
    pub on_start_detached_drag: DetachedMouseCallback,
    pub on_start_detached_resize: DetachedMouseCallback,
}

/// Props passed to [`render_docked_pane`].
pub struct DockPaneFrameProps<'a> {
    pub panel: ActivePanel,
    pub dock: PaneDockSide,
    pub width_px: f32,
    pub is_rtl: bool,
    pub focus_handle: Option<&'a FocusHandle>,
    pub pane_props: &'a SidePaneProps<'a>,
    pub actions: &'a PaneSlotActionCallbacks,
}

/// Props passed to [`render_detached_pane`].
pub struct DetachedPaneProps<'a> {
    pub detached: DetachedPaneState,
    pub viewport_size: (f32, f32),
    pub is_rtl: bool,
    pub pane_props: &'a SidePaneProps<'a>,
    pub actions: &'a PaneSlotActionCallbacks,
}

struct SlotHeaderContext<'a> {
    panel: ActivePanel,
    location: PaneLocation,
    slot_tag: &'static str,
    is_rtl: bool,
    pane_props: &'a SidePaneProps<'a>,
    actions: &'a PaneSlotActionCallbacks,
    cat: &'a Catalog,
}

#[cfg(test)]
mod tests;
