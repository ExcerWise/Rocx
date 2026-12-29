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
    Redaction = 3,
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

mod classic_operations;
pub use self::classic_operations::{
    all_classic_menu_label_keys, should_activate_trigger_on_click,
    toggle_classic_toolbar_visibility, visible_classic_menus, visible_classic_toolbars,
};
pub(crate) use self::classic_operations::{build_classic_popup_menu, resolve_trigger_bottom_px};
#[cfg(test)]
use self::classic_operations::{
    classic_leaf_popup_menu_item, is_checkable_menu_slot, resolve_classic_leaf_row_layout,
};
#[cfg(test)]
pub(crate) use self::classic_operations::{
    classic_menu_scroll_max_height, classic_menu_scroll_max_height_for_scale,
    count_classic_menu_entries,
};
use self::classic_operations::{resolve_recent_submenu_max_widths_px, visible_classic_menu_count};

mod append;
pub use self::append::render_classic_chrome;
use self::append::{
    append_citation_style_submenu, append_columns_submenu, append_design_colors_submenu,
    append_design_fonts_submenu, append_file_recent_submenu, append_line_numbers_submenu,
    append_page_color_submenu, append_shape_color_submenu, append_string_presets_submenu,
    append_table_submenu, append_templates_submenu, append_view_toolbars_submenu,
};

mod toolbar;
use self::toolbar::append_customizable_toolbar_slots;
pub use self::toolbar::render_classic_toolbar_drag_badge;

mod toolbar_rows;
pub use self::toolbar_rows::{
    ClassicToolbarDragState, DEFAULT_CLASSIC_TOOLBAR_IDS, ToolbarDropTarget, apply_toolbar_move,
    compute_toolbar_drop_target, default_classic_toolbar_rows, sanitize_classic_toolbar_rows,
};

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

/// Default maximum width applied by `gpui_component::menu::PopupMenu` to `#items` (`500px` at `16px` rem).
const RECENT_SUBMENU_DEFAULT_MAX_WIDTH_REMS: f32 = 31.25;

/// Horizontal chrome subtracted from the Recent submenu popup max width: `#items` `p_1` (`0.50rem`)
/// + `MenuItemElement` `px(0.5rem)` (`1.00rem`) + `gap_x_1` (`0.25rem`) + `Icon::xsmall` (`0.75rem`)
/// + `0.25rem` rounding headroom.
const RECENT_SUBMENU_ITEM_CHROME_REMS: f32 = 2.75;

/// Viewport horizontal margin reserved when clamping the Recent submenu on narrow windows.
const RECENT_SUBMENU_VIEWPORT_MARGIN_PX: f32 = 32.0;

/// Lower bound for the Recent submenu popup width.
const RECENT_SUBMENU_MIN_POPUP_WIDTH_PX: f32 = 160.0;

/// Lower bound for the Recent submenu text column width.
const RECENT_SUBMENU_MIN_TEXT_WIDTH_PX: f32 = 96.0;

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

/// Callbacks and bounds buffers for dragging Classic toolbar bars across dock rows.
#[derive(Clone)]
pub struct ClassicToolbarRowCallbacks {
    pub drag_state: Option<ClassicToolbarDragState>,
    pub row_bounds: Rc<std::cell::RefCell<Vec<(usize, Bounds<Pixels>)>>>,
    pub bar_bounds: Rc<std::cell::RefCell<Vec<(usize, usize, String, Bounds<Pixels>)>>>,
    pub on_start_drag: Rc<dyn Fn(&'static str, gpui_kit::Point<Pixels>, &mut Window, &mut App)>,
}

/// Inputs passed into `render_classic_chrome` for Mode 2 rendering.
pub struct ClassicChromeProps<'a> {
    pub state: &'a DocumentWindowState,
    pub menu_host: &'a ClassicMenuHostState,
    pub slot_ctx: &'a SlotRenderContext<'a>,
    pub tokens: ChromeUiTokens,
    pub show_mnemonics: bool,
    pub toolbar_custom: Option<&'a ToolbarCustomizeCallbacks>,
    pub toolbar_rows: Option<&'a ClassicToolbarRowCallbacks>,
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
    pub show_redaction: bool,
    pub manage_styles_label: String,
    pub manage_styles_enabled: bool,
    pub toolbars_label: String,
    pub toolbar_standard_label: String,
    pub toolbar_formatting_label: String,
    pub toolbar_reviewing_label: String,
    pub toolbar_redaction_label: String,
    pub toolbar_reset_positions_label: String,
    pub recent_label: String,
    pub save_template_label: String,
    pub browse_label: String,
    pub update_template_payload: Option<Value>,
    pub custom_shortcuts: CustomKeymap,
    pub feature_visibility: FeatureVisibility,
    pub scrollbar_gutter_px: f32,
    pub edition_tools: Vec<(String, CustomUiDispatcher)>,
    pub(super) workspace_menu: Option<super::workspace_menu::WorkspaceSubmenu>,
    pub edition_file_actions: Vec<(String, CustomUiDispatcher)>,
    pub on_slot: SlotDispatcher,
    pub on_save_as_template: CustomUiDispatcher,
    pub on_open_recent: PathCallback,
    pub on_new_from_template_path: PathCallback,
    pub on_toggle_toolbar: ToolbarToggleCallback,
    pub on_reset_toolbar_rows: CustomUiDispatcher,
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
            show_redaction: state.chrome.show_classic_redaction_toolbar,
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
            toolbar_redaction_label: cat.translate("classicToolbar.redaction"),
            toolbar_reset_positions_label: cat.translate("classicMenu.resetToolbarPositions"),
            recent_label: cat.translate("desktop.recentFiles"),
            save_template_label: cat.translate("desktop.saveAsTemplate"),
            browse_label: cat.translate("desktop.browse"),
            update_template_payload: Some(update_template_payload),
            custom_shortcuts: state.settings.custom_shortcuts.clone(),
            feature_visibility: state.chrome.feature_visibility,
            scrollbar_gutter_px: 0.0,
            edition_tools: Vec::new(),
            workspace_menu: None,
            edition_file_actions: Vec::new(),
            on_slot: callbacks.on_slot,
            on_save_as_template: callbacks.on_save_as_template,
            on_open_recent: callbacks.on_open_recent,
            on_new_from_template_path: callbacks.on_new_from_template_path,
            on_toggle_toolbar: callbacks.on_toggle_toolbar,
            on_reset_toolbar_rows: callbacks.on_reset_toolbar_rows,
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
    pub on_reset_toolbar_rows: CustomUiDispatcher,
    pub on_open_color_picker: Option<crate::ui::dialogs::color_picker::ColorPickerDispatcher>,
}

struct ToolbarSlotSpec<'a> {
    toolbar_id: &'static str,
    slots: &'a [ProjectedSlot],
    enabled_ids: &'a [String],
    vis: &'a FeatureVisibility,
}

#[cfg(test)]
mod tests;
