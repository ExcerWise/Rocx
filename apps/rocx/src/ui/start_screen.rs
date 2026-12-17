#![forbid(unsafe_code)]

//! LibreOffice-style Start Screen / Welcome Hub (`L7`).

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Corners, Entity, FontWeight, Hsla, ImageSource, InteractiveElement as _,
    IntoElement, ObjectFit, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, Window, canvas, div, img, px,
};
use rocx_commands::{ChromeMode, PathSandbox, QAT_CUSTOMIZABLE_SLOTS, slot_descriptor};
use rocx_contracts::{UiScale, UiThemePreference};
use rocx_i18n::{Catalog, Locale, catalog};
use serde_json::json;

use crate::branding::{render_brand_logo, should_use_dark_branding};
use crate::cli::CliArgs;
use crate::feature_groups::FeatureGroup;
use crate::profile::{DesktopSettings, DocumentPreviewSize};
use crate::state::DocumentWindowState;
use crate::ui::classic::{ClassicToolbarKind, ToolbarToggleCallback};
use crate::ui::dialogs::{
    render_dropdown_index_selector, render_dropdown_selector, render_radio_selector,
};
use crate::ui::ribbon::{
    BackstageTemplateCard, PathCallback, QatSlotToggleCallback, filter_recent_files_for_sandbox,
};
use crate::ui::slot_widgets::{
    CustomUiDispatcher, SlotDispatcher, locale_display_name, lucide_15_icon, slot_icon,
    ui_theme_presets,
};
use crate::ui::template_previews::TemplatePreviewEntry;
use crate::ui::theme::ChromeUiTokens;

const MAX_SHORT_PARENT_CHARS: usize = 42;

/// Active section or view mode selected on the Start Screen left rail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StartScreenCategory {
    #[default]
    All,
    Recent,
    Templates,
    Settings,
}

/// Interactive Start Screen state stored on `DesktopChromeState`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StartScreenState {
    pub search_query: String,
    pub selected_category: StartScreenCategory,
    pub visible: bool,
}

/// Projected recent-document card shown in the Start Screen Recent Documents grid.
#[derive(Debug, Clone)]
pub struct StartScreenRecentItem {
    pub path: PathBuf,
    pub file_name: String,
    pub parent_display: String,
    pub format_badge: String,
    pub pinned: bool,
    pub preview: Option<TemplatePreviewEntry>,
}

/// Projected template card shown in the Start Screen Templates visual strip.
#[derive(Clone)]
pub struct StartScreenTemplateItem {
    pub title: String,
    pub subtitle: String,
    pub path: Option<PathBuf>,
    pub preview: Option<TemplatePreviewEntry>,
}

/// Pure view model projected from recent files, templates, sandbox, and search query.
#[derive(Clone, Default)]
pub struct StartScreenModel {
    pub recent_items: Vec<StartScreenRecentItem>,
    pub template_items: Vec<StartScreenTemplateItem>,
}

/// Callback for switching Start Screen rail category.
pub type StartCategoryCallback = Rc<dyn Fn(StartScreenCategory, &mut Window, &mut App)>;

/// Callback selecting a preview card size preset (`Small`, `Medium`, or `Large`).
pub type PreviewSizeCallback = Rc<dyn Fn(DocumentPreviewSize, &mut Window, &mut App)>;

mod start;
pub use self::start::{
    build_start_screen_model, build_start_screen_model_with_pins,
    build_start_screen_model_with_previews, format_badge_for_path, render_start_screen,
    shorten_parent_path, should_open_start_screen_on_launch,
};

pub(crate) use self::start::{render_preview_size_selector, render_section_collapse_button};

mod start_screen_settings;
pub(crate) use self::start_screen_settings::render_document_card_thumbnail;
#[cfg(test)]
use self::start_screen_settings::template_language_options;
use self::start_screen_settings::{
    render_card_thumbnail, render_start_screen_settings_panel, render_templates_strip,
};

/// Props passed to [`render_start_screen`].
pub struct StartScreenProps<'a> {
    pub state: &'a DocumentWindowState,
    pub model: &'a StartScreenModel,
    pub search_input: &'a Entity<InputState>,
    /// Independent filter for the settings language selector.
    pub language_search: &'a Entity<InputState>,
    pub template_language: &'static str,
    pub on_template_language: Rc<dyn Fn(&'static str, &mut Window, &mut App)>,
    pub tokens: ChromeUiTokens,
    pub on_new_blank: CustomUiDispatcher,
    pub on_open_document: CustomUiDispatcher,
    pub on_new_from_template: CustomUiDispatcher,
    pub on_open_settings: CustomUiDispatcher,
    pub on_open_document_library: CustomUiDispatcher,
    pub on_save_settings: CustomUiDispatcher,
    pub on_select_category: StartCategoryCallback,
    pub on_toggle_show_on_startup: CustomUiDispatcher,
    pub on_open_recent: PathCallback,
    pub on_toggle_pin_recent: PathCallback,
    pub on_remove_recent: PathCallback,
    pub on_new_from_template_path: PathCallback,
    pub on_slot: SlotDispatcher,
    pub on_toggle_qat_slot: QatSlotToggleCallback,
    pub on_reset_qat_slots: CustomUiDispatcher,
    pub on_toggle_classic_toolbar: ToolbarToggleCallback,
    pub on_open_features_settings: CustomUiDispatcher,
    pub on_run_setup_wizard: CustomUiDispatcher,
    pub on_set_recent_preview_size: PreviewSizeCallback,
    pub on_set_templates_preview_size: PreviewSizeCallback,
    pub on_toggle_recent_collapsed: CustomUiDispatcher,
    pub on_toggle_templates_collapsed: CustomUiDispatcher,
    pub on_close: CustomUiDispatcher,
}

struct StartRailButtonSpec {
    id: &'static str,
    icon: IconName,
    label: String,
    active: bool,
    primary: bool,
    fg: Hsla,
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
struct StartRailEntryMeta {
    id: &'static str,
    left_aligned: bool,
    left_inset_px: u8,
}

#[cfg(test)]
const fn start_rail_entry_specs() -> [StartRailEntryMeta; 9] {
    [
        StartRailEntryMeta {
            id: "start-screen-new-blank",
            left_aligned: true,
            left_inset_px: 8,
        },
        StartRailEntryMeta {
            id: "start-screen-open-doc",
            left_aligned: true,
            left_inset_px: 8,
        },
        StartRailEntryMeta {
            id: "start-screen-new-template",
            left_aligned: true,
            left_inset_px: 8,
        },
        StartRailEntryMeta {
            id: "start-screen-cat-all",
            left_aligned: true,
            left_inset_px: 8,
        },
        StartRailEntryMeta {
            id: "start-screen-cat-recent",
            left_aligned: true,
            left_inset_px: 8,
        },
        StartRailEntryMeta {
            id: "start-screen-document-library",
            left_aligned: true,
            left_inset_px: 8,
        },
        StartRailEntryMeta {
            id: "start-screen-cat-templates",
            left_aligned: true,
            left_inset_px: 8,
        },
        StartRailEntryMeta {
            id: "start-screen-open-settings",
            left_aligned: true,
            left_inset_px: 8,
        },
        StartRailEntryMeta {
            id: "start-screen-close",
            left_aligned: true,
            left_inset_px: 8,
        },
    ]
}

#[cfg(test)]
mod tests;
