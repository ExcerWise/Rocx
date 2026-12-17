//! Mode 2 Chrome: Classic Word 2010 Menus & Toolbars (`Standard`, `Formatting`, `Reviewing`).

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::actions::{Cancel, SelectLeft, SelectRight};
use gpui_kit::base::{LayoutDirection, LogicalStyledExt as _, POPUP_PRIORITY};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, Bounds, ClickEvent, Context, Entity, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Pixels,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    anchored, canvas, deferred, div, point, px,
};
use rocx_commands::{
    CLASSIC_MENUS, CLASSIC_TOOLBARS, ClassicMenuItem, CustomKeymap, EditorSession, THEME_PRESETS,
    ThemePresetInfo, slot_descriptor,
};
use rocx_contracts::{
    AuthorColorIndex, CitationStyle, DocumentViewMode, GridConfig, MarkupFilter, MarkupViewMode,
};
use rocx_i18n::{Locale, catalog};
use serde_json::{Value, json};

use crate::chrome_router::{
    HostChromeRouter, ProjectedClassicMenu, ProjectedClassicMenuItem, ProjectedClassicToolbar,
    ProjectedSlot, classic_menu_visible,
};
use crate::feature_groups::{FeatureGroup, FeatureVisibility};
use crate::keymap_bridge::{popup_menu_item_with_shortcut, shortcut_label_for_slot};
use crate::state::{DesktopChromeState, DocumentWindowState};
use crate::ui::AppWorkspaceView;
use crate::ui::canvas_interaction::is_canvas_read_only;
use crate::ui::help::{
    HELP_PRIORITY_CONTAINER, HELP_PRIORITY_CONTROL, HelpHitRegistry, HelpTarget, wrap_help_target,
};
use crate::ui::keytips::{parse_mnemonic, render_classic_mnemonic_label};
use crate::ui::ribbon::{
    PathCallback, backstage_update_template_payload, filter_recent_files_for_sandbox,
    format_recent_menu_entry,
};
use crate::ui::slot_widgets::{
    BASELINE_STEP_PRESETS_PT, CustomUiDispatcher, GRID_SPACING_PRESETS_PT,
    MasterSubDocOpenCallback, SlotDispatcher, SlotRenderContext, StyleQuickPick,
    active_theme_preset_ids, column_presets, image_color_mode_presets, image_wrap_presets,
    line_numbers_presets, lucide_15_icon, markup_mode_presets, page_color_swatches,
    populate_show_markup_menu, render_crop_mode_pill, render_editor_mode_menu,
    render_master_subdocs_menu_button, render_projected_slot, shading_color_swatches,
    shape_dash_presets, slot_icon, theme_swatch_strip, zoom_presets,
};
use crate::ui::theme::ChromeUiTokens;
use crate::ui::toolbar_layout::{
    ToolbarCustomizeCallbacks, render_toolbar_customize_button, render_toolbar_drop_bar,
    reset_toolbar_bounds_slot_count, resolve_toolbar_slots, wrap_movable_toolbar_slot,
};

/// Callback invoked when the user toggles Classic Standard, Formatting, or Reviewing toolbar visibility.
pub type ToolbarToggleCallback = Rc<dyn Fn(ClassicToolbarKind, &mut Window, &mut App)>;

/// Identifies one of the three toggleable Classic Word 2010 icon toolbars.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClassicToolbarKind {
    Standard = 0,
    Formatting = 1,
    Reviewing = 2,
}

/// Outcome of a keyboard or pointer navigation step on the Classic top menu bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuBarNavOutcome {
    Noop,
    FocusMenu(usize),
    OpenMenu(usize),
    RestoreCanvasFocus,
}

/// Pure navigation/selection state machine for the Classic top menu bar (`Role::MenuBar`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassicMenuBarState {
    pub active_menu: Option<usize>,
    pub focused_menu: Option<usize>,
    pub menu_count: usize,
}

fn visible_classic_menu_count() -> usize {
    CLASSIC_MENUS
        .iter()
        .filter(|menu| classic_menu_visible(menu))
        .count()
}

impl Default for ClassicMenuBarState {
    fn default() -> Self {
        Self {
            active_menu: None,
            focused_menu: None,
            menu_count: visible_classic_menu_count(),
        }
    }
}

impl ClassicMenuBarState {
    /// Updates the menu count and clamps active/focused indices safely.
    pub fn set_menu_count(&mut self, count: usize) {
        self.menu_count = count;
        if count == 0 {
            self.active_menu = None;
            self.focused_menu = None;
            return;
        }
        if let Some(idx) = self.active_menu
            && idx >= count
        {
            self.active_menu = Some(count - 1);
        }
        if let Some(idx) = self.focused_menu
            && idx >= count
        {
            self.focused_menu = Some(count - 1);
        }
    }

    /// Focuses the first menu bar trigger and closes any open dropdown.
    pub fn focus_first(&mut self) -> MenuBarNavOutcome {
        if self.menu_count == 0 {
            return MenuBarNavOutcome::Noop;
        }
        self.active_menu = None;
        self.focused_menu = Some(0);
        MenuBarNavOutcome::FocusMenu(0)
    }

    /// Closes open dropdown and clears focused menu index, requesting focus back on canvas.
    pub fn close_restore_canvas(&mut self) -> MenuBarNavOutcome {
        if self.active_menu.is_none() && self.focused_menu.is_none() {
            return MenuBarNavOutcome::Noop;
        }
        self.active_menu = None;
        self.focused_menu = None;
        MenuBarNavOutcome::RestoreCanvasFocus
    }

    /// Opens menu `idx` when valid.
    pub fn open_menu(&mut self, idx: usize) -> MenuBarNavOutcome {
        if idx >= self.menu_count {
            return MenuBarNavOutcome::Noop;
        }
        self.active_menu = Some(idx);
        self.focused_menu = Some(idx);
        MenuBarNavOutcome::OpenMenu(idx)
    }

    /// Toggles dropdown at `idx` on trigger click.
    pub fn toggle_at(&mut self, idx: usize) -> MenuBarNavOutcome {
        if idx >= self.menu_count {
            return MenuBarNavOutcome::Noop;
        }
        if self.active_menu == Some(idx) {
            return self.close_restore_canvas();
        }
        self.open_menu(idx)
    }

    /// Switches immediately to hovered menu `idx` when any menu is already open.
    pub fn hover_at(&mut self, idx: usize) -> Option<usize> {
        if self.active_menu.is_some() && self.active_menu != Some(idx) && idx < self.menu_count {
            self.active_menu = Some(idx);
            self.focused_menu = Some(idx);
            return Some(idx);
        }
        None
    }

    /// Moves horizontally across the menu bar, wrapping cleanly and mirroring in RTL.
    pub fn move_horizontal(&mut self, visual_delta_ltr: isize, rtl: bool) -> MenuBarNavOutcome {
        if self.menu_count == 0 {
            return MenuBarNavOutcome::Noop;
        }
        let logical_delta = if rtl {
            -visual_delta_ltr
        } else {
            visual_delta_ltr
        };
        let count_isize = isize::try_from(self.menu_count).unwrap_or(1);
        let step_next = |current: usize| -> usize {
            let cur_i = isize::try_from(current).unwrap_or(0);
            let wrapped = (cur_i + logical_delta).rem_euclid(count_isize);
            usize::try_from(wrapped).unwrap_or(0)
        };

        if let Some(cur) = self.active_menu {
            let next = step_next(cur);
            return self.open_menu(next);
        }
        if let Some(cur) = self.focused_menu {
            let next = step_next(cur);
            self.focused_menu = Some(next);
            return MenuBarNavOutcome::FocusMenu(next);
        }
        MenuBarNavOutcome::Noop
    }

    /// Processes a menu bar key press (`escape`, `left`, `right`, `enter`, `space`, `down`, `f10`).
    pub fn handle_key(&mut self, key: &str, rtl: bool) -> MenuBarNavOutcome {
        match key {
            "escape" => self.close_restore_canvas(),
            "left" => self.move_horizontal(-1, rtl),
            "right" => self.move_horizontal(1, rtl),
            "enter" | "space" | "down" => self
                .focused_menu
                .map_or(MenuBarNavOutcome::Noop, |idx| self.open_menu(idx)),
            "f10" => {
                if self.active_menu.is_some() || self.focused_menu.is_some() {
                    self.close_restore_canvas()
                } else {
                    self.focus_first()
                }
            }
            _ => MenuBarNavOutcome::Noop,
        }
    }

    /// Syncs `focused_menu` from live trigger focus (e.g. `Tab` navigation) when no popup is open.
    pub fn sync_live_focus(&mut self, live_focused_idx: Option<usize>) {
        if self.active_menu.is_none() {
            self.focused_menu = live_focused_idx.filter(|&idx| idx < self.menu_count);
        }
    }

    /// Clears stale `focused_menu` when focus leaves the menu bar without an open dropdown.
    ///
    /// Returns `true` when `focused_menu` state changed.
    pub fn clear_stale_focus_on_blur(&mut self, still_focused_idx: Option<usize>) -> bool {
        if self.active_menu.is_some() {
            return false;
        }
        match still_focused_idx {
            Some(idx) if idx < self.menu_count => {
                let changed = self.focused_menu != Some(idx);
                self.focused_menu = Some(idx);
                changed
            }
            _ => self.focused_menu.take().is_some(),
        }
    }

    /// Returns the active popup menu index or, if none is open, the focused trigger index.
    #[must_use]
    pub const fn focused_or_active_index(&self) -> Option<usize> {
        match self.active_menu {
            Some(idx) => Some(idx),
            None => self.focused_menu,
        }
    }
}

/// Returns `true` when a [`ClickEvent`] comes from non-mouse activation (keyboard or UIA Invoke).
#[must_use]
pub const fn should_activate_trigger_on_click(event: &ClickEvent) -> bool {
    !matches!(event, ClickEvent::Mouse(_))
}

/// Right-side padding reserved on scrollable Classic menu items so the 16px overlay scrollbar
/// (`Scrollbar::width()`) never covers labels or keyboard shortcuts.
pub(crate) const CLASSIC_MENU_SCROLLBAR_GUTTER_PX: f32 = 16.0;

/// Vertical fallback offset below `classic-menu-col-*` when trigger bounds are not yet measured
/// (or report non-positive height), clearing the trigger button and `#classic-menu-bar` border.
pub(crate) const CLASSIC_MENU_FALLBACK_OFFSET_Y_PX: f32 = 36.0;

/// Window edge snap margin passed to `Anchored::snap_to_window_with_margin`.
const CLASSIC_MENU_VIEWPORT_SNAP_MARGIN_PX: f32 = 8.0;

/// Vertical attach offset below the menu trigger's bottom edge.
const CLASSIC_MENU_ATTACH_OFFSET_Y_PX: f32 = 2.0;

/// Allowance for `#popup-menu` outer chrome / subpixel rounding outside `#items.max_h(...)`.
const CLASSIC_MENU_OUTER_CHROME_ALLOWANCE_PX: f32 = 2.0;

/// Total vertical reserve below `trigger_bottom_px` so
/// `trigger_bottom + 2.0 + outer_popup_height <= viewport_height - 8.0`.
const CLASSIC_MENU_BELOW_RESERVE_PX: f32 = CLASSIC_MENU_VIEWPORT_SNAP_MARGIN_PX
    + CLASSIC_MENU_ATTACH_OFFSET_Y_PX
    + CLASSIC_MENU_OUTER_CHROME_ALLOWANCE_PX;

/// Resolves the trigger bottom Y coordinate from optional painted bounds, falling back to `68.0`
/// when bounds are absent or have non-positive height.
#[must_use]
pub(crate) fn resolve_trigger_bottom_px(bounds: Option<Bounds<Pixels>>) -> f32 {
    bounds
        .filter(|b| b.size.height > px(0.0))
        .map_or(68.0, |b| f32::from(b.bottom()))
}

/// Live GPUI host state owned by `AppWorkspaceView` for Classic Menu Bar popups and focus.
pub struct ClassicMenuHostState {
    pub bar: ClassicMenuBarState,
    pub bar_focus_handle: FocusHandle,
    pub bar_focus_subscription: Option<Subscription>,
    pub trigger_focus_handles: Vec<FocusHandle>,
    pub trigger_bounds: Vec<Rc<Cell<Option<Bounds<Pixels>>>>>,
    pub open_popup: Option<Entity<PopupMenu>>,
    pub popup_subscription: Option<Subscription>,
    pub suppressed_reopen_menu: Option<usize>,
}

impl ClassicMenuHostState {
    /// Allocates per-menu focus handles and bounds trackers matching visible Classic menus.
    pub fn new(cx: &mut App) -> Self {
        let count = visible_classic_menu_count();
        let bar_focus_handle = cx.focus_handle();
        let trigger_focus_handles = (0..count).map(|_| cx.focus_handle()).collect();
        let trigger_bounds = (0..count).map(|_| Rc::new(Cell::new(None))).collect();
        Self {
            bar: ClassicMenuBarState {
                active_menu: None,
                focused_menu: None,
                menu_count: count,
            },
            bar_focus_handle,
            bar_focus_subscription: None,
            trigger_focus_handles,
            trigger_bounds,
            open_popup: None,
            popup_subscription: None,
            suppressed_reopen_menu: None,
        }
    }

    /// Returns the index of whichever top-level menu trigger currently holds window focus.
    #[must_use]
    pub fn live_focused_trigger(&self, window: &Window) -> Option<usize> {
        self.trigger_focus_handles
            .iter()
            .position(|handle| handle.is_focused(window))
    }

    /// Reconciles `bar.focused_menu` against live window focus when no popup is open.
    pub fn sync_live_focus_in_window(&mut self, window: &Window) {
        let live = self.live_focused_trigger(window);
        self.bar.sync_live_focus(live);
    }

    /// Clears stale focus state when focus leaves the menu bar without an active popup.
    pub fn clear_stale_focus_on_blur(&mut self, window: &Window) -> bool {
        let still_focused = self.live_focused_trigger(window);
        self.bar.clear_stale_focus_on_blur(still_focused)
    }

    /// Clears any open popup entity and subscription, resetting menu bar state.
    pub fn clear_popup(&mut self) {
        self.open_popup = None;
        self.popup_subscription = None;
        self.bar.active_menu = None;
        self.bar.focused_menu = None;
    }

    /// Returns `true` when the mouse cursor is currently inside menu trigger `idx`.
    #[must_use]
    pub fn trigger_contains_mouse(&self, idx: usize, window: &Window) -> bool {
        let pos = window.mouse_position();
        self.trigger_bounds
            .get(idx)
            .and_then(|cell| cell.get())
            .is_some_and(|bounds| bounds.contains(&pos))
    }

    /// Returns the measured bottom Y coordinate of trigger `idx` in window coordinates,
    /// falling back to `68.0` when bounds have not yet been painted or have zero height.
    #[must_use]
    pub fn trigger_bottom_px(&self, idx: usize) -> f32 {
        resolve_trigger_bottom_px(self.trigger_bounds.get(idx).and_then(|cell| cell.get()))
    }
}

/// Inputs passed into `render_classic_chrome` for Mode 2 rendering.
pub struct ClassicChromeProps<'a> {
    pub state: &'a DocumentWindowState,
    pub menu_host: &'a ClassicMenuHostState,
    pub slot_ctx: &'a SlotRenderContext<'a>,
    pub tokens: ChromeUiTokens,
    pub show_mnemonics: bool,
    pub toolbar_custom: Option<&'a ToolbarCustomizeCallbacks>,
    pub help_registry: Option<&'a HelpHitRegistry>,
    pub on_open_master_subdoc: MasterSubDocOpenCallback,
}

/// Captured immutable context used to build a `PopupMenu` for one Classic top menu.
#[derive(Clone)]
pub(crate) struct ClassicMenuBuildData {
    pub locale: Locale,
    pub zoom: f64,
    pub styles: Vec<StyleQuickPick>,
    pub active_style_id: Option<String>,
    pub citation_style: CitationStyle,
    pub active_color_scheme: Option<&'static str>,
    pub active_font_scheme: Option<&'static str>,
    pub markup_mode: MarkupViewMode,
    pub markup_filter: MarkupFilter,
    pub grid_config: GridConfig,
    pub reviewers: Vec<String>,
    pub author_colors: BTreeMap<String, AuthorColorIndex>,
    pub recent_files: Vec<PathBuf>,
    pub personal_templates: Vec<PathBuf>,
    pub show_standard: bool,
    pub show_formatting: bool,
    pub show_reviewing: bool,
    pub manage_styles_label: String,
    pub manage_styles_enabled: bool,
    pub toolbars_label: String,
    pub toolbar_standard_label: String,
    pub toolbar_formatting_label: String,
    pub toolbar_reviewing_label: String,
    pub recent_label: String,
    pub save_template_label: String,
    pub browse_label: String,
    pub update_template_payload: Option<Value>,
    pub custom_shortcuts: CustomKeymap,
    pub feature_visibility: FeatureVisibility,
    pub scrollbar_gutter_px: f32,
    pub on_slot: SlotDispatcher,
    pub on_save_as_template: CustomUiDispatcher,
    pub on_open_recent: PathCallback,
    pub on_new_from_template_path: PathCallback,
    pub on_toggle_toolbar: ToolbarToggleCallback,
    pub on_open_color_picker: Option<crate::ui::dialogs::color_picker::ColorPickerDispatcher>,
}

/// Borrowed workspace slices passed into [`ClassicMenuBuildData::from_workspace`].
pub(crate) struct ClassicMenuWorkspaceInputs<'a> {
    pub state: &'a DocumentWindowState,
    pub styles: &'a [StyleQuickPick],
    pub active_style_id: Option<&'a str>,
    pub recent_files: Option<&'a [PathBuf]>,
    pub personal_templates: &'a [PathBuf],
    pub reviewers: &'a [String],
    pub author_colors: &'a BTreeMap<String, AuthorColorIndex>,
}

impl ClassicMenuBuildData {
    /// Captures localized labels, review filters, recent/template lists, and callbacks from workspace state.
    pub(crate) fn from_workspace(
        inputs: ClassicMenuWorkspaceInputs<'_>,
        callbacks: ClassicMenuCallbacks,
    ) -> Self {
        let state = inputs.state;
        let locale = state.session.locale();
        let cat = catalog(locale);
        let recent_files = match inputs.recent_files {
            Some(pre_filtered) => pre_filtered.to_vec(),
            None => filter_recent_files_for_sandbox(
                &state.settings.recent_files,
                state.session.sandbox(),
            ),
        };
        let update_template_payload =
            backstage_update_template_payload(&state.profile, state.session.sandbox());
        let (active_color_scheme, active_font_scheme) =
            active_theme_preset_ids(state.session.package());
        Self {
            locale,
            zoom: state.session.zoom(),
            styles: inputs.styles.to_vec(),
            active_style_id: inputs.active_style_id.map(str::to_owned),
            citation_style: rocx_store::read_bibliography_from_package(state.session.package())
                .selected_style,
            active_color_scheme,
            active_font_scheme,
            markup_mode: state.session.markup_mode(),
            markup_filter: state.session.markup_filter().clone(),
            grid_config: state.session.grid_config().sanitized(),
            reviewers: inputs.reviewers.to_vec(),
            author_colors: inputs.author_colors.clone(),
            recent_files,
            personal_templates: inputs.personal_templates.to_vec(),
            show_standard: state.chrome.show_classic_standard_toolbar,
            show_formatting: state.chrome.show_classic_formatting_toolbar,
            show_reviewing: state.chrome.show_classic_reviewing_toolbar,
            manage_styles_label: cat.translate("stylesDialog.manageStyles"),
            manage_styles_enabled: HostChromeRouter::slot_state(
                &state.session,
                &state.chrome,
                "styles.manage",
            )
            .enabled,
            toolbars_label: cat.translate("classicMenu.toolbars"),
            toolbar_standard_label: cat.translate("classicMenu.toolbarStandard"),
            toolbar_formatting_label: cat.translate("classicMenu.toolbarFormatting"),
            toolbar_reviewing_label: cat.translate("classicToolbar.reviewing"),
            recent_label: cat.translate("desktop.recentFiles"),
            save_template_label: cat.translate("desktop.saveAsTemplate"),
            browse_label: cat.translate("desktop.browse"),
            update_template_payload: Some(update_template_payload),
            custom_shortcuts: state.settings.custom_shortcuts.clone(),
            feature_visibility: state.chrome.feature_visibility,
            scrollbar_gutter_px: 0.0,
            on_slot: callbacks.on_slot,
            on_save_as_template: callbacks.on_save_as_template,
            on_open_recent: callbacks.on_open_recent,
            on_new_from_template_path: callbacks.on_new_from_template_path,
            on_toggle_toolbar: callbacks.on_toggle_toolbar,
            on_open_color_picker: callbacks.on_open_color_picker,
        }
    }
}

/// Grouped callbacks needed when building Classic dropdown menus (`<= 7` fn arguments).
pub(crate) struct ClassicMenuCallbacks {
    pub on_slot: SlotDispatcher,
    pub on_save_as_template: CustomUiDispatcher,
    pub on_open_recent: PathCallback,
    pub on_new_from_template_path: PathCallback,
    pub on_toggle_toolbar: ToolbarToggleCallback,
    pub on_open_color_picker: Option<crate::ui::dialogs::color_picker::ColorPickerDispatcher>,
}

/// Projects all visible Classic Word 2010 dropdown menus strictly from `CLASSIC_MENUS`.
#[must_use]
pub fn visible_classic_menus(
    session: &EditorSession,
    chrome: &DesktopChromeState,
) -> Vec<ProjectedClassicMenu> {
    HostChromeRouter::project_classic_menus(session, chrome)
}

/// Projects visible Classic Word 2010 toolbars strictly from `CLASSIC_TOOLBARS` and visibility flags.
#[must_use]
pub fn visible_classic_toolbars(
    session: &EditorSession,
    chrome: &DesktopChromeState,
) -> Vec<ProjectedClassicToolbar> {
    HostChromeRouter::project_visible_classic_toolbars(session, chrome)
}

/// Toggles visibility of `Standard`, `Formatting`, or `Reviewing` toolbar and persists choice to `settings.json`.
pub fn toggle_classic_toolbar_visibility(
    state: &mut DocumentWindowState,
    toolbar: ClassicToolbarKind,
) -> bool {
    let new_visible = match toolbar {
        ClassicToolbarKind::Standard => {
            state.chrome.show_classic_standard_toolbar =
                !state.chrome.show_classic_standard_toolbar;
            state.chrome.show_classic_standard_toolbar
        }
        ClassicToolbarKind::Formatting => {
            state.chrome.show_classic_formatting_toolbar =
                !state.chrome.show_classic_formatting_toolbar;
            state.chrome.show_classic_formatting_toolbar
        }
        ClassicToolbarKind::Reviewing => {
            state.chrome.show_classic_reviewing_toolbar =
                !state.chrome.show_classic_reviewing_toolbar;
            state.chrome.show_classic_reviewing_toolbar
        }
    };
    let _ = state.sync_and_persist_settings();
    new_visible
}

/// Returns all `rocx-i18n` keys referenced by Classic Menus, Submenus, and Toolbars.
#[must_use]
pub fn all_classic_menu_label_keys() -> Vec<&'static str> {
    let mut keys = Vec::new();
    for menu in CLASSIC_MENUS {
        push_unique_key(&mut keys, menu.label_key);
        collect_classic_item_keys(menu.items, &mut keys);
    }
    for tb in CLASSIC_TOOLBARS {
        push_unique_key(&mut keys, tb.label_key);
        for slot_id in tb.slots {
            push_slot_keys(&mut keys, slot_id);
        }
    }
    for extra in [
        "classicMenu.toolbars",
        "classicMenu.toolbarStandard",
        "classicMenu.toolbarFormatting",
        "classicToolbar.reviewing",
        "review.allMarkup",
        "review.simpleMarkup",
        "review.noMarkup",
        "review.original",
        "review.showComments",
        "review.showInsertionsDeletions",
        "review.showFormatting",
        "review.reviewers",
        "reviewers.all",
        "desktop.recentFiles",
        "desktop.saveAsTemplate",
        "desktop.fileNewFromTemplate",
        "desktop.browse",
        "file.startScreen",
        "titleBar.menuBarAriaLabel",
        "stylesDialog.manageStyles",
    ] {
        push_unique_key(&mut keys, extra);
    }
    keys
}

fn push_unique_key(keys: &mut Vec<&'static str>, key: &'static str) {
    if !keys.contains(&key) {
        keys.push(key);
    }
}

fn push_slot_keys(keys: &mut Vec<&'static str>, slot_id: &str) {
    if let Some(desc) = slot_descriptor(slot_id) {
        push_unique_key(keys, desc.label_key);
        if let Some(tip) = desc.tooltip_key {
            push_unique_key(keys, tip);
        }
    }
}

fn collect_classic_item_keys(items: &[ClassicMenuItem], keys: &mut Vec<&'static str>) {
    for item in items {
        match item {
            ClassicMenuItem::Slot(slot_id) => push_slot_keys(keys, slot_id),
            ClassicMenuItem::Separator => {}
            ClassicMenuItem::Submenu { label_key, items } => {
                push_unique_key(keys, label_key);
                collect_classic_item_keys(items, keys);
            }
        }
    }
}

/// Returns `Some(max_height_px)` when a Classic menu requires scrolling to stay
/// strictly below `trigger_bottom_px` inside `viewport_height_px`.
#[must_use]
pub(crate) fn classic_menu_scroll_max_height(
    item_count: usize,
    separator_count: usize,
    trigger_bottom_px: f32,
    viewport_height_px: f32,
) -> Option<f32> {
    classic_menu_scroll_max_height_for_scale(
        item_count,
        separator_count,
        trigger_bottom_px,
        viewport_height_px,
        1.0,
    )
}

/// Scale-aware variant of [`classic_menu_scroll_max_height`] accounting for `window.rem_size()`.
#[must_use]
pub(crate) fn classic_menu_scroll_max_height_for_scale(
    item_count: usize,
    separator_count: usize,
    trigger_bottom_px: f32,
    viewport_height_px: f32,
    rem_scale: f32,
) -> Option<f32> {
    if (item_count == 0 && separator_count == 0)
        || !trigger_bottom_px.is_finite()
        || !viewport_height_px.is_finite()
        || !rem_scale.is_finite()
    {
        return None;
    }
    let scale = rem_scale.max(0.75);
    let available_below =
        (viewport_height_px - trigger_bottom_px - CLASSIC_MENU_BELOW_RESERVE_PX).max(120.0);
    let estimated_height =
        (item_count as f32 * 30.0 + separator_count as f32 * 12.0 + 20.0) * scale;
    (estimated_height > available_below).then_some(available_below)
}

/// Counts top-level items and separators rendered by [`build_classic_popup_menu`],
/// including injected File/View entries and `PopupMenu::separator()` deduplication.
pub(crate) fn count_classic_menu_entries(
    menu_def: &ProjectedClassicMenu,
    data: &ClassicMenuBuildData,
) -> (usize, usize) {
    let mut item_count = 0usize;
    let mut separator_count = 0usize;
    let mut prev_was_separator = true;

    for item in &menu_def.items {
        match item {
            ProjectedClassicMenuItem::Separator => {
                if !prev_was_separator {
                    separator_count += 1;
                    prev_was_separator = true;
                }
            }
            ProjectedClassicMenuItem::Submenu { .. } => {
                item_count += 1;
                prev_was_separator = false;
            }
            ProjectedClassicMenuItem::Slot(slot) => {
                item_count += 1;
                prev_was_separator = false;
                if menu_def.id == "file"
                    && slot.descriptor.id == "file.saveAs"
                    && data
                        .feature_visibility
                        .is_enabled(FeatureGroup::StylesAndTemplates)
                {
                    item_count += 1;
                }
                if menu_def.id == "file"
                    && slot.descriptor.id == "file.properties"
                    && !data.recent_files.is_empty()
                {
                    separator_count += 1;
                    item_count += 1;
                }
            }
        }
    }

    if menu_def.id == "view" {
        if !prev_was_separator {
            separator_count += 1;
        }
        item_count += 1;
    }

    (item_count, separator_count)
}

/// Builds the GPUI `PopupMenu` entity for one projected Classic top-level menu.
pub(crate) fn build_classic_popup_menu(
    menu_def: ProjectedClassicMenu,
    mut data: ClassicMenuBuildData,
    canvas_focus: FocusHandle,
    trigger_bottom_px: f32,
    window: &mut Window,
    cx: &mut App,
) -> Entity<PopupMenu> {
    let (item_count, separator_count) = count_classic_menu_entries(&menu_def, &data);
    let viewport_height_px = f32::from(window.viewport_size().height);
    let rem_scale = (f32::from(window.rem_size()) / 16.0).max(0.75);
    let scroll_max_height = if (rem_scale - 1.0).abs() <= f32::EPSILON {
        classic_menu_scroll_max_height(
            item_count,
            separator_count,
            trigger_bottom_px,
            viewport_height_px,
        )
    } else {
        classic_menu_scroll_max_height_for_scale(
            item_count,
            separator_count,
            trigger_bottom_px,
            viewport_height_px,
            rem_scale,
        )
    };
    data.scrollbar_gutter_px = if scroll_max_height.is_some() {
        CLASSIC_MENU_SCROLLBAR_GUTTER_PX
    } else {
        0.0
    };

    PopupMenu::build(window, cx, move |menu, window, menu_cx| {
        let mut popup = menu.action_context(canvas_focus);
        if let Some(max_h) = scroll_max_height {
            popup = popup.max_h(px(max_h)).scrollable(true);
        }
        let menu_id = menu_def.id;
        popup =
            append_projected_menu_items(popup, menu_id, &menu_def.items, &data, window, menu_cx);
        if menu_id == "view" {
            popup = append_view_toolbars_submenu(popup, &data, window, menu_cx);
        }
        popup
    })
}

fn append_projected_menu_items(
    mut menu: PopupMenu,
    menu_id: &'static str,
    items: &[ProjectedClassicMenuItem],
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    for item in items {
        match item {
            ProjectedClassicMenuItem::Separator => {
                menu = menu.separator();
            }
            ProjectedClassicMenuItem::Submenu { label, items } => {
                let sub_items = items.clone();
                let sub_data = data.clone();
                menu = menu.submenu(label.clone(), window, cx, move |sub, win, sub_cx| {
                    append_projected_menu_items(sub, menu_id, &sub_items, &sub_data, win, sub_cx)
                });
            }
            ProjectedClassicMenuItem::Slot(slot) => {
                menu = append_projected_slot_item(menu, slot, data, window, cx);
                if menu_id == "file"
                    && slot.descriptor.id == "file.saveAs"
                    && data
                        .feature_visibility
                        .is_enabled(FeatureGroup::StylesAndTemplates)
                {
                    let on_save_tpl = Rc::clone(&data.on_save_as_template);
                    menu = menu.item(
                        classic_leaf_popup_menu_item(
                            data.save_template_label.clone(),
                            None,
                            data.scrollbar_gutter_px,
                        )
                        .icon(lucide_15_icon(IconName::LayoutTemplate))
                        .on_click(move |_, win, app| on_save_tpl(win, app)),
                    );
                }
                if menu_id == "file" && slot.descriptor.id == "file.properties" {
                    menu = append_file_recent_submenu(menu, data, window, cx);
                }
            }
        }
    }
    menu
}

fn append_projected_slot_item(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let slot_id = slot.descriptor.id;
    match slot_id {
        "view.gridConfig" => append_grid_config_submenu(menu, slot, data, window, cx),
        "view.zoom" => append_zoom_submenu(menu, slot, data, window, cx),
        "styles.gallery" => append_styles_submenu(menu, slot, data, window, cx),
        "design.themes" => append_design_themes_submenu(menu, slot, data, window, cx),
        "design.colors" => append_design_colors_submenu(menu, slot, data, window, cx),
        "design.fonts" => append_design_fonts_submenu(menu, slot, data, window, cx),
        "design.pageColor" => append_page_color_submenu(menu, slot, data, window, cx),
        "layout.columns" => append_columns_submenu(menu, slot, data, window, cx),
        "layout.lineNumbers" => append_line_numbers_submenu(menu, slot, data, window, cx),
        "image.colorMode" => append_string_presets_submenu(
            menu,
            slot,
            data,
            image_color_mode_presets(catalog(data.locale)),
            window,
            cx,
        ),
        "image.wrap" | "shape.wrap" => append_string_presets_submenu(
            menu,
            slot,
            data,
            image_wrap_presets(catalog(data.locale)),
            window,
            cx,
        ),
        "shape.outlineDash" => append_string_presets_submenu(
            menu,
            slot,
            data,
            shape_dash_presets(catalog(data.locale)),
            window,
            cx,
        ),
        "shape.fillColor" | "shape.outlineColor" => {
            append_shape_color_submenu(menu, slot, data, window, cx)
        }
        "bibliography.style" => append_citation_style_submenu(menu, slot, data, window, cx),
        "insert.table" => append_table_submenu(menu, slot, data, window, cx),
        "review.markup_mode" => append_markup_mode_submenu(menu, slot, data, window, cx),
        "review.show_markup" => append_show_markup_submenu(menu, slot, data, window, cx),
        "file.newFromTemplate" if !data.personal_templates.is_empty() => {
            append_templates_submenu(menu, slot, data, window, cx)
        }
        _ => menu.item(build_leaf_slot_item(slot, data)),
    }
}

fn is_checkable_menu_slot(slot_id: &str) -> bool {
    matches!(
        slot_id,
        "view.printLayout"
            | "view.webLayout"
            | "view.draftView"
            | "view.outlineView"
            | "view.readMode"
            | "view.fullScreen"
            | "view.printPreview"
            | "view.singlePage"
            | "view.multiPage"
            | "view.bookView"
            | "view.hideWhitespace"
            | "view.splitView"
            | "view.splitSideBySide"
            | "view.chrome_mode"
            | "view.direction"
            | "view.ruler"
            | "view.darkCanvas"
            | "view.gridlines"
            | "view.snapToGrid"
            | "view.baselineGrid"
            | "view.boundaries"
            | "view.styleSpotlight"
            | "view.languageTags"
            | "view.paragraphMarks"
            | "view.navigationPane"
            | "styles.manage"
            | "layout.paragraphComposer"
            | "paragraph.listBullet"
            | "paragraph.listOrdered"
            | "review.track_changes"
            | "review.reviewing_pane"
            | "comment.show_pane"
            | "version.history"
            | "form.designMode"
    )
}

#[must_use]
fn resolve_classic_leaf_row_layout(
    shortcut: Option<String>,
    scrollbar_gutter_px: f32,
) -> (Option<String>, Option<f32>) {
    let sc = shortcut.filter(|s| !s.is_empty());
    let gutter = (scrollbar_gutter_px.is_finite() && scrollbar_gutter_px > 0.0)
        .then_some(scrollbar_gutter_px);
    (sc, gutter)
}

fn classic_leaf_popup_menu_item(
    label: String,
    shortcut: Option<String>,
    scrollbar_gutter_px: f32,
) -> PopupMenuItem {
    let (sc, gutter) = resolve_classic_leaf_row_layout(shortcut, scrollbar_gutter_px);
    let Some(gutter_px) = gutter else {
        return popup_menu_item_with_shortcut(label, sc);
    };
    PopupMenuItem::element(move |_, cx| {
        let mut row = h_flex()
            .flex_row_dir(cx)
            .flex_1()
            .w_full()
            .min_w_0()
            .gap_6()
            .items_center()
            .justify_between()
            .pr(px(gutter_px))
            .child(div().flex_1().min_w_0().truncate().child(label.clone()));
        if let Some(sc) = &sc {
            row = row.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(sc.clone()),
            );
        }
        row
    })
}

fn build_leaf_slot_item(slot: &ProjectedSlot, data: &ClassicMenuBuildData) -> PopupMenuItem {
    let slot_id = slot.descriptor.id;
    let enabled = slot.state.enabled;
    let payload_override = if slot_id == "file.updateAttachedTemplate" {
        data.update_template_payload.clone()
    } else {
        None
    };
    let on_slot = Rc::clone(&data.on_slot);
    let shortcut = shortcut_label_for_slot(slot_id, &data.custom_shortcuts);
    let label = if crate::chrome_router::slot_opens_dialog_in_menu(slot_id) {
        crate::chrome_router::ensure_menu_ellipsis(slot.label.clone())
    } else {
        slot.label.clone()
    };
    let mut item =
        classic_leaf_popup_menu_item(label, shortcut, data.scrollbar_gutter_px).disabled(!enabled);
    if is_checkable_menu_slot(slot_id) {
        item = item.checked(slot.state.active);
    } else {
        item = item.icon(lucide_15_icon(slot_icon(slot_id)));
    }
    item.on_click(move |_, window, cx| {
        on_slot(slot_id, payload_override.clone(), window, cx);
    })
}

fn append_grid_config_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let cat = catalog(data.locale);
    let grid_prefix = cat.translate("view.gridConfig");
    let base_prefix = cat.translate("view.baselineGrid");
    let grid = data.grid_config.sanitized();
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for &pt in GRID_SPACING_PRESETS_PT {
            let d = Rc::clone(&dispatch);
            sub = sub.item(
                PopupMenuItem::new(format!("{grid_prefix} — {pt:.0} pt"))
                    .checked((grid.grid_spacing_pt - pt).abs() < 0.05)
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d(
                            "view.gridConfig",
                            Some(json!({ "gridSpacingPt": pt })),
                            win,
                            app,
                        );
                    }),
            );
        }
        sub = sub.separator();
        for &pt in BASELINE_STEP_PRESETS_PT {
            let d = Rc::clone(&dispatch);
            sub = sub.item(
                PopupMenuItem::new(format!("{base_prefix} — {pt:.0} pt"))
                    .checked((grid.baseline_step_pt - pt).abs() < 0.05)
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d(
                            "view.gridConfig",
                            Some(json!({ "baselineStepPt": pt })),
                            win,
                            app,
                        );
                    }),
            );
        }
        sub
    })
}

fn append_markup_mode_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let locale = data.locale;
    let current_mode = data.markup_mode;
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for (wire, mode, label) in markup_mode_presets(catalog(locale)) {
            let d = Rc::clone(&dispatch);
            sub = sub.item(
                PopupMenuItem::new(label)
                    .checked(mode == current_mode)
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d(
                            "review.markup_mode",
                            Some(Value::String(wire.to_owned())),
                            win,
                            app,
                        );
                    }),
            );
        }
        sub
    })
}

fn append_show_markup_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let locale = data.locale;
    let filter = data.markup_filter.clone();
    let reviewers = data.reviewers.clone();
    let author_colors = data.author_colors.clone();
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |sub, _, _| {
        populate_show_markup_menu(
            sub,
            catalog(locale),
            &filter,
            &reviewers,
            &author_colors,
            enabled,
            &dispatch,
        )
    })
}

fn append_zoom_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let current_zoom = data.zoom;
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for (factor, lbl) in zoom_presets() {
            let checked = ((factor - current_zoom).abs() * 100.0) < 0.5;
            let d = Rc::clone(&dispatch);
            let val = json!(*factor);
            sub = sub.item(
                PopupMenuItem::new((*lbl).to_owned())
                    .checked(checked)
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d("view.zoom", Some(val.clone()), win, app);
                    }),
            );
        }
        sub
    })
}

fn append_styles_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let styles = data.styles.clone();
    let active_id = data.active_style_id.clone();
    let manage_label = data.manage_styles_label.clone();
    let manage_enabled = data.manage_styles_enabled;
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for st in &styles {
            let sid = st.style_id.clone();
            let is_cur = active_id.as_deref() == Some(sid.as_str());
            let d = Rc::clone(&dispatch);
            sub = sub.item(
                PopupMenuItem::new(st.display_name.clone())
                    .checked(is_cur)
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d("styles.gallery", Some(Value::String(sid.clone())), win, app);
                    }),
            );
        }
        let d_manage = Rc::clone(&dispatch);
        sub.separator().item(
            PopupMenuItem::new(manage_label.clone())
                .icon(lucide_15_icon(slot_icon("styles.manage")))
                .disabled(!manage_enabled)
                .on_click(move |_, win, app| {
                    d_manage("styles.manage", None, win, app);
                }),
        )
    })
}

fn append_design_themes_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let cat = catalog(data.locale);
    let items: Vec<(ThemePresetInfo, String, bool)> = THEME_PRESETS
        .iter()
        .map(|p| {
            let active =
                data.active_color_scheme == Some(p.id) && data.active_font_scheme == Some(p.id);
            (*p, cat.translate(p.label_key), active)
        })
        .collect();
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for (preset, label, active) in &items {
            let p = *preset;
            let text = label.clone();
            let d = Rc::clone(&dispatch);
            sub = sub.item(
                PopupMenuItem::element(move |_, cx| {
                    h_flex()
                        .flex_row_dir(cx)
                        .gap_2()
                        .items_center()
                        .child(theme_swatch_strip(&p, 3, cx))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .child(text.clone()),
                        )
                })
                .checked(*active)
                .disabled(!enabled)
                .on_click(move |_, win, app| {
                    d(
                        "design.themes",
                        Some(Value::String(p.id.to_owned())),
                        win,
                        app,
                    );
                }),
            );
        }
        sub
    })
}

fn append_design_colors_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let cat = catalog(data.locale);
    let items: Vec<(ThemePresetInfo, String, bool)> = THEME_PRESETS
        .iter()
        .map(|p| {
            (
                *p,
                cat.translate(p.label_key),
                data.active_color_scheme == Some(p.id),
            )
        })
        .collect();
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for (preset, label, active) in &items {
            let p = *preset;
            let text = label.clone();
            let d = Rc::clone(&dispatch);
            sub = sub.item(
                PopupMenuItem::element(move |_, cx| {
                    h_flex()
                        .flex_row_dir(cx)
                        .gap_2()
                        .items_center()
                        .child(theme_swatch_strip(&p, 6, cx))
                        .child(div().text_xs().child(text.clone()))
                })
                .checked(*active)
                .disabled(!enabled)
                .on_click(move |_, win, app| {
                    d(
                        "design.colors",
                        Some(Value::String(p.id.to_owned())),
                        win,
                        app,
                    );
                }),
            );
        }
        sub
    })
}

fn append_design_fonts_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let cat = catalog(data.locale);
    let items: Vec<(ThemePresetInfo, String, bool)> = THEME_PRESETS
        .iter()
        .map(|p| {
            let text = format!(
                "{} — {} / {}",
                cat.translate(p.label_key),
                p.major_latin,
                p.minor_latin
            );
            (*p, text, data.active_font_scheme == Some(p.id))
        })
        .collect();
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for (preset, text, active) in &items {
            let p = *preset;
            let d = Rc::clone(&dispatch);
            sub = sub.item(
                PopupMenuItem::new(text.clone())
                    .checked(*active)
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d(
                            "design.fonts",
                            Some(Value::String(p.id.to_owned())),
                            win,
                            app,
                        );
                    }),
            );
        }
        sub
    })
}

fn append_string_presets_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    presets: Vec<(&'static str, String)>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let slot_id = slot.descriptor.id;
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for (val_str, label) in &presets {
            let d = Rc::clone(&dispatch);
            let val = Value::String((*val_str).to_owned());
            sub = sub.item(
                PopupMenuItem::new(label.clone())
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d(slot_id, Some(val.clone()), win, app);
                    }),
            );
        }
        sub
    })
}

fn append_shape_color_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let cat = catalog(data.locale);
    let slot_id = slot.descriptor.id;
    let clear_label = if slot_id == "shape.fillColor" {
        cat.translate("shape.pane.noFill")
    } else {
        cat.translate("shape.pane.noOutline")
    };
    let swatches: Vec<(String, &'static str, u32)> = shading_color_swatches()
        .iter()
        .map(|s| (cat.translate(s.label_key), s.payload, s.rgb_hex))
        .collect();
    let dispatch = Rc::clone(&data.on_slot);
    let open_picker = data.on_open_color_picker.clone();
    let more_label = cat.translate("colorPicker.moreColors");
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        let d_clr = Rc::clone(&dispatch);
        sub = sub
            .item(
                PopupMenuItem::new(clear_label.clone())
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d_clr(slot_id, Some(Value::String("clear".to_owned())), win, app);
                    }),
            )
            .separator();
        for (label, payload, rgb_hex) in &swatches {
            let d = Rc::clone(&dispatch);
            let val = Value::String((*payload).to_owned());
            let hex = *rgb_hex;
            let text = label.clone();
            let item = PopupMenuItem::element(move |_, cx| {
                h_flex()
                    .flex_row_dir(cx)
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .w(px(14.0))
                            .h(px(14.0))
                            .rounded_xs()
                            .border_1()
                            .border_color(cx.theme().border)
                            .bg(gpui_kit::rgb(hex)),
                    )
                    .child(div().text_xs().child(text.clone()))
            })
            .disabled(!enabled)
            .on_click(move |_, win, app| {
                d(slot_id, Some(val.clone()), win, app);
            });
            sub = sub.item(item);
        }
        if let Some(picker) = open_picker.clone() {
            sub = sub.separator().item(
                PopupMenuItem::new(more_label.clone())
                    .icon(lucide_15_icon(IconName::Palette))
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        picker(
                            crate::ui::dialogs::color_picker::ColorPickerTarget::Slot(slot_id),
                            None,
                            win,
                            app,
                        );
                    }),
            );
        }
        sub
    })
}

fn append_page_color_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let cat = catalog(data.locale);
    let swatches: Vec<(String, &'static str, u32)> = page_color_swatches()
        .iter()
        .map(|s| (cat.translate(s.label_key), s.payload, s.rgb_hex))
        .collect();
    let dispatch = Rc::clone(&data.on_slot);
    let open_picker = data.on_open_color_picker.clone();
    let more_label = cat.translate("colorPicker.moreColors");
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for (label, payload, rgb_hex) in &swatches {
            let d = Rc::clone(&dispatch);
            let val = Value::String((*payload).to_owned());
            let hex = *rgb_hex;
            let text = label.clone();
            let item = PopupMenuItem::element(move |_, cx| {
                h_flex()
                    .flex_row_dir(cx)
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .w(px(14.0))
                            .h(px(14.0))
                            .rounded_xs()
                            .border_1()
                            .border_color(cx.theme().border)
                            .bg(gpui_kit::rgb(hex)),
                    )
                    .child(div().text_xs().child(text.clone()))
            })
            .disabled(!enabled)
            .on_click(move |_, win, app| {
                d("design.pageColor", Some(val.clone()), win, app);
            });
            sub = sub.item(item);
        }
        if let Some(picker) = open_picker.clone() {
            sub = sub.separator().item(
                PopupMenuItem::new(more_label.clone())
                    .icon(lucide_15_icon(IconName::Palette))
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        picker(
                            crate::ui::dialogs::color_picker::ColorPickerTarget::Slot(
                                "design.pageColor",
                            ),
                            None,
                            win,
                            app,
                        );
                    }),
            );
        }
        sub
    })
}

fn append_columns_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let cat = catalog(data.locale);
    let presets = column_presets(cat);
    let more_label = cat.translate("layout.columnsMore");
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for (key, label) in &presets {
            let d = Rc::clone(&dispatch);
            let val = Value::String((*key).to_owned());
            sub = sub.item(
                PopupMenuItem::new(label.clone())
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d("layout.columns", Some(val.clone()), win, app);
                    }),
            );
        }
        let d_more = Rc::clone(&dispatch);
        sub = sub.separator().item(
            PopupMenuItem::new(more_label.clone())
                .disabled(!enabled)
                .on_click(move |_, win, app| {
                    d_more("layout.pageSetup", None, win, app);
                }),
        );
        sub
    })
}

fn append_line_numbers_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let cat = catalog(data.locale);
    let presets = line_numbers_presets(cat);
    let options_label = cat.translate("dialogs.lineNumbers.options");
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for (key, label) in &presets {
            let d = Rc::clone(&dispatch);
            let val = Value::String((*key).to_owned());
            sub = sub.item(
                PopupMenuItem::new(label.clone())
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d("layout.lineNumbers", Some(val.clone()), win, app);
                    }),
            );
        }
        let d_opts = Rc::clone(&dispatch);
        sub = sub.separator().item(
            PopupMenuItem::new(options_label.clone())
                .disabled(!enabled)
                .on_click(move |_, win, app| {
                    d_opts("layout.lineNumbers", None, win, app);
                }),
        );
        sub
    })
}

fn append_citation_style_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let active = data.citation_style;
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for style in [
            CitationStyle::Apa,
            CitationStyle::Mla,
            CitationStyle::Chicago,
            CitationStyle::Ieee,
            CitationStyle::Harvard,
            CitationStyle::Iso690,
        ] {
            let d = Rc::clone(&dispatch);
            let id = style.as_id_str().to_owned();
            sub = sub.item(
                PopupMenuItem::new(style.display_name())
                    .checked(style == active)
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d(
                            "bibliography.style",
                            Some(Value::String(id.clone())),
                            win,
                            app,
                        );
                    }),
            );
        }
        sub
    })
}

fn append_table_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    let loc = data.locale;
    menu.submenu(slot.label.clone(), window, cx, move |sub, _, cx| {
        crate::ui::dialogs::shell_dialogs::populate_table_grid_popup_menu(
            sub,
            enabled,
            catalog(loc),
            Rc::clone(&dispatch),
            cx,
        )
    })
}

fn append_templates_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let templates = data.personal_templates.clone();
    let browse_label = data.browse_label.clone();
    let on_slot = Rc::clone(&data.on_slot);
    let on_tpl_path = Rc::clone(&data.on_new_from_template_path);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        let d = Rc::clone(&on_slot);
        sub = sub.item(
            PopupMenuItem::new(browse_label.clone())
                .icon(lucide_15_icon(slot_icon("file.newFromTemplate")))
                .disabled(!enabled)
                .on_click(move |_, win, app| d("file.newFromTemplate", None, win, app)),
        );
        sub = sub.separator();
        for path in &templates {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Template.dotx")
                .to_owned();
            let cb = Rc::clone(&on_tpl_path);
            let p = path.clone();
            sub = sub.item(
                PopupMenuItem::new(name)
                    .icon(lucide_15_icon(IconName::LayoutTemplate))
                    .on_click(move |_, win, app| cb(p.clone(), win, app)),
            );
        }
        sub
    })
}

fn append_file_recent_submenu(
    menu: PopupMenu,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    if data.recent_files.is_empty() {
        return menu;
    }
    let recents = data.recent_files.clone();
    let on_recent = Rc::clone(&data.on_open_recent);
    menu.separator().submenu(
        data.recent_label.clone(),
        window,
        cx,
        move |mut sub, _, _| {
            for path in &recents {
                let (name_owned, path_owned) = format_recent_menu_entry(path);
                let cb = Rc::clone(&on_recent);
                let p = path.clone();
                sub = sub.item(
                    PopupMenuItem::element(move |_, _| {
                        let name_line = name_owned.clone();
                        let path_line = path_owned.clone();
                        v_flex()
                            .gap_0p5()
                            .py_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(name_line),
                            )
                            .when(!path_line.is_empty(), |col| {
                                col.child(div().text_xs().opacity(0.72).child(path_line))
                            })
                    })
                    .icon(lucide_15_icon(IconName::FileText))
                    .on_click(move |_, win, app| cb(p.clone(), win, app)),
                );
            }
            sub
        },
    )
}

fn append_view_toolbars_submenu(
    menu: PopupMenu,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let show_standard = data.show_standard;
    let show_formatting = data.show_formatting;
    let show_reviewing = data.show_reviewing;
    let allow_reviewing = data.feature_visibility.is_enabled(FeatureGroup::Reviewing);
    let std_label = data.toolbar_standard_label.clone();
    let fmt_label = data.toolbar_formatting_label.clone();
    let rev_label = data.toolbar_reviewing_label.clone();
    let on_toggle = Rc::clone(&data.on_toggle_toolbar);
    menu.separator()
        .submenu(data.toolbars_label.clone(), window, cx, move |sub, _, _| {
            let toggle_std = Rc::clone(&on_toggle);
            let toggle_fmt = Rc::clone(&on_toggle);
            let toggle_rev = Rc::clone(&on_toggle);
            let mut popup = sub
                .item(
                    PopupMenuItem::new(std_label.clone())
                        .checked(show_standard)
                        .on_click(move |_, win, app| {
                            toggle_std(ClassicToolbarKind::Standard, win, app);
                        }),
                )
                .item(
                    PopupMenuItem::new(fmt_label.clone())
                        .checked(show_formatting)
                        .on_click(move |_, win, app| {
                            toggle_fmt(ClassicToolbarKind::Formatting, win, app);
                        }),
                );
            if allow_reviewing {
                popup = popup.item(
                    PopupMenuItem::new(rev_label.clone())
                        .checked(show_reviewing)
                        .on_click(move |_, win, app| {
                            toggle_rev(ClassicToolbarKind::Reviewing, win, app);
                        }),
                );
            }
            popup
        })
}

/// Renders Mode 2 Chrome: Top `Role::MenuBar` + toggleable `Standard` and `Formatting` toolbars.
#[must_use]
pub fn render_classic_chrome(
    props: &ClassicChromeProps<'_>,
    cx: &mut Context<AppWorkspaceView>,
) -> AnyElement {
    let vis = props.state.chrome.feature_visibility;
    let menu_headers = HostChromeRouter::visible_classic_menu_headers_for_chrome(
        &props.state.session,
        &props.state.chrome,
    );
    let toolbars = visible_classic_toolbars(&props.state.session, &props.state.chrome);
    let cat = catalog(props.state.session.locale());
    let menu_bar_label = cat.translate("titleBar.menuBarAriaLabel");
    let is_rtl = LayoutDirection::global(cx).is_rtl();

    let mut menu_bar = h_flex()
        .id("classic-menu-bar")
        .track_focus(&props.menu_host.bar_focus_handle)
        .flex_row_dir(cx)
        .role(Role::MenuBar)
        .aria_label(menu_bar_label)
        .w_full()
        .px_3()
        .py_1()
        .gap_1p5()
        .items_center()
        .bg(props.tokens.ribbon_tab_bar_bg)
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .on_action(cx.listener(|view, _: &SelectLeft, window, cx| {
            view.handle_classic_menu_action(-1, window, cx);
        }))
        .on_action(cx.listener(|view, _: &SelectRight, window, cx| {
            view.handle_classic_menu_action(1, window, cx);
        }))
        .on_action(cx.listener(|view, _: &Cancel, window, cx| {
            view.close_classic_menu_to_canvas(window, cx);
        }))
        .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
            view.handle_classic_menu_key_down(event, window, cx);
        }));

    for (idx, menu) in menu_headers.iter().enumerate() {
        let (clean_label, _) = parse_mnemonic(&menu.label);
        let trigger = render_classic_menu_trigger(
            idx,
            menu.id,
            &menu.label,
            props.menu_host,
            is_rtl,
            props.show_mnemonics,
            cx,
        );
        menu_bar = menu_bar.child(wrap_help_target(
            trigger,
            props.help_registry,
            HelpTarget::ClassicMenu(menu.id),
            HELP_PRIORITY_CONTROL,
            clean_label,
        ));
    }
    let master_subdocs = if vis.is_enabled(FeatureGroup::LargeDocuments) {
        rocx_store::list_master_subdocs(props.state.session.package())
    } else {
        Vec::new()
    };
    menu_bar = menu_bar
        .child(div().flex_1())
        .when(!master_subdocs.is_empty(), |bar| {
            bar.child(wrap_help_target(
                render_master_subdocs_menu_button(
                    "classic-master-subdocs-btn",
                    props.state.session.locale(),
                    props.state.session.lifecycle().source_path.as_deref(),
                    &master_subdocs,
                    Rc::clone(&props.on_open_master_subdoc),
                    cx,
                ),
                props.help_registry,
                HelpTarget::Slot("master.manage"),
                HELP_PRIORITY_CONTROL,
                cat.translate("desktop.masterBarButton"),
            ))
        })
        .child(wrap_help_target(
            render_editor_mode_menu(
                "classic-editor-mode-btn",
                &props.state.session,
                vis.is_enabled(FeatureGroup::Reviewing),
                Rc::clone(&props.slot_ctx.on_slot),
                cx,
            ),
            props.help_registry,
            HelpTarget::Slot("view.editorMode"),
            HELP_PRIORITY_CONTROL,
            cat.translate("view.editorMode"),
        ));

    let mut container = v_flex()
        .id("classic-chrome-root")
        .flex_none()
        .w_full()
        .bg(props.tokens.ribbon_strip_bg)
        .child(menu_bar);

    for tb in &toolbars {
        let row = render_classic_toolbar_row(
            tb,
            props.slot_ctx,
            props.tokens,
            &vis,
            props.toolbar_custom,
            cx,
        );
        container = container.child(wrap_help_target(
            row,
            props.help_registry,
            HelpTarget::ClassicToolbar(tb.id),
            HELP_PRIORITY_CONTAINER,
            tb.label.clone(),
        ));
    }
    if !is_canvas_read_only(&props.state.session)
        && props.state.session.view_mode() != DocumentViewMode::Outline
    {
        if props.state.session.selection().selected_drawing().is_some()
            && !rocx_commands::selected_drawing_is_shape(&props.state.session)
            && !rocx_commands::selected_drawing_is_smartart(&props.state.session)
            && !rocx_commands::selected_drawing_is_media_or_ole(&props.state.session)
            && let Some(pic_row) = render_classic_contextual_toolbar_row(
                props,
                "picture",
                "classic-toolbar-picture",
                "classic-tb-pic",
                cx,
            )
        {
            container = container.child(pic_row);
        }
        if rocx_commands::selected_drawing_is_shape(&props.state.session)
            && let Some(shape_row) = render_classic_contextual_toolbar_row(
                props,
                "shape",
                "classic-toolbar-shape",
                "classic-tb-shape",
                cx,
            )
        {
            container = container.child(shape_row);
        }
        if matches!(
            props.state.session.selection().story(),
            rocx_store::StoryScope::HeaderFooter { .. }
        ) && let Some(hf_row) = render_classic_contextual_toolbar_row(
            props,
            "headerFooter",
            "classic-toolbar-header-footer",
            "classic-tb-hf",
            cx,
        ) {
            container = container.child(hf_row);
        }
        if crate::chrome_router::selection_in_equation(&props.state.session)
            && let Some(eq_row) = render_classic_contextual_toolbar_row(
                props,
                "equation",
                "classic-toolbar-equation",
                "classic-tb-eq",
                cx,
            )
        {
            container = container.child(eq_row);
        }
    }

    container.into_any_element()
}

fn render_classic_contextual_toolbar_row(
    props: &ClassicChromeProps<'_>,
    tab_id: &'static str,
    row_id: &'static str,
    id_prefix: &'static str,
    cx: &App,
) -> Option<AnyElement> {
    let tab =
        HostChromeRouter::project_ribbon_tab(&props.state.session, &props.state.chrome, tab_id)?;
    let mut ctx = props.slot_ctx.clone();
    ctx.id_prefix = id_prefix;
    ctx.compact = true;

    let mut slot_map: BTreeMap<&'static str, ProjectedSlot> = BTreeMap::new();
    for group in tab.groups {
        for slot in group.slots {
            slot_map.insert(slot.descriptor.id, slot);
        }
    }
    let ordered_ids = resolve_toolbar_slots(tab_id, &props.state.chrome.toolbar_layouts);
    let projected_slots: Vec<ProjectedSlot> = ordered_ids
        .iter()
        .filter_map(|id| slot_map.remove(id))
        .collect();
    if projected_slots.is_empty() {
        return None;
    }
    let enabled_ids: Vec<String> = projected_slots
        .iter()
        .map(|s| s.descriptor.id.to_owned())
        .collect();

    let mut row = h_flex()
        .id(row_id)
        .flex_row_dir(cx)
        .flex_wrap()
        .role(Role::Toolbar)
        .aria_label(tab.label)
        .w_full()
        .px_3()
        .py_1()
        .gap_1p5()
        .items_center()
        .bg(props.tokens.ribbon_strip_bg)
        .border_b_1()
        .border_color(props.tokens.ribbon_border);

    row = append_customizable_toolbar_slots(
        row,
        ToolbarSlotSpec {
            toolbar_id: tab_id,
            slots: &projected_slots,
            enabled_ids: &enabled_ids,
            vis: &props.state.chrome.feature_visibility,
        },
        &ctx,
        props.toolbar_custom,
        cx,
    );
    if tab_id == "picture" && props.state.chrome.image_crop_mode {
        row = row.child(render_crop_mode_pill(
            "classic-pic",
            ctx.locale,
            &ctx.on_slot,
            cx,
        ));
    }
    Some(row.into_any_element())
}

fn render_classic_menu_trigger(
    idx: usize,
    menu_id: &'static str,
    menu_label: &str,
    host: &ClassicMenuHostState,
    is_rtl: bool,
    show_mnemonics: bool,
    cx: &mut Context<AppWorkspaceView>,
) -> AnyElement {
    let is_open = host.bar.active_menu == Some(idx);
    let is_focused = host.bar.focused_menu == Some(idx) && host.bar.active_menu.is_none();
    let popup_to_render = is_open.then(|| host.open_popup.clone()).flatten();
    let trigger_focus = host.trigger_focus_handles.get(idx);
    let bounds_cell = host.trigger_bounds.get(idx).cloned();
    let trigger_bounds = bounds_cell.as_ref().and_then(|cell| cell.get());
    let popup_anchor = if is_rtl {
        Anchor::TopRight
    } else {
        Anchor::TopLeft
    };
    let attach_corner = if is_rtl {
        Anchor::BottomRight
    } else {
        Anchor::BottomLeft
    };
    let (clean_label, _) = parse_mnemonic(menu_label);
    let label_el = render_classic_mnemonic_label(menu_id, menu_label, show_mnemonics, cx);

    let mut btn = Button::new(SharedString::from(format!("classic-menu-{menu_id}")))
        .accessibility_label(clean_label)
        .ghost()
        .px_2p5()
        .open(is_open)
        .when(is_focused, |btn| btn.selected(true))
        .child(label_el)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |view, _, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                view.toggle_classic_menu_at(idx, window, cx);
            }),
        )
        .on_click(cx.listener(move |view, event: &ClickEvent, window, cx| {
            if should_activate_trigger_on_click(event) {
                view.toggle_classic_menu_at(idx, window, cx);
            }
        }));
    if let Some(handle) = trigger_focus {
        btn = btn.track_focus(handle);
    }

    let mut trigger_box = div()
        .id(SharedString::from(format!("classic-menu-wrap-{menu_id}")))
        .relative()
        .child(btn);
    if let Some(cell) = bounds_cell {
        trigger_box = trigger_box.child(
            canvas(move |bounds, _, _| cell.set(Some(bounds)), |_, _, _, _| {})
                .absolute()
                .inset_0()
                .size_full(),
        );
    }

    v_flex()
        .id(SharedString::from(format!("classic-menu-col-{menu_id}")))
        .relative()
        .when_else(is_rtl, |col| col.items_end(), |col| col.items_start())
        .child(trigger_box)
        .on_hover(cx.listener(move |view, hovered: &bool, window, cx| {
            if *hovered {
                view.hover_classic_menu_at(idx, window, cx);
            }
        }))
        .when_some(popup_to_render, |col, popup| {
            let mut placed = anchored()
                .anchor(popup_anchor)
                .snap_to_window_with_margin(px(CLASSIC_MENU_VIEWPORT_SNAP_MARGIN_PX));
            if let Some(tb) = trigger_bounds.filter(|b| b.size.height > px(0.0)) {
                placed = placed
                    .attach(tb, attach_corner)
                    .offset(point(px(0.0), px(CLASSIC_MENU_ATTACH_OFFSET_Y_PX)));
            } else {
                placed = placed.offset(point(px(0.0), px(CLASSIC_MENU_FALLBACK_OFFSET_Y_PX)));
            }
            col.child(
                deferred(placed.child(div().occlude().child(popup))).with_priority(POPUP_PRIORITY),
            )
        })
        .into_any_element()
}

struct ToolbarSlotSpec<'a> {
    toolbar_id: &'static str,
    slots: &'a [ProjectedSlot],
    enabled_ids: &'a [String],
    vis: &'a FeatureVisibility,
}

fn append_customizable_toolbar_slots(
    mut row: gpui_kit::Stateful<gpui_kit::Div>,
    spec: ToolbarSlotSpec<'_>,
    tb_ctx: &SlotRenderContext<'_>,
    toolbar_custom: Option<&ToolbarCustomizeCallbacks>,
    cx: &App,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let ToolbarSlotSpec {
        toolbar_id,
        slots,
        enabled_ids,
        vis,
    } = spec;
    let active_drop_idx = toolbar_custom.and_then(|c| {
        c.drag_state
            .as_ref()
            .filter(|d| d.toolbar_id == toolbar_id)
            .map(|d| d.hover_index)
    });
    if let Some(custom) = toolbar_custom {
        reset_toolbar_bounds_slot_count(&custom.item_bounds, toolbar_id, slots.len());
    }
    for (idx, slot) in slots.iter().enumerate() {
        if active_drop_idx == Some(idx) {
            row = row.child(render_toolbar_drop_bar(cx));
        }
        let el = render_projected_slot(slot, tb_ctx, cx);
        let child = match toolbar_custom {
            Some(custom) => {
                wrap_movable_toolbar_slot(el, toolbar_id, slot.descriptor.id, idx, custom)
            }
            None => el,
        };
        row = row.child(child);
    }
    if let Some(drop_idx) = active_drop_idx
        && drop_idx >= slots.len()
    {
        row = row.child(render_toolbar_drop_bar(cx));
    }
    if let Some(custom) = toolbar_custom {
        row = row.child(render_toolbar_customize_button(
            toolbar_id,
            enabled_ids,
            tb_ctx.locale,
            vis,
            custom,
        ));
    }
    row
}

fn render_classic_toolbar_row(
    tb: &ProjectedClassicToolbar,
    slot_ctx: &SlotRenderContext<'_>,
    tokens: ChromeUiTokens,
    vis: &FeatureVisibility,
    toolbar_custom: Option<&ToolbarCustomizeCallbacks>,
    cx: &App,
) -> AnyElement {
    let mut tb_ctx = slot_ctx.clone();
    tb_ctx.id_prefix = match tb.id {
        "standard" => "classic-tb-std",
        "formatting" => "classic-tb-fmt",
        "reviewing" => "classic-tb-rev",
        _ => "classic-tb",
    };
    tb_ctx.compact = true;

    let enabled_ids: Vec<String> = tb
        .slots
        .iter()
        .map(|s| s.descriptor.id.to_owned())
        .collect();
    let mut row = h_flex()
        .id(SharedString::from(format!("classic-toolbar-{}", tb.id)))
        .flex_row_dir(cx)
        .flex_wrap()
        .role(Role::Toolbar)
        .aria_label(tb.label.clone())
        .w_full()
        .px_3()
        .py_1()
        .gap_1p5()
        .items_center()
        .bg(tokens.ribbon_strip_bg)
        .border_b_1()
        .border_color(tokens.ribbon_border);

    row = append_customizable_toolbar_slots(
        row,
        ToolbarSlotSpec {
            toolbar_id: tb.id,
            slots: &tb.slots,
            enabled_ids: &enabled_ids,
            vis,
        },
        &tb_ctx,
        toolbar_custom,
        cx,
    );

    row.into_any_element()
}

#[cfg(test)]
mod tests;
