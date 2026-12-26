//! Shared GPUI Chrome slot-widget helpers reused across Modern Ribbon and Classic Chrome (`R5`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _, DropdownButton};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, Size, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, ClickEvent, Context, DismissEvent, Entity, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, ScrollEvent, SharedString,
    StatefulInteractiveElement, Styled as _, Window, div, px, rgb,
};
use rocx_commands::{EditorSession, SlotShape, THEME_PRESETS, ThemePresetInfo};
use rocx_contracts::{
    AuthorColorIndex, CitationStyle, EditorMode, GridConfig, MarkupFilter, MarkupViewMode, PartId,
    UiScale, UiThemePreference,
};
use rocx_i18n::{Catalog, Locale, catalog};
use rocx_layout::{CompatibilityProfile, LineSpacingRule, RgbColor, StyleCascade, ThemeCatalog};

use crate::ui::dialogs::color_picker::{ColorPickerDispatcher, ColorPickerTarget};
use rocx_paint_ir::author_markup_color;
use rocx_store::{
    DocumentProtectionEdit, MasterSubDocEntry, OoxmlNode, OoxmlPackage, StyleKind, list_styles,
    read_document_protection,
};
use serde_json::{Value, json};

use crate::branding::lucide_icon_15px_path;
use crate::chrome_router::ProjectedSlot;
use crate::ui::help::{HELP_PRIORITY_CONTROL, HelpHitRegistry, HelpTarget, wrap_help_target};
use crate::ui::live_preview::{LivePreviewAction, LivePreviewDispatcher, LivePreviewTarget};
use crate::ui::theme::ChromeUiTokens;

/// Shared slot activation callback passed by workspace chrome hosts.
pub type SlotDispatcher = Rc<dyn Fn(&'static str, Option<Value>, &mut Window, &mut App)>;

/// Optional custom host callback (for example opening the Styles side pane from the gallery).
pub type CustomUiDispatcher = Rc<dyn Fn(&mut Window, &mut App)>;

/// Callback invoked when the user selects a linked subdocument from the top-bar Master menu.
pub type MasterSubDocOpenCallback = Rc<dyn Fn(String, &mut Window, &mut App)>;

/// Maximum number of inline live-styled chips rendered inside the Ribbon Styles gallery strip.
pub const MAX_RIBBON_STYLE_CHIPS: usize = 6;

/// Button box size (px) for Modern Ribbon icon slots.
pub(crate) const RIBBON_ICON_BUTTON_PX: f32 = 26.0;

/// Tall double-row button height (px) for Modern Ribbon (two 26px rows + 2px vertical gap).
pub(crate) const RIBBON_TALL_BUTTON_PX: f32 = 54.0;

mod slot_icon;
use self::slot_icon::wrap_dropdown_preset_scroll;
pub use self::slot_icon::{
    active_theme_preset_ids, collect_font_family_catalog, collect_package_font_names,
    collect_style_quick_picks, collect_style_quick_picks_with_cascade, default_param_for_slot,
    font_size_presets, highlight_color_swatches, line_spacing_presets, locale_display_name,
    page_color_swatches, shading_color_swatches, slot_icon, slot_tooltip_text, text_color_swatches,
    zoom_presets,
};
pub(crate) use self::slot_icon::{
    attach_hover_preview, attach_menu_dismiss_clear_preview, clear_live_preview_now,
    find_match_mode_icon, line_spacing_multiple_from_style, line_spacing_multiples_slice,
    lucide_15_icon, parse_rgb_hex_u24, partition_style_gallery_rows, step_preset_f32,
    step_preset_f64,
};

mod presets;
#[cfg(test)]
use self::presets::should_show_button_label;
use self::presets::style_ribbon_dropdown_button;
pub use self::presets::{
    clear_reviewer_filter_payload, column_presets, image_color_mode_presets, image_wrap_presets,
    line_numbers_presets, margin_presets, markup_mode_presets, orientation_presets,
    page_size_presets, paragraph_border_presets, render_projected_slot, render_slot_icon_button,
    shape_dash_presets, slot_click_params_for_event, table_align_presets, table_border_presets,
    toggle_markup_category_payload, toggle_reviewer_filter_payload,
};
pub(crate) use self::presets::{
    render_crop_mode_pill, should_attach_slot_dropdown_menu, should_dropdown_scroll,
};

mod borders_menu;
pub(in crate::ui) use self::borders_menu::paint_border_target_icon;
use self::borders_menu::render_borders_dropdown;
pub use self::borders_menu::{
    BORDER_STYLE_OPTIONS, BorderTargetIcon, border_target_payload, border_targets_for_context,
    normalize_border_style,
};

mod dropdown;
#[cfg(test)]
use self::dropdown::color_swatch_preview_target;
pub(crate) use self::dropdown::theme_swatch_strip;
use self::dropdown::{render_slot_color_split, render_slot_dropdown, rgba8_to_u24};

mod styles_more_dropdown;
pub(crate) use self::styles_more_dropdown::format_font_size_value;
pub use self::styles_more_dropdown::{
    editor_mode_icon, editor_mode_menu_options, editor_mode_menu_options_filtered,
    render_editor_mode_menu, ui_theme_icon, ui_theme_presets,
};
#[cfg(test)]
pub(crate) use self::styles_more_dropdown::{
    format_master_subdoc_menu_entry, master_subdoc_menu_scroll_params,
};
pub(crate) use self::styles_more_dropdown::{
    populate_show_markup_menu, render_master_subdocs_menu_button,
};
use self::styles_more_dropdown::{
    render_font_family_dropdown, render_font_size_dropdown, render_hover_preview_option_dropdown,
    render_markup_mode_dropdown, render_show_markup_dropdown, render_simple_option_dropdown,
    render_styles_gallery_widget, render_table_grid_dropdown, render_theme_dropdown,
    render_ui_scale_dropdown,
};

/// Maximum font family names placed into the scrollable font dropdown menu.
const MAX_FONT_DROPDOWN_ITEMS: usize = 200;

/// Word-canonical fonts pinned to the top of the font family picker.
const PINNED_WORD_FONTS: &[&str] = &[
    "Calibri",
    "Cambria",
    "Times New Roman",
    "Arial",
    "Courier New",
    "Century Gothic",
    "Segoe UI",
    "Carlito",
    "Caladea",
    "Liberation Sans",
    "Liberation Serif",
    "Liberation Mono",
    "Selawik",
    "TeX Gyre Adventor",
];

const FONT_SIZE_PRESETS: &[f32] = &[
    8.0, 9.0, 10.0, 11.0, 12.0, 14.0, 16.0, 18.0, 20.0, 22.0, 24.0, 26.0, 28.0, 36.0, 48.0, 72.0,
];

/// Style preview metadata derived from `StyleCascade` for live gallery chips and menus.
#[derive(Debug, Clone, PartialEq)]
pub struct StyleQuickPick {
    pub style_id: String,
    pub display_name: String,
    pub font_family: Option<String>,
    pub font_size_pt: f32,
    pub bold: bool,
    pub italic: bool,
    pub color_rgb: Option<u32>,
    pub is_heading: bool,
    pub ui_priority: u32,
}

/// Shared host context passed into slot widget renderers (`ui/ribbon.rs`, `ui/classic.rs`).
#[derive(Clone)]
pub struct SlotRenderContext<'a> {
    pub id_prefix: &'static str,
    pub locale: Locale,
    pub compact: bool,
    pub fonts: &'a Arc<[String]>,
    pub styles: &'a [StyleQuickPick],
    pub active_style_id: Option<&'a str>,
    pub citation_style: CitationStyle,
    pub active_color_scheme: Option<&'static str>,
    pub active_font_scheme: Option<&'static str>,
    pub current_font_family: &'a str,
    pub current_font_size_pt: f32,
    pub font_size_input: Option<&'a Entity<InputState>>,
    pub active_slot_colors: Option<&'a crate::state::ToolbarColorFeedback>,
    pub in_table: bool,
    pub active_border_style: &'static str,
    pub on_set_border_style: Option<Rc<dyn Fn(&'static str, &mut Window, &mut App)>>,
    pub current_line_spacing_multiple: f64,
    pub current_zoom: f64,
    pub markup_mode: MarkupViewMode,
    pub markup_filter: &'a MarkupFilter,
    pub ui_theme_preference: UiThemePreference,
    pub ui_scale: UiScale,
    pub grid_config: GridConfig,
    pub reviewers: &'a [String],
    pub author_colors: &'a BTreeMap<String, AuthorColorIndex>,
    pub image_crop_mode: bool,
    pub hf_header_distance_twips: i32,
    pub hf_footer_distance_twips: i32,
    pub tokens: ChromeUiTokens,
    pub on_slot: SlotDispatcher,
    pub on_open_styles_pane: Option<CustomUiDispatcher>,
    pub on_live_preview: Option<LivePreviewDispatcher>,
    pub on_open_color_picker: Option<ColorPickerDispatcher>,
    pub help_registry: Option<&'a HelpHitRegistry>,
}

impl SlotRenderContext<'_> {
    /// Returns the active RGB (`0xRRGGBB`) feedback color for `slot_id`, if any.
    #[must_use]
    pub fn active_slot_color(&self, slot_id: &str) -> Option<u32> {
        self.active_slot_colors
            .and_then(|fb| fb.active_color(slot_id))
    }
}

/// Color swatch tuple: `(payload_value, i18n_color_key, preview_rgb_u24)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorSwatch {
    pub payload: &'static str,
    pub label_key: &'static str,
    pub rgb_hex: u32,
}

const TEXT_COLOR_SWATCHES: &[ColorSwatch] = &[
    ColorSwatch {
        payload: "auto",
        label_key: "colorPicker.automatic",
        rgb_hex: 0x111827,
    },
    ColorSwatch {
        payload: "000000",
        label_key: "colorPicker.colors.black",
        rgb_hex: 0x000000,
    },
    ColorSwatch {
        payload: "C00000",
        label_key: "colorPicker.colors.darkRed",
        rgb_hex: 0xC00000,
    },
    ColorSwatch {
        payload: "FF0000",
        label_key: "colorPicker.colors.red",
        rgb_hex: 0xFF0000,
    },
    ColorSwatch {
        payload: "ED7D31",
        label_key: "colorPicker.colors.orange",
        rgb_hex: 0xED7D31,
    },
    ColorSwatch {
        payload: "FFC000",
        label_key: "colorPicker.colors.yellow",
        rgb_hex: 0xFFC000,
    },
    ColorSwatch {
        payload: "548235",
        label_key: "colorPicker.colors.darkGreen",
        rgb_hex: 0x548235,
    },
    ColorSwatch {
        payload: "70AD47",
        label_key: "colorPicker.colors.green",
        rgb_hex: 0x70AD47,
    },
    ColorSwatch {
        payload: "4472C4",
        label_key: "colorPicker.colors.blue",
        rgb_hex: 0x4472C4,
    },
    ColorSwatch {
        payload: "1F4E79",
        label_key: "colorPicker.colors.darkBlue",
        rgb_hex: 0x1F4E79,
    },
    ColorSwatch {
        payload: "7030A0",
        label_key: "colorPicker.colors.purple",
        rgb_hex: 0x7030A0,
    },
    ColorSwatch {
        payload: "595959",
        label_key: "colorPicker.colors.darkGray",
        rgb_hex: 0x595959,
    },
    ColorSwatch {
        payload: "BFBFBF",
        label_key: "colorPicker.colors.lightGray",
        rgb_hex: 0xBFBFBF,
    },
];

const HIGHLIGHT_SWATCHES: &[ColorSwatch] = &[
    ColorSwatch {
        payload: "none",
        label_key: "colorPicker.noColor",
        rgb_hex: 0xFFFFFF,
    },
    ColorSwatch {
        payload: "yellow",
        label_key: "colorPicker.colors.yellow",
        rgb_hex: 0xFFFF00,
    },
    ColorSwatch {
        payload: "green",
        label_key: "colorPicker.colors.green",
        rgb_hex: 0x00FF00,
    },
    ColorSwatch {
        payload: "cyan",
        label_key: "colorPicker.colors.cyan",
        rgb_hex: 0x00FFFF,
    },
    ColorSwatch {
        payload: "magenta",
        label_key: "colorPicker.colors.magenta",
        rgb_hex: 0xFF00FF,
    },
    ColorSwatch {
        payload: "blue",
        label_key: "colorPicker.colors.blue",
        rgb_hex: 0x0000FF,
    },
    ColorSwatch {
        payload: "red",
        label_key: "colorPicker.colors.red",
        rgb_hex: 0xFF0000,
    },
    ColorSwatch {
        payload: "darkBlue",
        label_key: "colorPicker.colors.darkBlue",
        rgb_hex: 0x000080,
    },
    ColorSwatch {
        payload: "darkGreen",
        label_key: "colorPicker.colors.darkGreen",
        rgb_hex: 0x008000,
    },
    ColorSwatch {
        payload: "darkGray",
        label_key: "colorPicker.colors.darkGray",
        rgb_hex: 0x808080,
    },
    ColorSwatch {
        payload: "lightGray",
        label_key: "colorPicker.colors.lightGray",
        rgb_hex: 0xD3D3D3,
    },
];

const SHADING_SWATCHES: &[ColorSwatch] = &[
    ColorSwatch {
        payload: "clear",
        label_key: "colorPicker.noColor",
        rgb_hex: 0xFFFFFF,
    },
    ColorSwatch {
        payload: "F3F4F6",
        label_key: "colorPicker.colors.lightGray",
        rgb_hex: 0xF3F4F6,
    },
    ColorSwatch {
        payload: "D9E1F2",
        label_key: "colorPicker.colors.lightBlue",
        rgb_hex: 0xD9E1F2,
    },
    ColorSwatch {
        payload: "E2EFDA",
        label_key: "colorPicker.colors.lightGreen",
        rgb_hex: 0xE2EFDA,
    },
    ColorSwatch {
        payload: "FFF2CC",
        label_key: "colorPicker.colors.yellow",
        rgb_hex: 0xFFF2CC,
    },
    ColorSwatch {
        payload: "FCE4D6",
        label_key: "colorPicker.colors.orange",
        rgb_hex: 0xFCE4D6,
    },
    ColorSwatch {
        payload: "D9D9D9",
        label_key: "colorPicker.colors.darkGray",
        rgb_hex: 0xD9D9D9,
    },
];

const PAGE_COLOR_SWATCHES: &[ColorSwatch] = &[
    ColorSwatch {
        payload: "clear",
        label_key: "colorPicker.noColor",
        rgb_hex: 0xFFFFFF,
    },
    ColorSwatch {
        payload: "F3F4F6",
        label_key: "colorPicker.colors.lightGray",
        rgb_hex: 0xF3F4F6,
    },
    ColorSwatch {
        payload: "DDEBF7",
        label_key: "colorPicker.colors.lightBlue",
        rgb_hex: 0xDDEBF7,
    },
    ColorSwatch {
        payload: "E2EFDA",
        label_key: "colorPicker.colors.lightGreen",
        rgb_hex: 0xE2EFDA,
    },
    ColorSwatch {
        payload: "FFF2CC",
        label_key: "colorPicker.colors.yellow",
        rgb_hex: 0xFFF2CC,
    },
    ColorSwatch {
        payload: "FCE4D6",
        label_key: "colorPicker.colors.orange",
        rgb_hex: 0xFCE4D6,
    },
    ColorSwatch {
        payload: "D9D9D9",
        label_key: "colorPicker.colors.darkGray",
        rgb_hex: 0xD9D9D9,
    },
    ColorSwatch {
        payload: "4472C4",
        label_key: "colorPicker.colors.blue",
        rgb_hex: 0x4472C4,
    },
];

/// Preset table dimensions `(rows, cols)` shared between Ribbon and Classic Table menus.
pub const TABLE_SIZE_PRESETS: &[(u32, u32)] = &[(2, 2), (3, 3), (4, 3), (5, 4)];

/// Grid spacing presets in typographic points for `"view.gridConfig"`.
pub const GRID_SPACING_PRESETS_PT: &[f32] = &[6.0, 9.0, 12.0, 18.0, 24.0, 36.0, 72.0];

/// Baseline grid vertical step presets in typographic points for `"view.gridConfig"`.
pub const BASELINE_STEP_PRESETS_PT: &[f32] = &[8.0, 10.0, 12.0, 14.0, 16.0, 18.0, 24.0];

/// Option entry displayed inside the Editor Mode (`Editing` / `Reviewing` / `Viewing`) selector menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorModeOption {
    pub mode: EditorMode,
    pub icon: IconName,
    pub label: String,
    pub description: String,
    pub active: bool,
    pub enabled: bool,
    pub disabled_reason: Option<String>,
}

const MASTER_SUBDOC_SCROLL_THRESHOLD: usize = 8;
const MASTER_SUBDOC_MENU_MAX_HEIGHT_PX: f32 = 280.0;
const MASTER_SUBDOC_SCROLLBAR_GUTTER_PX: f32 = 16.0;

#[cfg(test)]
mod tests;
