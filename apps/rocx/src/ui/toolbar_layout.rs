#![forbid(unsafe_code)]

//! Pure toolbar layout customization, Alt+drag reordering, and persistence helpers.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::{LogicalStyledExt as _, POPUP_PRIORITY};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Side, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Bounds, ClickEvent, CursorStyle, FontWeight, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Point, SharedString,
    Styled as _, Window, canvas, deferred, div, point, px,
};
use rocx_commands::{
    CLASSIC_TOOLBARS, DEFAULT_QAT_SLOTS, QAT_CUSTOMIZABLE_SLOTS, RIBBON_TABS, sanitize_qat_slots,
    slot_descriptor,
};
use rocx_i18n::catalog;

use crate::feature_groups::FeatureVisibility;
use crate::ui::slot_widgets::{lucide_15_icon, slot_icon};

/// Maximum number of customizable slots persisted per toolbar.
pub const MAX_SLOTS_PER_TOOLBAR: usize = 64;

/// Map of `toolbar_id -> ordered list of enabled slot IDs`.
pub type ToolbarLayouts = BTreeMap<String, Vec<String>>;

const STANDARD_EXTRA_SLOTS: &[&str] = &[
    "file.saveAs",
    "file.exportPdf",
    "view.printPreview",
    "edit.replace",
    "view.ruler",
    "view.navigationPane",
];

const FORMATTING_EXTRA_SLOTS: &[&str] = &[
    "text.subscript",
    "text.superscript",
    "text.clearFormatting",
    "paragraph.shading",
    "format.font",
    "format.paragraph",
];

/// Returns `true` when `toolbar_id` names a known customizable toolbar.
#[must_use]
pub fn is_known_toolbar_id(toolbar_id: &str) -> bool {
    matches!(
        toolbar_id,
        "standard"
            | "formatting"
            | "reviewing"
            | "qat"
            | "picture"
            | "shape"
            | "headerFooter"
            | "equation"
    )
}

/// Returns the default ordered slot IDs for `toolbar_id`.
#[must_use]
pub fn default_toolbar_slots(toolbar_id: &str) -> Vec<&'static str> {
    if toolbar_id == "qat" {
        return DEFAULT_QAT_SLOTS.to_vec();
    }
    if let Some(tb) = CLASSIC_TOOLBARS.iter().find(|t| t.id == toolbar_id) {
        return tb.slots.to_vec();
    }
    if matches!(
        toolbar_id,
        "picture" | "shape" | "headerFooter" | "equation"
    ) && let Some(tab) = RIBBON_TABS.iter().find(|t| t.id == toolbar_id)
    {
        return tab
            .groups
            .iter()
            .flat_map(|g| g.slots.iter().copied())
            .collect();
    }
    Vec::new()
}

/// Returns all valid candidate slot IDs allowed on `toolbar_id` (deduplicated, deterministic).
#[must_use]
pub fn candidate_toolbar_slots(toolbar_id: &str) -> Vec<&'static str> {
    if toolbar_id == "qat" {
        return QAT_CUSTOMIZABLE_SLOTS.to_vec();
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for id in default_toolbar_slots(toolbar_id) {
        if slot_descriptor(id).is_some() && seen.insert(id) {
            out.push(id);
        }
    }
    let extras: &[&str] = match toolbar_id {
        "standard" => STANDARD_EXTRA_SLOTS,
        "formatting" => FORMATTING_EXTRA_SLOTS,
        _ => &[],
    };
    for &id in extras {
        if slot_descriptor(id).is_some() && seen.insert(id) {
            out.push(id);
        }
    }
    out
}

/// Resolves the active ordered `&'static str` slot IDs for `toolbar_id` from `layouts`,
/// falling back to [`default_toolbar_slots`] when no custom entry exists.
#[must_use]
pub fn resolve_toolbar_slots(toolbar_id: &str, layouts: &ToolbarLayouts) -> Vec<&'static str> {
    let candidates = candidate_toolbar_slots(toolbar_id);
    let Some(custom) = layouts.get(toolbar_id) else {
        return default_toolbar_slots(toolbar_id);
    };
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(custom.len().min(MAX_SLOTS_PER_TOOLBAR));
    for raw in custom {
        let trimmed = raw.trim();
        if let Some(&canonical) = candidates.iter().find(|&&c| c == trimmed)
            && seen.insert(canonical)
        {
            out.push(canonical);
            if out.len() >= MAX_SLOTS_PER_TOOLBAR {
                break;
            }
        }
    }
    out
}

/// Sanitizes persisted `ToolbarLayouts`, dropping unknown toolbars, unknown/duplicate slots,
/// and enforcing [`MAX_SLOTS_PER_TOOLBAR`].
#[must_use]
pub fn sanitize_toolbar_layouts(raw: &ToolbarLayouts) -> ToolbarLayouts {
    let mut clean = ToolbarLayouts::new();
    for (toolbar_id, slots) in raw {
        if !is_known_toolbar_id(toolbar_id) {
            continue;
        }
        let candidates = candidate_toolbar_slots(toolbar_id);
        let mut seen = BTreeSet::new();
        let mut out = Vec::with_capacity(slots.len().min(MAX_SLOTS_PER_TOOLBAR));
        for entry in slots {
            let trimmed = entry.trim();
            if let Some(&canonical) = candidates.iter().find(|&&c| c == trimmed)
                && seen.insert(canonical)
            {
                out.push(canonical.to_owned());
                if out.len() >= MAX_SLOTS_PER_TOOLBAR {
                    break;
                }
            }
        }
        clean.insert(toolbar_id.clone(), out);
    }
    clean
}

/// Synchronizes `layouts["qat"]` with `qat_slots`, removing `"qat"` when matching defaults.
pub fn sync_qat_into_toolbar_layouts(qat_slots: &[String], layouts: &mut ToolbarLayouts) {
    let clean = sanitize_qat_slots(qat_slots);
    let is_default = clean.len() == DEFAULT_QAT_SLOTS.len()
        && clean
            .iter()
            .zip(DEFAULT_QAT_SLOTS.iter())
            .all(|(a, b)| a == b);
    if is_default {
        layouts.remove("qat");
    } else {
        layouts.insert("qat".to_owned(), clean);
    }
}

/// Reconciles loaded `qat_slots` and `toolbar_layouts` so both representations agree.
///
/// Adopts `toolbar_layouts["qat"]` when `qat_slots` is at the built-in default (e.g. omitted
/// from partial JSON); otherwise `qat_slots` wins and `toolbar_layouts["qat"]` is synchronized.
pub fn reconcile_loaded_qat_and_toolbar_layouts(
    qat_slots: &mut Vec<String>,
    layouts: &mut ToolbarLayouts,
) {
    *qat_slots = sanitize_qat_slots(qat_slots);
    *layouts = sanitize_toolbar_layouts(layouts);
    let qat_is_default = qat_slots.len() == DEFAULT_QAT_SLOTS.len()
        && qat_slots
            .iter()
            .zip(DEFAULT_QAT_SLOTS.iter())
            .all(|(a, b)| a == b);
    if qat_is_default && let Some(qat_layout) = layouts.get("qat") {
        *qat_slots = sanitize_qat_slots(qat_layout);
    }
    sync_qat_into_toolbar_layouts(qat_slots, layouts);
}

/// Reorders the slot at `from_idx` to insertion index `to_idx` (`0..=slots.len()`).
///
/// Returns `true` if `slots` was modified.
pub fn reorder_toolbar_slot(slots: &mut Vec<String>, from_idx: usize, to_idx: usize) -> bool {
    let len = slots.len();
    if from_idx >= len || to_idx > len {
        return false;
    }
    let target_idx = if to_idx > from_idx {
        to_idx.saturating_sub(1)
    } else {
        to_idx
    };
    if target_idx == from_idx || target_idx >= len {
        return false;
    }
    let item = slots.remove(from_idx);
    slots.insert(target_idx, item);
    true
}

/// Toggles `slot_id` inside `current` (validated against `candidates`), returning the updated list.
#[must_use]
pub fn toggle_toolbar_slot(
    current: &[String],
    candidates: &[&'static str],
    slot_id: &str,
) -> Vec<String> {
    let Some(&canonical) = candidates.iter().find(|&&c| c == slot_id) else {
        return current.to_vec();
    };
    let mut next = current.to_vec();
    if let Some(pos) = next.iter().position(|s| s == canonical) {
        next.remove(pos);
    } else if next.len() < MAX_SLOTS_PER_TOOLBAR {
        next.push(canonical.to_owned());
    }
    next
}

/// Computes the insertion index (`0..=item_bounds.len()`) for `pointer_x` across `item_bounds`,
/// respecting RTL visual ordering.
#[must_use]
pub fn compute_drop_index(item_bounds: &[Bounds<Pixels>], pointer_x: Pixels, rtl: bool) -> usize {
    if item_bounds.is_empty() {
        return 0;
    }
    for (idx, bounds) in item_bounds.iter().enumerate() {
        let mid_x = bounds.origin.x + bounds.size.width * 0.5;
        let before = if rtl {
            pointer_x >= mid_x
        } else {
            pointer_x < mid_x
        };
        if before {
            return idx;
        }
    }
    item_bounds.len()
}

/// Active Alt+click toolbar command drag state owned by `AppWorkspaceView`.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolbarDragState {
    pub toolbar_id: &'static str,
    pub source_slot_id: &'static str,
    pub source_index: usize,
    pub hover_index: usize,
    pub pointer_pos: Point<Pixels>,
}

/// Callback invoked when the user clicks a command in a toolbar's 3-dots customization menu.
pub type ToolbarSlotToggleCallback = Rc<dyn Fn(&'static str, &'static str, &mut Window, &mut App)>;

/// Callback invoked when the user resets a toolbar back to its defaults from the 3-dots menu.
pub type ToolbarResetCallback = Rc<dyn Fn(&'static str, &mut Window, &mut App)>;

/// Callback invoked when the user Alt+clicks a movable toolbar slot to start dragging.
pub type ToolbarDragStartCallback =
    Rc<dyn Fn(&'static str, &'static str, usize, Point<Pixels>, &mut Window, &mut App)>;

/// Window-space bounds recorded for each movable slot per toolbar.
pub type ToolbarItemBoundsMap = Rc<RefCell<BTreeMap<&'static str, Vec<Bounds<Pixels>>>>>;

/// Shared toolbar customization & Alt-drag wiring passed into toolbar renderers.
#[derive(Clone)]
pub struct ToolbarCustomizeCallbacks {
    pub alt_held: bool,
    pub drag_state: Option<ToolbarDragState>,
    pub item_bounds: ToolbarItemBoundsMap,
    pub on_start_drag: ToolbarDragStartCallback,
    pub on_toggle_slot: ToolbarSlotToggleCallback,
    pub on_reset_toolbar: ToolbarResetCallback,
}

/// Ensures `item_bounds` slot vector for `toolbar_id` has length `count` before painting children.
pub fn reset_toolbar_bounds_slot_count(
    map: &ToolbarItemBoundsMap,
    toolbar_id: &'static str,
    count: usize,
) {
    if let Ok(mut guard) = map.try_borrow_mut() {
        let vec = guard.entry(toolbar_id).or_default();
        vec.resize(count, Bounds::default());
    }
}

/// Wraps a rendered movable toolbar slot with bounds recording, Alt-drag grab overlay,
/// and drag source dimming.
pub fn wrap_movable_toolbar_slot(
    element: AnyElement,
    toolbar_id: &'static str,
    slot_id: &'static str,
    idx: usize,
    custom: &ToolbarCustomizeCallbacks,
) -> AnyElement {
    let bounds_map = Rc::clone(&custom.item_bounds);
    let on_start = Rc::clone(&custom.on_start_drag);
    let is_dragging_source = custom
        .drag_state
        .as_ref()
        .is_some_and(|d| d.toolbar_id == toolbar_id && d.source_index == idx);
    let show_overlay = custom.alt_held || custom.drag_state.is_some();

    div()
        .id(SharedString::from(format!(
            "tb-item-{toolbar_id}-{idx}-{slot_id}"
        )))
        .relative()
        .when(is_dragging_source, |d| d.opacity(0.4))
        .child(element)
        .child(
            canvas(
                move |bounds, _, _| {
                    if let Ok(mut guard) = bounds_map.try_borrow_mut()
                        && let Some(vec) = guard.get_mut(toolbar_id)
                        && idx < vec.len()
                    {
                        vec[idx] = bounds;
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
            .size_full(),
        )
        .when(show_overlay, |d| {
            d.child(
                div()
                    .id(SharedString::from(format!(
                        "tb-drag-grab-{toolbar_id}-{idx}"
                    )))
                    .absolute()
                    .inset_0()
                    .cursor(CursorStyle::ClosedHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        move |event: &MouseDownEvent, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                            on_start(toolbar_id, slot_id, idx, event.position, window, cx);
                        },
                    ),
            )
        })
        .into_any_element()
}

/// Renders the vertical accent insertion bar between toolbar items during an active drag.
#[must_use]
pub fn render_toolbar_drop_bar(cx: &App) -> AnyElement {
    div()
        .w(px(2.5))
        .h(px(22.0))
        .rounded_full()
        .bg(cx.theme().primary)
        .into_any_element()
}

/// Placement side for checkmarks in toolbar customization menus.
///
/// Uses [`Side::Right`] so each menu item keeps its command icon on the leading side without
/// shadowing the `.checked(...)` checkmark in `gpui_component::menu::PopupMenu`.
pub(crate) const TOOLBAR_CUSTOMIZE_CHECK_SIDE: Side = Side::Right;

/// Projected entry for a toolbar or Quick Access Toolbar customization menu item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolbarCustomizeMenuItem {
    pub slot_id: &'static str,
    pub label: String,
    pub icon: IconName,
    pub active: bool,
}

/// Builds the ordered customization menu entries for `toolbar_id`, filtered by `vis`.
#[must_use]
pub fn build_toolbar_customize_menu_items(
    toolbar_id: &'static str,
    enabled_slots: &[String],
    locale: rocx_i18n::Locale,
    vis: &FeatureVisibility,
) -> Vec<ToolbarCustomizeMenuItem> {
    let cat = catalog(locale);
    candidate_toolbar_slots(toolbar_id)
        .into_iter()
        .filter(|slot_id| vis.is_slot_visible(slot_id))
        .map(|slot_id| {
            let label = slot_descriptor(slot_id)
                .map_or_else(|| slot_id.to_owned(), |d| cat.translate(d.label_key));
            let active = enabled_slots.iter().any(|s| s == slot_id);
            ToolbarCustomizeMenuItem {
                slot_id,
                label,
                icon: slot_icon(slot_id),
                active,
            }
        })
        .collect()
}

/// Builds a single [`PopupMenuItem`] preserving both the leading icon and the checked state.
#[must_use]
pub(crate) fn build_toolbar_customize_popup_item(
    entry: &ToolbarCustomizeMenuItem,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    PopupMenuItem::new(entry.label.clone())
        .icon(lucide_15_icon(entry.icon))
        .checked(entry.active)
        .on_click(on_click)
}

/// Callback invoked when a single item in a toolbar customization menu is toggled.
pub type ToolbarMenuToggleCallback = Rc<dyn Fn(&'static str, &mut Window, &mut App)>;

/// Callback invoked when the reset action in a toolbar customization menu is clicked.
pub type ToolbarMenuResetCallback = Rc<dyn Fn(&mut Window, &mut App)>;

/// Populates a toolbar customization [`PopupMenu`] with trailing checkmarks and a reset action.
pub(crate) fn populate_toolbar_customize_menu(
    menu: PopupMenu,
    items: &[ToolbarCustomizeMenuItem],
    reset_label: &str,
    on_toggle: &ToolbarMenuToggleCallback,
    on_reset: &ToolbarMenuResetCallback,
) -> PopupMenu {
    let mut menu = menu.check_side(TOOLBAR_CUSTOMIZE_CHECK_SIDE);
    for entry in items {
        let toggle_cb = Rc::clone(on_toggle);
        let sid = entry.slot_id;
        menu = menu.item(build_toolbar_customize_popup_item(
            entry,
            move |_, window, cx| {
                toggle_cb(sid, window, cx);
            },
        ));
    }
    let reset_cb = Rc::clone(on_reset);
    menu.separator().item(
        PopupMenuItem::new(reset_label.to_owned())
            .icon(lucide_15_icon(IconName::RotateCcw))
            .on_click(move |_, window, cx| {
                reset_cb(window, cx);
            }),
    )
}

/// Renders the unmoveable 3-dots (`EllipsisVertical`) customization button at the end of a toolbar.
#[must_use]
pub fn render_toolbar_customize_button(
    toolbar_id: &'static str,
    enabled_slots: &[String],
    locale: rocx_i18n::Locale,
    vis: &FeatureVisibility,
    custom: &ToolbarCustomizeCallbacks,
) -> AnyElement {
    let cat = catalog(locale);
    let items = build_toolbar_customize_menu_items(toolbar_id, enabled_slots, locale, vis);
    let tip = cat.translate("toolbar.customize");
    let reset_label = cat.translate("toolbar.resetDefaults");
    let on_toggle_slot = Rc::clone(&custom.on_toggle_slot);
    let on_reset_toolbar = Rc::clone(&custom.on_reset_toolbar);
    let on_toggle: ToolbarMenuToggleCallback = Rc::new(move |sid, window, cx| {
        on_toggle_slot(toolbar_id, sid, window, cx);
    });
    let on_reset: ToolbarMenuResetCallback = Rc::new(move |window, cx| {
        on_reset_toolbar(toolbar_id, window, cx);
    });

    Button::new(SharedString::from(format!("tb-more-{toolbar_id}")))
        .icon(lucide_15_icon(IconName::EllipsisVertical))
        .small()
        .ghost()
        .tooltip(tip)
        .dropdown_menu(move |menu: PopupMenu, _, _| {
            populate_toolbar_customize_menu(menu, &items, &reset_label, &on_toggle, &on_reset)
        })
        .into_any_element()
}

/// Renders a floating ghost badge near `drag.pointer_pos` while Alt-dragging a toolbar command.
#[must_use]
pub fn render_toolbar_drag_badge(
    drag: &ToolbarDragState,
    locale: rocx_i18n::Locale,
    cx: &App,
) -> AnyElement {
    let cat = catalog(locale);
    let label = slot_descriptor(drag.source_slot_id).map_or_else(
        || drag.source_slot_id.to_owned(),
        |d| cat.translate(d.label_key),
    );
    let pos = point(drag.pointer_pos.x + px(12.0), drag.pointer_pos.y + px(12.0));
    deferred(
        div()
            .absolute()
            .left(pos.x)
            .top(pos.y)
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(cx.theme().primary)
            .bg(cx.theme().popover)
            .shadow_md()
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_1p5()
                    .child(lucide_15_icon(slot_icon(drag.source_slot_id)))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(cx.theme().popover_foreground)
                            .child(label),
                    ),
            ),
    )
    .with_priority(POPUP_PRIORITY)
    .into_any_element()
}

/// Computes the X coordinate (in window pixels) where the 2px vertical drop indicator line should draw.
#[must_use]
pub fn drop_indicator_x(
    item_bounds: &[Bounds<Pixels>],
    hover_index: usize,
    rtl: bool,
) -> Option<Pixels> {
    if item_bounds.is_empty() {
        return None;
    }
    if hover_index < item_bounds.len() {
        let b = item_bounds[hover_index];
        Some(if rtl {
            b.origin.x + b.size.width + px(2.0)
        } else {
            b.origin.x - px(2.0)
        })
    } else {
        let last = item_bounds.last()?;
        Some(if rtl {
            last.origin.x - px(2.0)
        } else {
            last.origin.x + last.size.width + px(2.0)
        })
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::Side;
    use gpui_kit::component::menu::PopupMenuItem;
    use gpui_kit::{Bounds, point, px, size};
    use rocx_i18n::Locale;

    use super::{
        TOOLBAR_CUSTOMIZE_CHECK_SIDE, ToolbarLayouts, build_toolbar_customize_menu_items,
        build_toolbar_customize_popup_item, candidate_toolbar_slots, compute_drop_index,
        default_toolbar_slots, drop_indicator_x, is_known_toolbar_id,
        reconcile_loaded_qat_and_toolbar_layouts, reorder_toolbar_slot, resolve_toolbar_slots,
        sanitize_toolbar_layouts, sync_qat_into_toolbar_layouts, toggle_toolbar_slot,
    };
    use crate::feature_groups::FeatureVisibility;

    #[test]
    fn resolve_and_sanitize_toolbar_layouts_handles_defaults_extras_and_invalid_entries() {
        let empty = ToolbarLayouts::new();
        assert_eq!(
            resolve_toolbar_slots("standard", &empty),
            default_toolbar_slots("standard")
        );
        assert!(candidate_toolbar_slots("standard").contains(&"file.saveAs"));
        assert!(candidate_toolbar_slots("formatting").contains(&"text.superscript"));
        assert!(is_known_toolbar_id("picture"));
        assert!(!is_known_toolbar_id("unknown"));

        let mut raw = ToolbarLayouts::new();
        raw.insert(
            "formatting".to_owned(),
            vec![
                "text.italic".to_owned(),
                "text.bold".to_owned(),
                "text.bold".to_owned(),
                "bogus.slot".to_owned(),
                "text.superscript".to_owned(),
            ],
        );
        raw.insert("bogusToolbar".to_owned(), vec!["file.new".to_owned()]);
        let clean = sanitize_toolbar_layouts(&raw);
        assert!(!clean.contains_key("bogusToolbar"));
        assert_eq!(
            clean.get("formatting").unwrap(),
            &vec![
                "text.italic".to_owned(),
                "text.bold".to_owned(),
                "text.superscript".to_owned(),
            ]
        );
        assert_eq!(
            resolve_toolbar_slots("formatting", &clean),
            vec!["text.italic", "text.bold", "text.superscript"]
        );
    }

    #[test]
    fn reorder_and_toggle_toolbar_slots_behave_deterministically() {
        let mut slots = vec![
            "a".to_owned(),
            "b".to_owned(),
            "c".to_owned(),
            "d".to_owned(),
        ];
        assert!(!reorder_toolbar_slot(&mut slots, 1, 1));
        assert!(!reorder_toolbar_slot(&mut slots, 1, 2));
        assert!(!reorder_toolbar_slot(&mut slots, 9, 0));
        assert!(!reorder_toolbar_slot(&mut slots, 0, 9));

        assert!(reorder_toolbar_slot(&mut slots, 0, 3));
        assert_eq!(slots, vec!["b", "c", "a", "d"]);

        assert!(reorder_toolbar_slot(&mut slots, 3, 0));
        assert_eq!(slots, vec!["d", "b", "c", "a"]);

        let candidates = candidate_toolbar_slots("formatting");
        let toggled_off = toggle_toolbar_slot(
            &["text.bold".to_owned(), "text.italic".to_owned()],
            &candidates,
            "text.bold",
        );
        assert_eq!(toggled_off, vec!["text.italic".to_owned()]);

        let toggled_on = toggle_toolbar_slot(&toggled_off, &candidates, "text.superscript");
        assert_eq!(
            toggled_on,
            vec!["text.italic".to_owned(), "text.superscript".to_owned()]
        );

        let unchanged = toggle_toolbar_slot(&toggled_on, &candidates, "not.a.slot");
        assert_eq!(unchanged, toggled_on);
    }

    #[test]
    fn compute_drop_index_and_indicator_handle_ltr_and_rtl() {
        let bounds = vec![
            Bounds::new(point(px(10.0), px(0.0)), size(px(20.0), px(24.0))),
            Bounds::new(point(px(34.0), px(0.0)), size(px(20.0), px(24.0))),
            Bounds::new(point(px(58.0), px(0.0)), size(px(20.0), px(24.0))),
        ];
        assert_eq!(compute_drop_index(&[], px(20.0), false), 0);
        assert_eq!(compute_drop_index(&bounds, px(5.0), false), 0);
        assert_eq!(compute_drop_index(&bounds, px(25.0), false), 1);
        assert_eq!(compute_drop_index(&bounds, px(90.0), false), 3);
        assert_eq!(drop_indicator_x(&bounds, 0, false), Some(px(8.0)));
        assert_eq!(drop_indicator_x(&bounds, 3, false), Some(px(80.0)));

        let rtl_bounds = vec![
            Bounds::new(point(px(58.0), px(0.0)), size(px(20.0), px(24.0))),
            Bounds::new(point(px(34.0), px(0.0)), size(px(20.0), px(24.0))),
            Bounds::new(point(px(10.0), px(0.0)), size(px(20.0), px(24.0))),
        ];
        assert_eq!(compute_drop_index(&rtl_bounds, px(75.0), true), 0);
        assert_eq!(compute_drop_index(&rtl_bounds, px(48.0), true), 1);
        assert_eq!(compute_drop_index(&rtl_bounds, px(40.0), true), 2);
        assert_eq!(compute_drop_index(&rtl_bounds, px(5.0), true), 3);
        assert!(drop_indicator_x(&rtl_bounds, 0, true).is_some());
        assert!(drop_indicator_x(&rtl_bounds, 3, true).is_some());
    }

    #[test]
    fn toolbar_customize_menu_places_checkmarks_on_right_and_preserves_icon_and_checked_state() {
        assert_eq!(TOOLBAR_CUSTOMIZE_CHECK_SIDE, Side::Right);

        let vis = FeatureVisibility::all_enabled();
        for (toolbar_id, enabled) in [
            ("standard", vec!["file.save".to_owned(), "edit.undo".to_owned()]),
            ("qat", vec!["file.save".to_owned()]),
        ] {
            let items = build_toolbar_customize_menu_items(toolbar_id, &enabled, Locale::En, &vis);
            assert!(!items.is_empty());
            assert!(items.iter().any(|item| item.active));
            assert!(items.iter().any(|item| !item.active));

            for entry in &items {
                assert!(!entry.label.is_empty());
                let expected_active = enabled.iter().any(|s| s == entry.slot_id);
                assert_eq!(entry.active, expected_active);

                let popup_item = build_toolbar_customize_popup_item(entry, |_, _, _| {});
                assert!(matches!(
                    popup_item,
                    PopupMenuItem::Item {
                        icon: Some(_),
                        checked,
                        ref label,
                        ..
                    } if checked == entry.active && label.as_ref() == entry.label
                ));
            }
        }
    }

    #[test]
    fn build_toolbar_customize_menu_items_handles_empty_enabled_unknown_toolbar_and_feature_visibility() {
        let vis = FeatureVisibility::all_enabled();
        let none_enabled = build_toolbar_customize_menu_items("formatting", &[], Locale::En, &vis);
        assert!(!none_enabled.is_empty());
        assert!(none_enabled.iter().all(|item| !item.active));

        assert!(build_toolbar_customize_menu_items("unknown", &[], Locale::En, &vis).is_empty());

        let minimal = FeatureVisibility::minimal();
        assert!(!build_toolbar_customize_menu_items("reviewing", &[], Locale::En, &vis).is_empty());
        assert!(build_toolbar_customize_menu_items("reviewing", &[], Locale::En, &minimal).is_empty());
        let std_minimal =
            build_toolbar_customize_menu_items("standard", &[], Locale::En, &minimal);
        assert!(std_minimal.iter().any(|item| item.slot_id == "file.save"));
    }

    #[test]
    fn sync_and_reconcile_qat_and_toolbar_layouts_handle_defaults_custom_empty_and_stale() {
        let mut layouts = ToolbarLayouts::new();
        let default_vec: Vec<String> = rocx_commands::DEFAULT_QAT_SLOTS
            .iter()
            .map(|s| (*s).to_owned())
            .collect();

        // Syncing default slots removes any stale "qat" entry.
        layouts.insert("qat".to_owned(), vec!["file.save".to_owned()]);
        sync_qat_into_toolbar_layouts(&default_vec, &mut layouts);
        assert!(!layouts.contains_key("qat"));

        // Syncing custom slots writes sanitized order into layouts["qat"].
        sync_qat_into_toolbar_layouts(
            &[
                "text.bold".to_owned(),
                "bogus.slot".to_owned(),
                "file.save".to_owned(),
                "text.bold".to_owned(),
            ],
            &mut layouts,
        );
        assert_eq!(
            layouts.get("qat").unwrap(),
            &vec!["text.bold".to_owned(), "file.save".to_owned()]
        );

        // When qat_slots is still default (e.g. omitted from partial JSON), adopt layouts["qat"].
        let mut qat_from_layout = default_vec.clone();
        reconcile_loaded_qat_and_toolbar_layouts(&mut qat_from_layout, &mut layouts);
        assert_eq!(
            qat_from_layout,
            vec!["text.bold".to_owned(), "file.save".to_owned()]
        );
        assert_eq!(
            layouts.get("qat").unwrap(),
            &vec!["text.bold".to_owned(), "file.save".to_owned()]
        );

        // Explicit custom qat_slots wins over stale layouts["qat"].
        let mut custom_qat = vec!["edit.undo".to_owned(), "text.italic".to_owned()];
        reconcile_loaded_qat_and_toolbar_layouts(&mut custom_qat, &mut layouts);
        assert_eq!(
            custom_qat,
            vec!["edit.undo".to_owned(), "text.italic".to_owned()]
        );
        assert_eq!(layouts.get("qat").unwrap(), &custom_qat);

        // Explicit empty QAT [] stays empty and syncs to layouts["qat"] = [].
        let mut empty_qat = Vec::new();
        reconcile_loaded_qat_and_toolbar_layouts(&mut empty_qat, &mut layouts);
        assert!(empty_qat.is_empty());
        assert_eq!(layouts.get("qat").unwrap(), &Vec::<String>::new());
    }
}
