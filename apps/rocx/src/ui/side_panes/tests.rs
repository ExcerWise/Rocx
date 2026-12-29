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

    let ltr_left = build_dock_context_menu_entries(PaneLocation::Docked(PaneDockSide::Left), false);
    assert_eq!(
        ltr_left[0].action,
        DockContextAction::DockAt(PaneDockSide::Left)
    );
    assert!(ltr_left[0].checked && !ltr_left[0].enabled);
    assert!(ltr_left[1].enabled && !ltr_left[1].checked);
    assert_eq!(ltr_left[2].action, DockContextAction::UndockFloating);
    assert_eq!(ltr_left[3].action, DockContextAction::ClosePane);

    // In RTL, logical Left dock sits visually on the Right (`dockRight` checked, `dockLeft` moves to logical Right).
    let rtl_left = build_dock_context_menu_entries(PaneLocation::Docked(PaneDockSide::Left), true);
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
    assert!(900.0 - DOCK_SPLITTER_WIDTH_PX * 2.0 - both_l - both_r >= MIN_CANVAS_WIDTH_PX - 1e-4);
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

#[test]
fn side_pane_widths_and_scroll_padding_account_for_scrollbar_gutter() {
    use super::{
        DEFAULT_DETACHED_WIDTH_PX, DEFAULT_PANE_WIDTH_PX, MAX_PANE_WIDTH_PX, MIN_PANE_WIDTH_PX,
        SIDE_PANE_SCROLLBAR_GUTTER_PX, side_pane_scroll_padding_right_px,
    };

    assert!(
        (SIDE_PANE_SCROLLBAR_GUTTER_PX
            - f32::from(gpui_kit::component::scroll::Scrollbar::width()))
        .abs()
            < 0.01
    );
    assert!((MIN_PANE_WIDTH_PX - (200.0 + SIDE_PANE_SCROLLBAR_GUTTER_PX)).abs() < 1e-4);
    assert!((MAX_PANE_WIDTH_PX - (520.0 + SIDE_PANE_SCROLLBAR_GUTTER_PX)).abs() < 1e-4);
    assert!((DEFAULT_PANE_WIDTH_PX - (280.0 + SIDE_PANE_SCROLLBAR_GUTTER_PX)).abs() < 1e-4);
    assert!((DEFAULT_DETACHED_WIDTH_PX - (300.0 + SIDE_PANE_SCROLLBAR_GUTTER_PX)).abs() < 1e-4);

    assert!((side_pane_scroll_padding_right_px(0.0) - 16.0).abs() < 1e-4);
    assert!((side_pane_scroll_padding_right_px(8.0) - 24.0).abs() < 1e-4);
    assert!((side_pane_scroll_padding_right_px(12.0) - 28.0).abs() < 1e-4);
    assert!((side_pane_scroll_padding_right_px(-5.0) - 16.0).abs() < 1e-4);
    assert!((side_pane_scroll_padding_right_px(f32::NAN) - 16.0).abs() < 1e-4);
    assert!((side_pane_scroll_padding_right_px(f32::INFINITY) - 16.0).abs() < 1e-4);
    assert!((side_pane_scroll_padding_right_px(f32::NEG_INFINITY) - 16.0).abs() < 1e-4);
}

#[test]
fn edition_side_panel_defaults_to_right_dock_with_title() {
    assert_eq!(
        default_dock_for_panel(ActivePanel::EditionSidePanel),
        PaneDockSide::Right
    );
    let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
    assert_eq!(
        super::panel_title(ActivePanel::EditionSidePanel, cat),
        "Smart Document"
    );
    let mut layout = PaneDockLayout::default();
    open_panel_in_dock(
        &mut layout,
        ActivePanel::EditionSidePanel,
        PaneDockSide::Right,
    );
    assert_eq!(layout.right, ActivePanel::EditionSidePanel);
    assert!(layout.contains(ActivePanel::EditionSidePanel));
}

#[test]
fn redaction_pane_is_not_displaced_by_contextual_table_or_image_panes() {
    let mut layout = PaneDockLayout::default();
    open_panel_in_dock(&mut layout, ActivePanel::Redaction, PaneDockSide::Right);
    assert_eq!(layout.right, ActivePanel::Redaction);

    let mut table_tracker = super::TableCaretPanelTracker::default();
    assert!(!super::reconcile_table_caret_layout(
        &mut layout,
        &mut table_tracker,
        Some(NodeId(42)),
        false,
    ));
    assert_eq!(layout.right, ActivePanel::Redaction);
    assert!(!layout.contains(ActivePanel::TableSettings));

    let mut last_img = None;
    let mut img_before = None;
    assert!(!reconcile_image_selection_layout(
        &mut layout,
        &mut last_img,
        &mut img_before,
        Some(NodeId(77)),
    ));
    assert_eq!(layout.right, ActivePanel::Redaction);
    assert!(!layout.contains(ActivePanel::ImageSettings));
}
