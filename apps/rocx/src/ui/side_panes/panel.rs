use super::*;

pub(super) fn finite_or(val: f32, fallback: f32) -> f32 {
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
        | ActivePanel::TableSettings
        | ActivePanel::EditionSidePanel
        | ActivePanel::Zotero
        | ActivePanel::Redaction => PaneDockSide::Right,
    }
}

/// Clamps a single open dock pane width within `[MIN_PANE_WIDTH_PX, MAX_PANE_WIDTH_PX]` while preserving `>= 240.0` canvas px.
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

/// Clamps simultaneous Left and Right pane widths to `[MIN_PANE_WIDTH_PX, MAX_PANE_WIDTH_PX]` while preserving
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

pub(super) fn resolve_initial_detached_bounds(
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

pub(super) fn open_image_settings_on_right(
    layout: &mut PaneDockLayout,
    panel_before: &mut Option<ActivePanel>,
    always_record_before: bool,
) -> bool {
    if layout.contains(ActivePanel::ImageSettings) || layout.contains(ActivePanel::Redaction) {
        return false;
    }
    if always_record_before || panel_before.is_none() {
        *panel_before = Some(layout.right);
    }
    open_panel_in_dock(layout, ActivePanel::ImageSettings, PaneDockSide::Right);
    true
}

pub(super) fn restore_panel_after_image_deselect(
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

pub(super) fn is_non_contextual_panel(panel: ActivePanel) -> bool {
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
    if layout.contains(ActivePanel::TableSettings)
        || layout.contains(ActivePanel::ImageSettings)
        || layout.contains(ActivePanel::Redaction)
    {
        return false;
    }
    if tracker.panel_before.is_none() && is_non_contextual_panel(layout.right) {
        tracker.panel_before = Some(layout.right);
    }
    open_panel_in_dock(layout, ActivePanel::TableSettings, PaneDockSide::Right);
    true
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

pub(super) fn render_detached_resize_grip(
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

pub(super) fn render_panel_body(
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
        ActivePanel::EditionSidePanel => {
            Some(crate::ui::edition_side_pane::render_edition_side_pane_body(
                props.edition_side_pane,
                cx,
            ))
        }
        ActivePanel::Zotero => Some(crate::ui::zotero_pane::render_zotero_pane_body(
            props.zotero_pane,
            cat,
            cx,
        )),
        ActivePanel::Redaction => Some(crate::ui::redaction_pane::render_redaction_pane_body(
            props.redaction_pane,
            cat,
            cx,
        )),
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
        ActivePanel::EditionSidePanel => "Smart Document".to_owned(),
        ActivePanel::Zotero => cat.translate("desktop.zoteroPane"),
        ActivePanel::Redaction => cat.translate("dialogs.redaction.paneTitle"),
    }
}

pub(super) fn render_slot_header(ctx: &SlotHeaderContext<'_>, cx: &App) -> AnyElement {
    let tokens = ctx.pane_props.tokens;
    let title = if ctx.panel == ActivePanel::EditionSidePanel {
        ctx.pane_props
            .edition_side_pane
            .descriptor
            .map(|d| d.title.clone())
            .unwrap_or_else(|| panel_title(ctx.panel, ctx.cat))
    } else {
        panel_title(ctx.panel, ctx.cat)
    };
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

pub(super) fn render_slot_header_controls(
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

pub(super) fn attach_dock_context_menu<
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

pub(super) fn build_popup_menu_from_entries(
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
