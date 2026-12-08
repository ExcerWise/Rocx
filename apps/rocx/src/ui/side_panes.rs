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

/// Minimum allowed width in logical pixels for a docked or detached side pane.
pub const MIN_PANE_WIDTH_PX: f32 = 200.0;
/// Maximum allowed width in logical pixels for a docked or detached side pane.
pub const MAX_PANE_WIDTH_PX: f32 = 520.0;
/// Default width in logical pixels for newly opened side panes.
pub const DEFAULT_PANE_WIDTH_PX: f32 = 280.0;
/// Minimum canvas width in logical pixels preserved between open docks.
pub const MIN_CANVAS_WIDTH_PX: f32 = 240.0;
/// Interactive drag-resize splitter thickness in logical pixels.
pub const DOCK_SPLITTER_WIDTH_PX: f32 = 4.0;
/// Default floating detached window width in logical pixels.
pub const DEFAULT_DETACHED_WIDTH_PX: f32 = 300.0;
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

    /// Updates `dock` width from a splitter drag candidate while respecting `[200, 520]` and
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

fn finite_or(val: f32, fallback: f32) -> f32 {
    if val.is_finite() { val } else { fallback }
}

/// Clamps a persisted pane width into `[MIN_PANE_WIDTH_PX, MAX_PANE_WIDTH_PX]`, defaulting
/// non-finite values to [`DEFAULT_PANE_WIDTH_PX`].
#[must_use]
pub fn clamp_stored_pane_width(width_px: f32) -> f32 {
    finite_or(width_px, DEFAULT_PANE_WIDTH_PX).clamp(MIN_PANE_WIDTH_PX, MAX_PANE_WIDTH_PX)
}

/// Returns the opposite [`PaneDockSide`].
#[must_use]
pub const fn opposite_dock(dock: PaneDockSide) -> PaneDockSide {
    match dock {
        PaneDockSide::Left => PaneDockSide::Right,
        PaneDockSide::Right => PaneDockSide::Left,
    }
}

/// Mirrors `side` between logical and visual left/right when `is_rtl` is `true`.
#[must_use]
pub const fn mirror_dock_side(side: PaneDockSide, is_rtl: bool) -> PaneDockSide {
    if !is_rtl { side } else { opposite_dock(side) }
}

/// Converts a horizontal pointer delta into a signed dock width delta, accounting for RTL mirroring.
///
/// When `dock` sits visually on the physical left edge (`Left` in LTR, `Right` in RTL), dragging
/// rightward (`+dx`) widens it; when visually on the physical right edge, dragging leftward (`-dx`)
/// widens it.
#[must_use]
pub fn splitter_width_delta(dock: PaneDockSide, pointer_delta_x_px: f32, is_rtl: bool) -> f32 {
    let delta = finite_or(pointer_delta_x_px, 0.0);
    if mirror_dock_side(dock, is_rtl) == PaneDockSide::Left {
        delta
    } else {
        -delta
    }
}

/// Returns the default dock side for `panel`.
#[must_use]
pub const fn default_dock_for_panel(panel: ActivePanel) -> PaneDockSide {
    match panel {
        ActivePanel::Navigation => PaneDockSide::Left,
        ActivePanel::None
        | ActivePanel::Styles
        | ActivePanel::StyleInspector
        | ActivePanel::Comments
        | ActivePanel::Reviewing
        | ActivePanel::VersionHistory
        | ActivePanel::ImageSettings
        | ActivePanel::TableSettings => PaneDockSide::Right,
    }
}

/// Clamps a single open dock pane width within `[200.0, 520.0]` while preserving `>= 240.0` canvas px.
#[must_use]
pub fn clamp_single_pane_width(width_px: f32, viewport_w_px: f32) -> f32 {
    let clamped = clamp_stored_pane_width(width_px);
    let vp = finite_or(viewport_w_px, 1280.0);
    if vp <= 0.0 {
        return clamped;
    }
    let max_budget = (vp - MIN_CANVAS_WIDTH_PX).max(MIN_PANE_WIDTH_PX);
    clamped.min(max_budget)
}

/// Clamps simultaneous Left and Right pane widths to `[200.0, 520.0]` while preserving
/// `>= 240.0` canvas px whenever the viewport permits both minimum panes (`>= 640.0 px`).
#[must_use]
pub fn clamp_dual_pane_widths(left_px: f32, right_px: f32, viewport_w_px: f32) -> (f32, f32) {
    let mut left = clamp_stored_pane_width(left_px);
    let mut right = clamp_stored_pane_width(right_px);
    let vp = finite_or(viewport_w_px, 1280.0);
    if vp <= 0.0 {
        return (left, right);
    }
    let max_total = (vp - MIN_CANVAS_WIDTH_PX).max(0.0);
    let sum = left + right;
    if sum <= max_total {
        return (left, right);
    }
    let excess = sum - max_total;
    let left_slack = (left - MIN_PANE_WIDTH_PX).max(0.0);
    let right_slack = (right - MIN_PANE_WIDTH_PX).max(0.0);
    let total_slack = left_slack + right_slack;
    if total_slack <= f32::EPSILON {
        return (MIN_PANE_WIDTH_PX, MIN_PANE_WIDTH_PX);
    }
    let shrink = excess.min(total_slack);
    left = (left - shrink * (left_slack / total_slack)).clamp(MIN_PANE_WIDTH_PX, MAX_PANE_WIDTH_PX);
    right =
        (right - shrink * (right_slack / total_slack)).clamp(MIN_PANE_WIDTH_PX, MAX_PANE_WIDTH_PX);
    (left, right)
}

/// Toggles `panel` inside `preferred_dock` (or its default dock) without disturbing the opposite dock.
///
/// If `panel` is already open in either dock or detached, closes it and returns `false`.
/// Otherwise opens `panel` in `preferred_dock` (or default dock) and returns `true`.
pub fn toggle_panel_in_dock(
    layout: &mut PaneDockLayout,
    panel: ActivePanel,
    preferred_dock: Option<PaneDockSide>,
) -> bool {
    if panel == ActivePanel::None {
        return false;
    }
    if close_panel_in_layout(layout, panel) {
        return false;
    }
    let target = preferred_dock.unwrap_or_else(|| default_dock_for_panel(panel));
    open_panel_in_dock(layout, panel, target);
    true
}

/// Opens `panel` in `dock`, clearing `panel` from any other slot to prevent duplicates while
/// preserving whatever panel occupies the opposite dock.
pub fn open_panel_in_dock(layout: &mut PaneDockLayout, panel: ActivePanel, dock: PaneDockSide) {
    if panel == ActivePanel::None {
        return;
    }
    let _ = close_panel_in_layout(layout, panel);
    layout.set_dock_slot(dock, panel);
}

/// Ensures `panel` is open, preserving its current dock/detached location if already open, or
/// opening it in [`default_dock_for_panel`] otherwise.
pub fn open_panel_preserving_existing_slot(layout: &mut PaneDockLayout, panel: ActivePanel) {
    if panel == ActivePanel::None || layout.contains(panel) {
        return;
    }
    open_panel_in_dock(layout, panel, default_dock_for_panel(panel));
}

/// Closes `panel` from whichever slot (`Left`, `Right`, or `Detached`) contains it.
pub fn close_panel_in_layout(layout: &mut PaneDockLayout, panel: ActivePanel) -> bool {
    if panel == ActivePanel::None {
        return false;
    }
    let mut closed = false;
    if layout.left == panel {
        layout.left = ActivePanel::None;
        closed = true;
    }
    if layout.right == panel {
        layout.right = ActivePanel::None;
        closed = true;
    }
    if layout.detached.is_some_and(|d| d.panel == panel) {
        layout.detached = None;
        closed = true;
    }
    closed
}

/// Closes the pane occupying `dock`, returning the panel that was closed.
pub fn close_dock(layout: &mut PaneDockLayout, dock: PaneDockSide) -> ActivePanel {
    let closed = layout.panel_at(dock);
    layout.set_dock_slot(dock, ActivePanel::None);
    closed
}

/// Closes the active detached floating pane, returning it if one was open.
pub fn close_detached(layout: &mut PaneDockLayout) -> Option<DetachedPaneState> {
    layout.detached.take()
}

/// Detaches the pane currently occupying `dock` into a floating overlay clamped inside `viewport_size`.
pub fn detach_panel(
    layout: &mut PaneDockLayout,
    dock: PaneDockSide,
    viewport_size: (f32, f32),
) -> bool {
    detach_panel_with_bounds(layout, dock, None, viewport_size)
}

/// Detaches the pane in `dock` into a floating overlay using `preferred_bounds` (if any) clamped
/// inside `viewport_size`.
pub fn detach_panel_with_bounds(
    layout: &mut PaneDockLayout,
    dock: PaneDockSide,
    preferred_bounds: Option<DetachedWindowBounds>,
    viewport_size: (f32, f32),
) -> bool {
    let panel = layout.panel_at(dock);
    if panel == ActivePanel::None {
        return false;
    }
    layout.set_dock_slot(dock, ActivePanel::None);
    if layout.detached.is_some() {
        let _ = redock_panel(layout);
    }
    let bounds = resolve_initial_detached_bounds(
        dock,
        layout.width_for(dock),
        preferred_bounds,
        viewport_size,
    );
    layout.detached = Some(DetachedPaneState {
        panel,
        bounds,
        previous_dock: dock,
    });
    true
}

/// Detaches `panel` from its current dock (if docked) into the floating detached pane.
pub fn detach_specific_panel(
    layout: &mut PaneDockLayout,
    panel: ActivePanel,
    preferred_bounds: Option<DetachedWindowBounds>,
    viewport_size: (f32, f32),
) -> bool {
    match layout.location_of(panel) {
        Some(PaneLocation::Docked(dock)) => {
            detach_panel_with_bounds(layout, dock, preferred_bounds, viewport_size)
        }
        Some(PaneLocation::Detached) | None => false,
    }
}

fn resolve_initial_detached_bounds(
    dock: PaneDockSide,
    dock_width_px: f32,
    preferred_bounds: Option<DetachedWindowBounds>,
    viewport_size: (f32, f32),
) -> DetachedWindowBounds {
    if let Some(bounds) = preferred_bounds {
        return bounds.clamp_to_viewport(viewport_size);
    }
    let vp_w = finite_or(viewport_size.0, 1200.0);
    let vp_h = finite_or(viewport_size.1, 800.0);
    let width_px = dock_width_px.clamp(MIN_PANE_WIDTH_PX, MAX_PANE_WIDTH_PX);
    let height_px = (vp_h - DETACHED_DEFAULT_OFFSET_PX * 2.0)
        .clamp(MIN_DETACHED_HEIGHT_PX, DEFAULT_DETACHED_HEIGHT_PX);
    let x_px = match dock {
        PaneDockSide::Left => DETACHED_DEFAULT_OFFSET_PX,
        PaneDockSide::Right => {
            (vp_w - width_px - DETACHED_DEFAULT_OFFSET_PX).max(DETACHED_EDGE_MARGIN_PX)
        }
    };
    DetachedWindowBounds::new(x_px, DETACHED_DEFAULT_OFFSET_PX, width_px, height_px)
        .clamp_to_viewport(viewport_size)
}

/// Redocks the floating detached pane back to its `previous_dock`.
pub fn redock_panel(layout: &mut PaneDockLayout) -> Option<PaneDockSide> {
    let detached = layout.detached.take()?;
    if detached.panel == ActivePanel::None {
        return None;
    }
    open_panel_in_dock(layout, detached.panel, detached.previous_dock);
    Some(detached.previous_dock)
}

/// Redocks the floating detached pane into an explicit `target_dock`.
pub fn redock_panel_to(layout: &mut PaneDockLayout, target_dock: PaneDockSide) -> bool {
    let Some(detached) = layout.detached.take() else {
        return false;
    };
    if detached.panel == ActivePanel::None {
        return false;
    }
    open_panel_in_dock(layout, detached.panel, target_dock);
    true
}

/// Moves the pane in `from_dock` to the opposite dock without leaving duplicates.
pub fn move_panel_to_opposite_dock(layout: &mut PaneDockLayout, from_dock: PaneDockSide) -> bool {
    let panel = layout.panel_at(from_dock);
    if panel == ActivePanel::None {
        return false;
    }
    let target = opposite_dock(from_dock);
    layout.set_dock_slot(from_dock, ActivePanel::None);
    layout.set_dock_slot(target, panel);
    true
}

/// Moves `panel` (whether docked or detached) to `target_dock` without duplicates.
pub fn move_panel_to_dock(
    layout: &mut PaneDockLayout,
    panel: ActivePanel,
    target_dock: PaneDockSide,
) -> bool {
    if panel == ActivePanel::None {
        return false;
    }
    match layout.location_of(panel) {
        Some(PaneLocation::Docked(cur)) if cur == target_dock => false,
        Some(PaneLocation::Docked(_)) | Some(PaneLocation::Detached) => {
            open_panel_in_dock(layout, panel, target_dock);
            true
        }
        None => {
            open_panel_in_dock(layout, panel, target_dock);
            true
        }
    }
}

/// Reconciles contextual `ImageSettings` auto-open/restore on the Right dock while preserving any
/// open pane on the Left dock (such as `Navigation`) and respecting manual user closes/switches.
pub fn reconcile_image_selection_layout(
    layout: &mut PaneDockLayout,
    last_selected: &mut Option<NodeId>,
    panel_before: &mut Option<ActivePanel>,
    current_selected: Option<NodeId>,
) -> bool {
    if *last_selected == current_selected {
        return false;
    }
    let prev = *last_selected;
    *last_selected = current_selected;
    match (prev, current_selected) {
        (None, Some(_)) => open_image_settings_on_right(layout, panel_before, true),
        (Some(_), Some(_)) => open_image_settings_on_right(layout, panel_before, false),
        (Some(_), None) => restore_panel_after_image_deselect(layout, panel_before),
        (None, None) => false,
    }
}

fn open_image_settings_on_right(
    layout: &mut PaneDockLayout,
    panel_before: &mut Option<ActivePanel>,
    always_record_before: bool,
) -> bool {
    if layout.contains(ActivePanel::ImageSettings) {
        return false;
    }
    if always_record_before || panel_before.is_none() {
        *panel_before = Some(layout.right);
    }
    open_panel_in_dock(layout, ActivePanel::ImageSettings, PaneDockSide::Right);
    true
}

fn restore_panel_after_image_deselect(
    layout: &mut PaneDockLayout,
    panel_before: &mut Option<ActivePanel>,
) -> bool {
    let restore = panel_before.take().unwrap_or(ActivePanel::None);
    let closed = close_panel_in_layout(layout, ActivePanel::ImageSettings);
    if !closed {
        return false;
    }
    if restore != ActivePanel::None
        && layout.right == ActivePanel::None
        && !layout.contains(restore)
    {
        layout.right = restore;
    }
    true
}

/// Persistent caret/dismissal state tracked for [`reconcile_table_caret_layout`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TableCaretPanelTracker {
    pub last_table_id: Option<NodeId>,
    pub panel_before: Option<ActivePanel>,
    pub dismissed_table_id: Option<NodeId>,
    pub suppressed_by_image: bool,
}

fn is_non_contextual_panel(panel: ActivePanel) -> bool {
    panel != ActivePanel::None
        && panel != ActivePanel::ImageSettings
        && panel != ActivePanel::TableSettings
}

/// Reconciles contextual `TableSettings` auto-open/restore on the Right dock when the caret enters
/// or exits a table, yielding priority to `ImageSettings` if an image is selected and honoring manual close.
pub fn reconcile_table_caret_layout(
    layout: &mut PaneDockLayout,
    tracker: &mut TableCaretPanelTracker,
    current_table: Option<NodeId>,
    has_selected_image: bool,
) -> bool {
    if has_selected_image {
        tracker.last_table_id = current_table;
        tracker.suppressed_by_image = current_table.is_some();
        return close_panel_in_layout(layout, ActivePanel::TableSettings);
    }

    let was_suppressed = tracker.suppressed_by_image;
    tracker.suppressed_by_image = false;

    let Some(tid) = current_table else {
        let changed_prev = tracker.last_table_id.take().is_some();
        tracker.dismissed_table_id = None;
        let restore = tracker.panel_before.take().unwrap_or(ActivePanel::None);
        let closed = close_panel_in_layout(layout, ActivePanel::TableSettings);
        if closed
            && is_non_contextual_panel(restore)
            && layout.right == ActivePanel::None
            && !layout.contains(restore)
        {
            layout.right = restore;
        }
        return closed || (changed_prev && closed);
    };

    if tracker.dismissed_table_id == Some(tid) {
        tracker.last_table_id = Some(tid);
        return false;
    }

    if tracker.last_table_id == Some(tid) && !was_suppressed {
        return false;
    }

    tracker.last_table_id = Some(tid);
    if layout.contains(ActivePanel::TableSettings) || layout.contains(ActivePanel::ImageSettings) {
        return false;
    }
    if tracker.panel_before.is_none() && is_non_contextual_panel(layout.right) {
        tracker.panel_before = Some(layout.right);
    }
    open_panel_in_dock(layout, ActivePanel::TableSettings, PaneDockSide::Right);
    true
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

/// Projects the 4 dock right-click context menu items for `location`, mirroring Left/Right
/// labels to match visual placement under RTL.
#[must_use]
pub fn build_dock_context_menu_entries(
    location: PaneLocation,
    is_rtl: bool,
) -> [DockContextMenuEntry; 4] {
    let visual_left = mirror_dock_side(PaneDockSide::Left, is_rtl);
    let visual_right = mirror_dock_side(PaneDockSide::Right, is_rtl);
    let left_checked = location == PaneLocation::Docked(visual_left);
    let right_checked = location == PaneLocation::Docked(visual_right);
    let floating_checked = location == PaneLocation::Detached;
    [
        DockContextMenuEntry {
            action: DockContextAction::DockAt(visual_left),
            label_key: "paneDock.dockLeft",
            enabled: !left_checked,
            checked: left_checked,
        },
        DockContextMenuEntry {
            action: DockContextAction::DockAt(visual_right),
            label_key: "paneDock.dockRight",
            enabled: !right_checked,
            checked: right_checked,
        },
        DockContextMenuEntry {
            action: DockContextAction::UndockFloating,
            label_key: "paneDock.undockFloating",
            enabled: !floating_checked,
            checked: floating_checked,
        },
        DockContextMenuEntry {
            action: DockContextAction::ClosePane,
            label_key: "paneDock.closePane",
            enabled: true,
            checked: false,
        },
    ]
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

/// Renders a `4 px` interactive drag-resize splitter adjacent to `props.dock` (`ResizeColumn` cursor).
#[must_use]
pub fn render_dock_splitter(props: DockSplitterProps, _cx: &App) -> AnyElement {
    let id = match props.dock {
        PaneDockSide::Left => "dock-splitter-left",
        PaneDockSide::Right => "dock-splitter-right",
    };
    let dock = props.dock;
    let on_drag_start = props.on_drag_start;
    let on_reset = props.on_reset;
    let hover_color = props.hover_color;

    let tip = props.tooltip.clone();
    div()
        .id(id)
        .flex_none()
        .w(px(DOCK_SPLITTER_WIDTH_PX))
        .h_full()
        .cursor(CursorStyle::ResizeColumn)
        .bg(props.border_color.opacity(0.25))
        .hover(move |s| s.bg(hover_color.opacity(0.55)))
        .aria_label(props.tooltip)
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .on_mouse_down(
            MouseButton::Left,
            move |event: &MouseDownEvent, window, cx| {
                if event.click_count >= 2 {
                    on_reset(dock, window, cx);
                } else {
                    on_drag_start(dock, f32::from(event.position.x), window, cx);
                }
                cx.stop_propagation();
            },
        )
        .into_any_element()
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

/// Renders one docked side pane (`Left` or `Right`) with clamped width, RTL border edge, header
/// action buttons (`Move Left/Right`, `Detach`, `Close`), and right-click dock context menu.
#[must_use]
pub fn render_docked_pane(props: &DockPaneFrameProps<'_>, cx: &App) -> Option<AnyElement> {
    if props.panel == ActivePanel::None {
        return None;
    }
    let cat = catalog(props.pane_props.state.session.locale());
    let body = render_panel_body(props.panel, props.pane_props, cat, cx)?;
    let slot_tag = match props.dock {
        PaneDockSide::Left => "left",
        PaneDockSide::Right => "right",
    };
    let header = render_slot_header(
        &SlotHeaderContext {
            panel: props.panel,
            location: PaneLocation::Docked(props.dock),
            slot_tag,
            is_rtl: props.is_rtl,
            pane_props: props.pane_props,
            actions: props.actions,
            cat,
        },
        cx,
    );
    let landmark_key = match props.dock {
        PaneDockSide::Left => "a11y.landmarkLeftPane",
        PaneDockSide::Right => "a11y.landmarkRightPane",
    };
    let container = v_flex()
        .id(SharedString::from(format!("rocx-docked-pane-{slot_tag}")))
        .role(Role::Region)
        .aria_label(cat.translate(landmark_key))
        .when_some(props.focus_handle, |el, fh| el.track_focus(fh))
        .flex_none()
        .w(px(props
            .width_px
            .clamp(MIN_PANE_WIDTH_PX, MAX_PANE_WIDTH_PX)))
        .h_full()
        .min_h_0()
        .overflow_hidden();
    let tokens = props.pane_props.tokens;
    let panel = props.panel;
    let pane_title: SharedString = panel_title(panel, cat).into();
    Some(
        SidePaneLogicalDividerEdge::for_dock(props.dock)
            .apply_border(container.relative(), cx)
            .border_color(tokens.ribbon_border)
            .bg(tokens.pane_bg)
            .child(header)
            .child(body)
            .when_some(props.pane_props.help_registry, |el, reg| {
                let reg = reg.clone();
                el.child(
                    canvas(
                        move |bounds, _, _| {
                            reg.record(
                                bounds,
                                HelpTarget::Panel(panel),
                                HELP_PRIORITY_REGION,
                                pane_title.clone(),
                            );
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                )
            })
            .into_any_element(),
    )
}

/// Renders the floating detached pane overlay clamped inside `props.viewport_size`, with
/// draggable title bar, corner resize grip, header action buttons (`Dock`, `Close`), and
/// right-click dock context menu.
#[must_use]
pub fn render_detached_pane(props: &DetachedPaneProps<'_>, cx: &App) -> Option<AnyElement> {
    if props.detached.panel == ActivePanel::None {
        return None;
    }
    let cat = catalog(props.pane_props.state.session.locale());
    let body = render_panel_body(props.detached.panel, props.pane_props, cat, cx)?;
    let bounds = props.detached.bounds.clamp_to_viewport(props.viewport_size);
    let tokens = props.pane_props.tokens;
    let header = render_slot_header(
        &SlotHeaderContext {
            panel: props.detached.panel,
            location: PaneLocation::Detached,
            slot_tag: "detached",
            is_rtl: props.is_rtl,
            pane_props: props.pane_props,
            actions: props.actions,
            cat,
        },
        cx,
    );
    let resize_handle = render_detached_resize_grip(
        props.is_rtl,
        cat.translate("paneDock.resizeFloating"),
        tokens.ribbon_border,
        Rc::clone(&props.actions.on_start_detached_resize),
        cx,
    );

    let panel = props.detached.panel;
    let pane_title: SharedString = panel_title(panel, cat).into();
    Some(
        v_flex()
            .id("rocx-detached-pane")
            .role(Role::Region)
            .aria_label(pane_title.clone())
            .absolute()
            .left(px(bounds.x_px))
            .top(px(bounds.y_px))
            .w(px(bounds.width_px))
            .h(px(bounds.height_px))
            .min_h_0()
            .rounded_md()
            .border_1()
            .border_color(tokens.ribbon_border)
            .bg(tokens.pane_bg)
            .shadow_lg()
            .overflow_hidden()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(header)
            .child(body)
            .child(resize_handle)
            .when_some(props.pane_props.help_registry, |el, reg| {
                let reg = reg.clone();
                el.child(
                    canvas(
                        move |bounds, _, _| {
                            reg.record(
                                bounds,
                                HelpTarget::Panel(panel),
                                HELP_PRIORITY_REGION,
                                pane_title.clone(),
                            );
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                )
            })
            .into_any_element(),
    )
}

fn render_detached_resize_grip(
    is_rtl: bool,
    tooltip: String,
    accent: gpui_kit::Hsla,
    on_start_resize: DetachedMouseCallback,
    _cx: &App,
) -> AnyElement {
    let cursor = if is_rtl {
        CursorStyle::ResizeUpLeftDownRight
    } else {
        CursorStyle::ResizeUpRightDownLeft
    };
    let tip = tooltip.clone();
    let grip = div()
        .id("rocx-detached-pane-resize-grip")
        .absolute()
        .bottom_0()
        .w(px(DETACHED_RESIZE_HANDLE_PX))
        .h(px(DETACHED_RESIZE_HANDLE_PX))
        .cursor(cursor)
        .aria_label(tooltip)
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(
            MouseButton::Left,
            move |event: &MouseDownEvent, window, cx| {
                on_start_resize(event.position, window, cx);
                cx.stop_propagation();
            },
        )
        .child(
            div()
                .w(px(6.0))
                .h(px(6.0))
                .rounded_sm()
                .bg(accent.opacity(0.6)),
        );
    if is_rtl {
        grip.left_0().into_any_element()
    } else {
        grip.right_0().into_any_element()
    }
}

fn render_panel_body(
    panel: ActivePanel,
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> Option<AnyElement> {
    match panel {
        ActivePanel::None => None,
        ActivePanel::Navigation => Some(render_navigation_pane_body(props, cat, cx)),
        ActivePanel::Styles => Some(render_styles_pane_body(props, cat, cx)),
        ActivePanel::StyleInspector => Some(render_style_inspector_pane_body(props, cat, cx)),
        ActivePanel::Comments => Some(render_comments_pane_body(props.comments_pane, cx)),
        ActivePanel::Reviewing => Some(render_reviewing_pane_body(props.reviewing_pane, cx)),
        ActivePanel::VersionHistory => {
            Some(render_version_history_pane_body(props.version_pane, cx))
        }
        ActivePanel::ImageSettings => Some(render_image_settings_pane_body(props.image_pane, cx)),
        ActivePanel::TableSettings => Some(render_table_settings_pane_body(props.table_pane, cx)),
    }
}

/// Returns the localized title string for `panel`.
#[must_use]
pub fn panel_title(panel: ActivePanel, cat: &Catalog) -> String {
    match panel {
        ActivePanel::None => String::new(),
        ActivePanel::Navigation => cat.translate("navigation.title"),
        ActivePanel::Styles => cat.translate("formattingBar.groups.styles"),
        ActivePanel::StyleInspector => cat.translate("stylesDialog.styleInspector"),
        ActivePanel::Comments => cat.translate("review.showComments"),
        ActivePanel::Reviewing => cat.translate("review.reviewingPane"),
        ActivePanel::VersionHistory => cat.translate("versionHistory.title"),
        ActivePanel::ImageSettings => cat.translate("imageSidebar.title"),
        ActivePanel::TableSettings => cat.translate("tableSidebar.title"),
    }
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

fn render_slot_header(ctx: &SlotHeaderContext<'_>, cx: &App) -> AnyElement {
    let tokens = ctx.pane_props.tokens;
    let title = panel_title(ctx.panel, ctx.cat);
    let close_tip = if ctx.panel == ActivePanel::Navigation {
        ctx.cat.translate("navigation.closeTitle")
    } else {
        ctx.cat.translate("paneDock.closePane")
    };
    let on_drag = Rc::clone(&ctx.actions.on_start_detached_drag);
    let on_redock_dbl = Rc::clone(&ctx.actions.on_redock);
    let slot_tag = ctx.slot_tag;
    let title_box = div()
        .id(SharedString::from(format!(
            "side-pane-{slot_tag}-drag-title"
        )))
        .flex_1()
        .min_w_0()
        .when(ctx.location == PaneLocation::Detached, |el| {
            el.cursor(CursorStyle::OpenHand).on_mouse_down(
                MouseButton::Left,
                move |event: &MouseDownEvent, window, cx| {
                    if event.click_count >= 2 {
                        on_redock_dbl(window, cx);
                    } else {
                        on_drag(event.position, window, cx);
                    }
                    cx.stop_propagation();
                },
            )
        })
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(title),
        );

    let controls = render_slot_header_controls(ctx, close_tip, cx);

    let header = h_flex()
        .id(SharedString::from(format!("side-pane-{slot_tag}-header")))
        .flex_none()
        .w_full()
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .gap_1()
        .px_2p5()
        .py_1p5()
        .border_b_1()
        .border_color(tokens.ribbon_border)
        .bg(tokens.pane_header_bg)
        .child(title_box)
        .child(controls);

    attach_dock_context_menu(
        header,
        ctx.panel,
        ctx.location,
        ctx.is_rtl,
        ctx.pane_props.state.session.locale(),
        ctx.actions,
    )
}

fn render_slot_header_controls(
    ctx: &SlotHeaderContext<'_>,
    close_tip: String,
    cx: &App,
) -> AnyElement {
    let mut row = h_flex()
        .flex_none()
        .flex_row_dir(cx)
        .items_center()
        .gap_0p5();
    let slot_tag = ctx.slot_tag;
    match ctx.location {
        PaneLocation::Docked(dock) => {
            let panel = ctx.panel;
            let target = opposite_dock(dock);
            let visual_target = mirror_dock_side(target, ctx.is_rtl);
            let (move_icon, move_tip) = match visual_target {
                PaneDockSide::Left => (IconName::PanelLeft, ctx.cat.translate("paneDock.moveLeft")),
                PaneDockSide::Right => (
                    IconName::PanelRight,
                    ctx.cat.translate("paneDock.moveRight"),
                ),
            };
            let on_move = Rc::clone(&ctx.actions.on_dock_at);
            let on_detach = Rc::clone(&ctx.actions.on_detach);
            let on_close = Rc::clone(&ctx.actions.on_close_dock);
            row = row
                .child(
                    Button::new(SharedString::from(format!("side-pane-{slot_tag}-move-btn")))
                        .icon(lucide_15_icon(move_icon))
                        .xsmall()
                        .ghost()
                        .compact()
                        .tooltip(move_tip)
                        .on_click(move |_, window, cx| on_move(panel, target, window, cx)),
                )
                .child(
                    Button::new(SharedString::from(format!(
                        "side-pane-{slot_tag}-detach-btn"
                    )))
                    .icon(lucide_15_icon(IconName::PictureInPicture2))
                    .xsmall()
                    .ghost()
                    .compact()
                    .tooltip(ctx.cat.translate("paneDock.undockFloating"))
                    .on_click(move |_, window, cx| on_detach(dock, window, cx)),
                )
                .child(
                    Button::new(SharedString::from(format!(
                        "side-pane-{slot_tag}-close-btn"
                    )))
                    .icon(lucide_15_icon(IconName::X))
                    .xsmall()
                    .ghost()
                    .compact()
                    .tooltip(close_tip)
                    .on_click(move |_, window, cx| on_close(dock, window, cx)),
                );
        }
        PaneLocation::Detached => {
            let on_redock = Rc::clone(&ctx.actions.on_redock);
            let on_close = Rc::clone(&ctx.actions.on_close_detached);
            row = row
                .child(
                    Button::new("side-pane-detached-dock-btn")
                        .icon(lucide_15_icon(IconName::Dock))
                        .xsmall()
                        .ghost()
                        .compact()
                        .tooltip(ctx.cat.translate("paneDock.dock"))
                        .on_click(move |_, window, cx| on_redock(window, cx)),
                )
                .child(
                    Button::new("side-pane-detached-close-btn")
                        .icon(lucide_15_icon(IconName::X))
                        .xsmall()
                        .ghost()
                        .compact()
                        .tooltip(close_tip)
                        .on_click(move |_, window, cx| on_close(window, cx)),
                );
        }
    }
    row.into_any_element()
}

fn attach_dock_context_menu<
    E: InteractiveElement + ParentElement + Styled + IntoElement + 'static,
>(
    elem: E,
    panel: ActivePanel,
    location: PaneLocation,
    is_rtl: bool,
    locale: rocx_i18n::Locale,
    actions: &PaneSlotActionCallbacks,
) -> AnyElement {
    let entries = build_dock_context_menu_entries(location, is_rtl);
    let actions_cloned = actions.clone();
    elem.context_menu(move |menu: PopupMenu, _window, _cx| {
        let cat = catalog(locale);
        build_popup_menu_from_entries(menu, &entries, panel, location, cat, &actions_cloned)
    })
    .into_any_element()
}

fn build_popup_menu_from_entries(
    mut menu: PopupMenu,
    entries: &[DockContextMenuEntry; 4],
    panel: ActivePanel,
    location: PaneLocation,
    cat: &Catalog,
    actions: &PaneSlotActionCallbacks,
) -> PopupMenu {
    for (idx, entry) in entries.iter().enumerate() {
        if idx == 3 {
            menu = menu.separator();
        }
        let item = match entry.action {
            DockContextAction::DockAt(target) => {
                let on_dock = Rc::clone(&actions.on_dock_at);
                let icon = match entry.label_key {
                    "paneDock.dockLeft" => IconName::PanelLeft,
                    _ => IconName::PanelRight,
                };
                PopupMenuItem::new(cat.translate(entry.label_key))
                    .icon(lucide_15_icon(icon))
                    .checked(entry.checked)
                    .disabled(!entry.enabled)
                    .on_click(move |_, window, cx| on_dock(panel, target, window, cx))
            }
            DockContextAction::UndockFloating => {
                let on_detach = Rc::clone(&actions.on_detach);
                let source_dock = match location {
                    PaneLocation::Docked(d) => d,
                    PaneLocation::Detached => PaneDockSide::Right,
                };
                PopupMenuItem::new(cat.translate(entry.label_key))
                    .icon(lucide_15_icon(IconName::PictureInPicture2))
                    .checked(entry.checked)
                    .disabled(!entry.enabled)
                    .on_click(move |_, window, cx| on_detach(source_dock, window, cx))
            }
            DockContextAction::ClosePane => {
                let on_close_dock = Rc::clone(&actions.on_close_dock);
                let on_close_det = Rc::clone(&actions.on_close_detached);
                PopupMenuItem::new(cat.translate(entry.label_key))
                    .icon(lucide_15_icon(IconName::X))
                    .on_click(move |_, window, cx| match location {
                        PaneLocation::Docked(d) => on_close_dock(d, window, cx),
                        PaneLocation::Detached => on_close_det(window, cx),
                    })
            }
        };
        menu = menu.item(item);
    }
    menu
}

#[cfg(test)]
mod tests {
    use std::mem::size_of;

    use rocx_contracts::{NodeId, PaneDockSide};

    use super::{
        DEFAULT_DETACHED_HEIGHT_PX, DEFAULT_DETACHED_WIDTH_PX, DEFAULT_PANE_WIDTH_PX,
        DOCK_SPLITTER_WIDTH_PX, DetachedPaneState, DetachedWindowBounds, DockContextAction,
        MAX_PANE_WIDTH_PX, MIN_CANVAS_WIDTH_PX, MIN_DETACHED_HEIGHT_PX, MIN_PANE_WIDTH_PX,
        PaneDockLayout, PaneLocation, build_dock_context_menu_entries, clamp_dual_pane_widths,
        clamp_single_pane_width, close_detached, close_dock, close_panel_in_layout,
        default_dock_for_panel, detach_panel, detach_panel_with_bounds, mirror_dock_side,
        move_panel_to_dock, move_panel_to_opposite_dock, open_panel_in_dock,
        reconcile_image_selection_layout, redock_panel, redock_panel_to, splitter_width_delta,
        toggle_panel_in_dock,
    };
    use crate::state::ActivePanel;

    #[test]
    fn default_dock_assignments_match_panel_categories() {
        assert_eq!(
            default_dock_for_panel(ActivePanel::Navigation),
            PaneDockSide::Left
        );
        assert_eq!(
            default_dock_for_panel(ActivePanel::Styles),
            PaneDockSide::Right
        );
        assert_eq!(
            default_dock_for_panel(ActivePanel::StyleInspector),
            PaneDockSide::Right
        );
        assert_eq!(
            default_dock_for_panel(ActivePanel::Comments),
            PaneDockSide::Right
        );
        assert_eq!(
            default_dock_for_panel(ActivePanel::Reviewing),
            PaneDockSide::Right
        );
        assert_eq!(
            default_dock_for_panel(ActivePanel::VersionHistory),
            PaneDockSide::Right
        );
        assert_eq!(
            default_dock_for_panel(ActivePanel::ImageSettings),
            PaneDockSide::Right
        );
    }

    #[test]
    fn dual_side_panes_allow_simultaneous_left_and_right_without_clobbering_or_duplicates() {
        let mut layout = PaneDockLayout::default();

        assert!(toggle_panel_in_dock(
            &mut layout,
            ActivePanel::Navigation,
            None
        ));
        assert_eq!(layout.left, ActivePanel::Navigation);
        assert_eq!(layout.right, ActivePanel::None);

        assert!(toggle_panel_in_dock(
            &mut layout,
            ActivePanel::Comments,
            None
        ));
        assert_eq!(layout.left, ActivePanel::Navigation);
        assert_eq!(layout.right, ActivePanel::Comments);
        assert!(layout.contains(ActivePanel::Navigation));
        assert!(layout.contains(ActivePanel::Comments));

        // Moving Comments to Left clears Right without duplicating Comments.
        assert!(move_panel_to_opposite_dock(
            &mut layout,
            PaneDockSide::Right
        ));
        assert_eq!(layout.left, ActivePanel::Comments);
        assert_eq!(layout.right, ActivePanel::None);
        assert_eq!(
            layout.location_of(ActivePanel::Comments),
            Some(PaneLocation::Docked(PaneDockSide::Left))
        );
    }

    #[test]
    fn image_selection_auto_open_and_restore_preserves_left_navigation() {
        let mut layout = PaneDockLayout::default();
        open_panel_in_dock(&mut layout, ActivePanel::Navigation, PaneDockSide::Left);
        open_panel_in_dock(&mut layout, ActivePanel::Styles, PaneDockSide::Right);
        let mut last_img = None;
        let mut before_img = None;
        let img1 = Some(NodeId(42));
        let img2 = Some(NodeId(99));

        assert!(reconcile_image_selection_layout(
            &mut layout,
            &mut last_img,
            &mut before_img,
            img1
        ));
        assert_eq!(layout.left, ActivePanel::Navigation);
        assert_eq!(layout.right, ActivePanel::ImageSettings);
        assert_eq!(before_img, Some(ActivePanel::Styles));

        // Manual close of Right ImageSettings stays closed on same selection while Left stays open.
        assert_eq!(
            close_dock(&mut layout, PaneDockSide::Right),
            ActivePanel::ImageSettings
        );
        assert_eq!(layout.left, ActivePanel::Navigation);
        assert!(!reconcile_image_selection_layout(
            &mut layout,
            &mut last_img,
            &mut before_img,
            img1
        ));
        assert_eq!(layout.right, ActivePanel::None);

        // Selecting a different image re-opens ImageSettings and preserves remembered Styles.
        assert!(reconcile_image_selection_layout(
            &mut layout,
            &mut last_img,
            &mut before_img,
            img2
        ));
        assert_eq!(layout.left, ActivePanel::Navigation);
        assert_eq!(layout.right, ActivePanel::ImageSettings);

        // Deselecting restores Styles on Right without disturbing Left Navigation.
        assert!(reconcile_image_selection_layout(
            &mut layout,
            &mut last_img,
            &mut before_img,
            None
        ));
        assert_eq!(layout.left, ActivePanel::Navigation);
        assert_eq!(layout.right, ActivePanel::Styles);
        assert_eq!(before_img, None);
    }

    #[test]
    fn side_pane_resize_clamps_widths_preserves_min_canvas_and_roundtrips_detach_redock() {
        assert!(size_of::<ActivePanel>() <= 4);

        let (l, r) = clamp_dual_pane_widths(650.0, 120.0, 1400.0);
        assert!((l - MAX_PANE_WIDTH_PX).abs() < 1e-4);
        assert!((r - MIN_PANE_WIDTH_PX).abs() < 1e-4);

        let (nl, nr) = clamp_dual_pane_widths(420.0, 420.0, 700.0);
        assert!((MIN_PANE_WIDTH_PX..=MAX_PANE_WIDTH_PX).contains(&nl));
        assert!((MIN_PANE_WIDTH_PX..=MAX_PANE_WIDTH_PX).contains(&nr));
        assert!(700.0 - nl - nr >= MIN_CANVAS_WIDTH_PX - 1e-4);

        let (nl_nan, nr_inf) = clamp_dual_pane_widths(f32::NAN, f32::INFINITY, 1280.0);
        assert!((nl_nan - DEFAULT_PANE_WIDTH_PX).abs() < 1e-4);
        assert!((nr_inf - DEFAULT_PANE_WIDTH_PX).abs() < 1e-4);

        assert!((clamp_single_pane_width(500.0, 600.0) - 360.0).abs() < 1e-4);

        assert_detach_drag_resize_and_redock();
    }

    fn assert_detach_drag_resize_and_redock() {
        let mut layout = PaneDockLayout::default();
        assert!(toggle_panel_in_dock(&mut layout, ActivePanel::Styles, None));
        assert!(detach_panel(
            &mut layout,
            PaneDockSide::Right,
            (1200.0, 800.0)
        ));
        assert_eq!(layout.right, ActivePanel::None);
        {
            let detached = layout.detached.as_mut().expect("detached state");
            assert_eq!(detached.panel, ActivePanel::Styles);
            assert_eq!(detached.previous_dock, PaneDockSide::Right);
            detached.drag_by((5000.0, -400.0), (1200.0, 800.0));
            assert!(detached.origin_px().0 + detached.width_px() <= 1200.0);
            assert!(detached.origin_px().1 >= 0.0);
            detached.resize_to(900.0, 900.0, (1200.0, 800.0));
            assert!(detached.width_px() <= MAX_PANE_WIDTH_PX);
            assert!(detached.height_px() <= 800.0);
        }
        assert_eq!(redock_panel(&mut layout), Some(PaneDockSide::Right));
        assert_eq!(layout.right, ActivePanel::Styles);
        assert!(layout.detached.is_none());
    }

    #[test]
    fn rtl_mirroring_and_splitter_drag_signs_behave_consistently() {
        assert_eq!(
            mirror_dock_side(PaneDockSide::Left, false),
            PaneDockSide::Left
        );
        assert_eq!(
            mirror_dock_side(PaneDockSide::Right, false),
            PaneDockSide::Right
        );
        assert_eq!(
            mirror_dock_side(PaneDockSide::Left, true),
            PaneDockSide::Right
        );
        assert_eq!(
            mirror_dock_side(PaneDockSide::Right, true),
            PaneDockSide::Left
        );

        assert!(splitter_width_delta(PaneDockSide::Left, 40.0, false) > 0.0);
        assert!(splitter_width_delta(PaneDockSide::Right, -40.0, false) > 0.0);
        assert!(splitter_width_delta(PaneDockSide::Left, -40.0, true) > 0.0);
        assert!(splitter_width_delta(PaneDockSide::Right, 40.0, true) > 0.0);

        let ltr_left =
            build_dock_context_menu_entries(PaneLocation::Docked(PaneDockSide::Left), false);
        assert_eq!(
            ltr_left[0].action,
            DockContextAction::DockAt(PaneDockSide::Left)
        );
        assert!(ltr_left[0].checked && !ltr_left[0].enabled);
        assert!(ltr_left[1].enabled && !ltr_left[1].checked);
        assert_eq!(ltr_left[2].action, DockContextAction::UndockFloating);
        assert_eq!(ltr_left[3].action, DockContextAction::ClosePane);

        // In RTL, logical Left dock sits visually on the Right (`dockRight` checked, `dockLeft` moves to logical Right).
        let rtl_left =
            build_dock_context_menu_entries(PaneLocation::Docked(PaneDockSide::Left), true);
        assert_eq!(
            rtl_left[0].action,
            DockContextAction::DockAt(PaneDockSide::Right)
        );
        assert!(rtl_left[0].enabled && !rtl_left[0].checked);
        assert_eq!(
            rtl_left[1].action,
            DockContextAction::DockAt(PaneDockSide::Left)
        );
        assert!(rtl_left[1].checked && !rtl_left[1].enabled);
    }

    #[test]
    fn dock_layout_sanitization_resizing_and_move_roundtrips_hold() {
        let mut layout = PaneDockLayout {
            left: ActivePanel::Navigation,
            right: ActivePanel::Navigation,
            left_width_px: 80.0,
            right_width_px: 900.0,
            detached: Some(DetachedPaneState::from_origin_and_size(
                ActivePanel::Navigation,
                (-50.0, f32::NAN),
                999.0,
                50.0,
                PaneDockSide::Left,
            )),
        }
        .sanitized();
        assert_eq!(layout.left, ActivePanel::Navigation);
        assert_eq!(layout.right, ActivePanel::None);
        assert!(layout.detached.is_none());
        assert!((layout.left_width_px - MIN_PANE_WIDTH_PX).abs() < 1e-4);
        assert!((layout.right_width_px - MAX_PANE_WIDTH_PX).abs() < 1e-4);

        let (eff_l, eff_r) = layout.effective_widths(900.0);
        assert!((eff_l - MIN_PANE_WIDTH_PX).abs() < 1e-4);
        assert!((eff_r - 0.0).abs() < 1e-4);

        layout.right = ActivePanel::Reviewing;
        layout.resize_dock(PaneDockSide::Left, 480.0, 900.0);
        let (both_l, both_r) = layout.effective_widths(900.0);
        assert!(
            900.0 - DOCK_SPLITTER_WIDTH_PX * 2.0 - both_l - both_r >= MIN_CANVAS_WIDTH_PX - 1e-4
        );
        layout.reset_dock_width(PaneDockSide::Left);
        assert!((layout.left_width_px - DEFAULT_PANE_WIDTH_PX).abs() < 1e-4);

        assert_custom_bounds_redock_and_close(&mut layout);
    }

    fn assert_custom_bounds_redock_and_close(layout: &mut PaneDockLayout) {
        let custom_bounds = DetachedWindowBounds::new(
            100.0,
            120.0,
            DEFAULT_DETACHED_WIDTH_PX,
            DEFAULT_DETACHED_HEIGHT_PX,
        );
        assert!(detach_panel_with_bounds(
            layout,
            PaneDockSide::Right,
            Some(custom_bounds),
            (1280.0, 800.0)
        ));
        assert!(redock_panel_to(layout, PaneDockSide::Left));
        assert_eq!(layout.left, ActivePanel::Reviewing);
        assert!(move_panel_to_dock(
            layout,
            ActivePanel::Reviewing,
            PaneDockSide::Right
        ));
        assert!(detach_panel(layout, PaneDockSide::Right, (1280.0, 800.0)));
        assert!(close_detached(layout).is_some());
        assert!(!close_panel_in_layout(layout, ActivePanel::Reviewing));
        assert!(DetachedWindowBounds::default().sanitized().height_px >= MIN_DETACHED_HEIGHT_PX);
    }

    #[test]
    fn panel_titles_and_empty_layout_noops_behave_safely() {
        use rocx_i18n::{Locale, catalog};

        let cat = catalog(Locale::En);
        for panel in [
            ActivePanel::Navigation,
            ActivePanel::Styles,
            ActivePanel::StyleInspector,
            ActivePanel::Comments,
            ActivePanel::Reviewing,
            ActivePanel::VersionHistory,
            ActivePanel::ImageSettings,
            ActivePanel::TableSettings,
        ] {
            assert!(!super::panel_title(panel, cat).trim().is_empty());
        }
        assert!(super::panel_title(ActivePanel::None, cat).is_empty());

        let mut layout = PaneDockLayout::default();
        assert_eq!(layout.primary_active_panel(), ActivePanel::None);
        assert_eq!(layout.location_of(ActivePanel::None), None);
        assert!(!toggle_panel_in_dock(&mut layout, ActivePanel::None, None));
        assert!(!move_panel_to_opposite_dock(
            &mut layout,
            PaneDockSide::Left
        ));
        assert!(!move_panel_to_dock(
            &mut layout,
            ActivePanel::None,
            PaneDockSide::Left
        ));
        assert_eq!(redock_panel(&mut layout), None);
        assert!(!redock_panel_to(&mut layout, PaneDockSide::Left));
        assert!(!super::detach_specific_panel(
            &mut layout,
            ActivePanel::Comments,
            None,
            (1200.0, 800.0)
        ));
    }

    #[test]
    fn detached_reopen_viewport_clamping_and_context_menu_edge_cases() {
        // Open Left + Right, detach Left, then detach Right (auto-redocks Left cleanly).
        let mut layout = PaneDockLayout::default();
        open_panel_in_dock(&mut layout, ActivePanel::Navigation, PaneDockSide::Left);
        open_panel_in_dock(&mut layout, ActivePanel::Comments, PaneDockSide::Right);
        assert!(super::detach_specific_panel(
            &mut layout,
            ActivePanel::Navigation,
            None,
            (1200.0, 800.0)
        ));
        assert_eq!(layout.left, ActivePanel::None);
        assert!(layout.detached.is_some());
        assert!(detach_panel(
            &mut layout,
            PaneDockSide::Right,
            (1200.0, 800.0)
        ));
        assert_eq!(layout.left, ActivePanel::Navigation);
        assert_eq!(
            layout.detached.map(|d| d.panel),
            Some(ActivePanel::Comments)
        );
        assert_eq!(layout.primary_active_panel(), ActivePanel::Navigation);

        // Same-dock detach (`previous_dock == Right`): Reviewing moves to Detached while Comments
        // restores cleanly into Right instead of being cleared.
        open_panel_in_dock(&mut layout, ActivePanel::Reviewing, PaneDockSide::Right);
        assert!(detach_panel(
            &mut layout,
            PaneDockSide::Right,
            (1200.0, 800.0)
        ));
        assert_eq!(layout.right, ActivePanel::Comments);
        assert_eq!(
            layout.detached.map(|d| d.panel),
            Some(ActivePanel::Reviewing)
        );

        // Toggle off a detached panel directly.
        assert!(!toggle_panel_in_dock(
            &mut layout,
            ActivePanel::Reviewing,
            None
        ));
        assert!(layout.detached.is_none());

        assert_viewport_clamping_and_detached_menu();
    }

    fn assert_viewport_clamping_and_detached_menu() {
        // Single-dock effective width and tiny viewport clamping.
        let (_, eff_only_right) = PaneDockLayout {
            right: ActivePanel::Styles,
            right_width_px: 520.0,
            ..PaneDockLayout::default()
        }
        .effective_widths(600.0);
        assert!(eff_only_right <= 600.0 - MIN_CANVAS_WIDTH_PX - DOCK_SPLITTER_WIDTH_PX + 1e-4);

        let tiny_bounds = DetachedWindowBounds::new(f32::NAN, f32::INFINITY, 50.0, 1000.0)
            .clamp_to_viewport((260.0, 240.0));
        assert!(tiny_bounds.x_px >= 0.0 && tiny_bounds.y_px >= 0.0);
        assert!(tiny_bounds.x_px + tiny_bounds.width_px <= 260.0);
        assert!(tiny_bounds.y_px + tiny_bounds.height_px <= 240.0);

        // Context menu in Detached state disables UndockFloating.
        let det_menu = build_dock_context_menu_entries(PaneLocation::Detached, false);
        assert!(det_menu[0].enabled && det_menu[1].enabled);
        assert!(det_menu[2].checked && !det_menu[2].enabled);
        assert!(det_menu[3].enabled);
    }

    #[test]
    fn image_detached_and_manual_override_reconciliation_edge_cases() {
        // ImageSettings Detached still cleans up without disturbing Left Navigation.
        let mut img_layout = PaneDockLayout::default();
        open_panel_in_dock(&mut img_layout, ActivePanel::Navigation, PaneDockSide::Left);
        open_panel_in_dock(&mut img_layout, ActivePanel::Styles, PaneDockSide::Right);
        let mut last_img = None;
        let mut before_img = None;
        assert!(reconcile_image_selection_layout(
            &mut img_layout,
            &mut last_img,
            &mut before_img,
            Some(NodeId(7))
        ));
        assert!(detach_panel(
            &mut img_layout,
            PaneDockSide::Right,
            (1200.0, 800.0)
        ));
        assert!(reconcile_image_selection_layout(
            &mut img_layout,
            &mut last_img,
            &mut before_img,
            None
        ));
        assert!(img_layout.detached.is_none());
        assert_eq!(img_layout.right, ActivePanel::Styles);
        assert_eq!(img_layout.left, ActivePanel::Navigation);

        // Manual switch to Reviewing while image selected preserves Reviewing on deselect.
        assert!(reconcile_image_selection_layout(
            &mut img_layout,
            &mut last_img,
            &mut before_img,
            Some(NodeId(8))
        ));
        open_panel_in_dock(&mut img_layout, ActivePanel::Reviewing, PaneDockSide::Right);
        assert!(!reconcile_image_selection_layout(
            &mut img_layout,
            &mut last_img,
            &mut before_img,
            None
        ));
        assert_eq!(img_layout.right, ActivePanel::Reviewing);
        assert_eq!(before_img, None);
    }

    #[test]
    fn reconcile_table_caret_layout_opens_respects_manual_close_yields_to_image_and_restores() {
        let mut layout = PaneDockLayout::default();
        open_panel_in_dock(&mut layout, ActivePanel::Navigation, PaneDockSide::Left);
        open_panel_in_dock(&mut layout, ActivePanel::Styles, PaneDockSide::Right);
        let mut tracker = super::TableCaretPanelTracker::default();

        // Entering a table remembers Styles and opens TableSettings on Right dock while Left Navigation stays.
        assert!(super::reconcile_table_caret_layout(
            &mut layout,
            &mut tracker,
            Some(NodeId(42)),
            false
        ));
        assert_eq!(layout.right, ActivePanel::TableSettings);
        assert_eq!(layout.left, ActivePanel::Navigation);
        assert_eq!(tracker.panel_before, Some(ActivePanel::Styles));

        // Selecting an image hides TableSettings cleanly without clearing remembered table context.
        assert!(super::reconcile_table_caret_layout(
            &mut layout,
            &mut tracker,
            Some(NodeId(42)),
            true
        ));
        assert!(!layout.contains(ActivePanel::TableSettings));

        // Deselecting the image inside the same table restores TableSettings.
        assert!(super::reconcile_table_caret_layout(
            &mut layout,
            &mut tracker,
            Some(NodeId(42)),
            false
        ));
        assert_eq!(layout.right, ActivePanel::TableSettings);

        // Manual dismissal keeps TableSettings closed while still inside table 42.
        close_panel_in_layout(&mut layout, ActivePanel::TableSettings);
        tracker.dismissed_table_id = Some(NodeId(42));
        assert!(!super::reconcile_table_caret_layout(
            &mut layout,
            &mut tracker,
            Some(NodeId(42)),
            false
        ));
        assert_ne!(layout.right, ActivePanel::TableSettings);

        // Moving to a different table opens TableSettings again.
        assert!(super::reconcile_table_caret_layout(
            &mut layout,
            &mut tracker,
            Some(NodeId(99)),
            false
        ));
        assert_eq!(layout.right, ActivePanel::TableSettings);

        // Exiting the table restores the previously remembered Styles pane on Right dock.
        assert!(super::reconcile_table_caret_layout(
            &mut layout,
            &mut tracker,
            None,
            false
        ));
        assert_eq!(layout.right, ActivePanel::Styles);
        assert_eq!(layout.left, ActivePanel::Navigation);
    }
}
