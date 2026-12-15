//! Shared GPUI Chrome slot-widget helpers reused across Modern Ribbon and Classic Chrome (`R5`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _, DropdownButton};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, Size, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, ClickEvent, Context, DismissEvent, FontWeight,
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

/// Splits ribbon Style Gallery chips into top and bottom rows (up to 3 chips per row).
#[must_use]
pub(crate) fn partition_style_gallery_rows(
    chips: &[StyleQuickPick],
) -> (&[StyleQuickPick], &[StyleQuickPick]) {
    let capped = chips.len().min(MAX_RIBBON_STYLE_CHIPS);
    let slice = &chips[..capped];
    let split = slice.len().min(3);
    slice.split_at(split)
}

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

pub(crate) fn attach_hover_preview<E: StatefulInteractiveElement>(
    el: E,
    target: Option<LivePreviewTarget>,
    preview: Option<&LivePreviewDispatcher>,
) -> E {
    if let (Some(tgt), Some(cb)) = (target, preview) {
        let enter_tgt = tgt.clone();
        let cb_owned = Rc::clone(cb);
        el.on_hover(move |hovered, window, app| {
            let action = if *hovered {
                LivePreviewAction::HoverEnter(enter_tgt.clone())
            } else {
                LivePreviewAction::HoverLeave(tgt.clone())
            };
            cb_owned(action, window, app);
        })
    } else {
        el
    }
}

pub(crate) fn attach_menu_dismiss_clear_preview(
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
    preview: Option<&LivePreviewDispatcher>,
) {
    if let Some(cb) = preview.cloned() {
        let menu_entity = cx.entity();
        window
            .subscribe(&menu_entity, cx, move |_, _: &DismissEvent, window, app| {
                cb(LivePreviewAction::Clear, window, app);
            })
            .detach();
    }
}

pub(crate) fn clear_live_preview_now(
    preview: Option<&LivePreviewDispatcher>,
    window: &mut Window,
    app: &mut App,
) {
    if let Some(cb) = preview {
        cb(LivePreviewAction::Clear, window, app);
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

/// Line-spacing presets in line multiples; mirrors `line_spacing_presets()`.
#[must_use]
pub(crate) fn line_spacing_multiples_slice() -> &'static [f64] {
    &[1.0, 1.15, 1.5, 2.0, 2.5, 3.0]
}

/// Steps `current` by `delta` entries inside an ascending `presets` slice, clamping at bounds.
#[must_use]
pub(crate) fn step_preset_f32(presets: &[f32], current: f32, delta: i32) -> f32 {
    let as_f64: Vec<f64> = presets.iter().map(|&v| f64::from(v)).collect();
    step_preset_f64(&as_f64, f64::from(current), delta) as f32
}

/// Steps `current` by `delta` entries inside an ascending `f64` `presets` slice, clamping at bounds.
#[must_use]
pub(crate) fn step_preset_f64(presets: &[f64], current: f64, delta: i32) -> f64 {
    if presets.is_empty() {
        return current;
    }
    let last = presets.len().saturating_sub(1);
    if delta == 0 || !current.is_finite() {
        return presets[0];
    }
    let eps = 1e-4;
    if let Some((idx, _)) = presets
        .iter()
        .enumerate()
        .find(|(_, v)| (**v - current).abs() <= eps)
    {
        let target = if delta > 0 {
            idx.saturating_add(delta.unsigned_abs() as usize).min(last)
        } else {
            idx.saturating_sub(delta.unsigned_abs() as usize)
        };
        return presets[target];
    }
    if delta > 0 {
        let base = presets
            .iter()
            .position(|&v| v > current + eps)
            .unwrap_or(last);
        let extra = delta.unsigned_abs().saturating_sub(1) as usize;
        presets[base.saturating_add(extra).min(last)]
    } else {
        let base = presets
            .iter()
            .rposition(|&v| v < current - eps)
            .unwrap_or(0);
        let extra = delta.unsigned_abs().saturating_sub(1) as usize;
        presets[base.saturating_sub(extra)]
    }
}

fn wrap_dropdown_preset_scroll<F>(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    child: AnyElement,
    on_step: F,
) -> AnyElement
where
    F: Fn(i32, &mut Window, &mut App) + 'static,
{
    if !slot.state.enabled {
        return child;
    }
    let id = SharedString::from(format!("{}-scroll-{}", ctx.id_prefix, slot.descriptor.id));
    div()
        .id(id)
        .on_scroll(move |ev: &ScrollEvent, window, app| {
            let dir = crate::ui::dialogs::steppers_previews::scroll_direction_from_delta(ev.delta);
            if dir == 0 {
                return;
            }
            app.stop_propagation();
            window.prevent_default();
            let modifier =
                crate::ui::dialogs::steppers_previews::step_modifier_from_gpui(ev.modifiers);
            let step = dir
                * if modifier == crate::measurement::StepModifier::Coarse {
                    2
                } else {
                    1
                };
            on_step(step, window, app);
        })
        .child(child)
        .into_any_element()
}

/// Returns line-spacing multiple for toolbar scroll stepping from resolved `LineSpacing`.
#[must_use]
pub(crate) fn line_spacing_multiple_from_style(ls: rocx_layout::LineSpacing) -> f64 {
    if ls.rule == LineSpacingRule::Auto && ls.value.is_finite() && ls.value > 0.0 {
        (ls.value / 240.0).clamp(0.5, 5.0)
    } else {
        1.15
    }
}

/// Returns standard Word point sizes for the Font Size dropdown.
#[must_use]
pub const fn font_size_presets() -> &'static [f32] {
    FONT_SIZE_PRESETS
}

/// Returns line-spacing multiple presets paired with display labels.
#[must_use]
pub const fn line_spacing_presets() -> &'static [(f64, &'static str)] {
    &[
        (1.0, "1.0"),
        (1.15, "1.15"),
        (1.5, "1.5"),
        (2.0, "2.0"),
        (2.5, "2.5"),
        (3.0, "3.0"),
    ]
}

/// Preset table dimensions `(rows, cols)` shared between Ribbon and Classic Table menus.
pub const TABLE_SIZE_PRESETS: &[(u32, u32)] = &[(2, 2), (3, 3), (4, 3), (5, 4)];

/// Returns zoom presets `(factor, label)` for `view.zoom`.
#[must_use]
pub const fn zoom_presets() -> &'static [(f64, &'static str)] {
    &[
        (0.5, "50%"),
        (0.75, "75%"),
        (1.0, "100%"),
        (1.25, "125%"),
        (1.5, "150%"),
        (2.0, "200%"),
    ]
}

/// Returns text color swatches for `text.color`.
#[must_use]
pub const fn text_color_swatches() -> &'static [ColorSwatch] {
    TEXT_COLOR_SWATCHES
}

/// Returns highlight color swatches for `text.highlight`.
#[must_use]
pub const fn highlight_color_swatches() -> &'static [ColorSwatch] {
    HIGHLIGHT_SWATCHES
}

/// Returns fill swatches for `paragraph.shading` and `table.cellFill`.
#[must_use]
pub const fn shading_color_swatches() -> &'static [ColorSwatch] {
    SHADING_SWATCHES
}

/// Returns paper color swatches for `design.pageColor`.
#[must_use]
pub const fn page_color_swatches() -> &'static [ColorSwatch] {
    PAGE_COLOR_SWATCHES
}

/// Returns localized display name for any supported UI locale.
#[must_use]
pub const fn locale_display_name(locale: Locale) -> &'static str {
    match locale {
        Locale::Ar => "العربية",
        Locale::De => "Deutsch",
        Locale::En => "English",
        Locale::Es => "Español",
        Locale::Fr => "Français",
        Locale::He => "עברית",
        Locale::Hi => "हिन्दी",
        Locale::Id => "Bahasa Indonesia",
        Locale::Ja => "日本語",
        Locale::Ko => "한국어",
        Locale::Pl => "Polski",
        Locale::PtBr => "Português (Brasil)",
        Locale::Ru => "Русский",
        Locale::Tr => "Türkçe",
        Locale::ZhCn => "简体中文",
    }
}

/// Extracts declared font names from `word/fontTable.xml` in `pkg` (if present).
#[must_use]
pub fn collect_package_font_names(pkg: &OoxmlPackage) -> Vec<String> {
    let Ok(font_part_id) = PartId::new("word/fontTable.xml") else {
        return Vec::new();
    };
    let Some(part) = pkg.part(&font_part_id) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for node in &part.root.children {
        if let OoxmlNode::Element(el) = node
            && el.is_wml("font")
            && let Some(name) = el.wml_attr("name")
        {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                names.push(trimmed.to_owned());
            }
        }
    }
    names
}

/// Builds a case-insensitively deduplicated font catalog combining pinned Word defaults,
/// bundled metric twins, document font names, and OS fonts.
#[must_use]
pub fn collect_font_family_catalog(system_fonts: &[String], doc_fonts: &[String]) -> Vec<String> {
    let mut seen_lower = BTreeSet::new();
    let mut out = Vec::new();

    for family in PINNED_WORD_FONTS {
        if seen_lower.insert(family.to_ascii_lowercase()) {
            out.push((*family).to_owned());
        }
    }

    let mut extra = Vec::new();
    for raw in doc_fonts.iter().chain(system_fonts.iter()) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if seen_lower.insert(lower) {
            extra.push(trimmed.to_owned());
        }
    }
    extra.sort_by_key(|name| name.to_ascii_lowercase());
    out.extend(extra.into_iter().take(MAX_FONT_DROPDOWN_ITEMS));
    out
}

/// Collects deterministic quick-pick style previews from `session` using a pre-built [`StyleCascade`].
#[must_use]
pub fn collect_style_quick_picks_with_cascade(
    session: &EditorSession,
    cascade: &StyleCascade,
) -> Vec<StyleQuickPick> {
    let pkg = session.package();
    let base_run = cascade.doc_defaults_run_style();
    let mut defs = list_styles(pkg);
    defs.sort_by(|a, b| {
        let an = if a.name.trim().is_empty() {
            a.style_id.as_str()
        } else {
            a.name.as_str()
        };
        let bn = if b.name.trim().is_empty() {
            b.style_id.as_str()
        } else {
            b.name.as_str()
        };
        a.ui_priority
            .unwrap_or(999)
            .cmp(&b.ui_priority.unwrap_or(999))
            .then_with(|| an.cmp(bn))
            .then_with(|| a.style_id.cmp(&b.style_id))
    });

    let mut picks = Vec::new();
    for def in defs {
        if !matches!(def.kind, StyleKind::Paragraph | StyleKind::Character) || def.semi_hidden {
            continue;
        }
        let resolved_run = match def.kind {
            StyleKind::Paragraph => {
                cascade
                    .resolve_paragraph(Some(&def.style_id), None, None)
                    .default_run_style
            }
            StyleKind::Character => cascade.resolve_run(&base_run, Some(&def.style_id), None),
            StyleKind::Table | StyleKind::Numbering => continue,
        };
        let display_name = if def.name.trim().is_empty() {
            def.style_id.clone()
        } else {
            def.name.clone()
        };
        let color_rgb = resolved_run
            .color
            .map(|c| (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b));
        let lower_id = def.style_id.to_ascii_lowercase();
        let is_heading =
            lower_id.starts_with("heading") || lower_id == "title" || lower_id == "subtitle";

        picks.push(StyleQuickPick {
            style_id: def.style_id,
            display_name,
            font_family: resolved_run.font_family.as_deref().map(str::to_owned),
            font_size_pt: resolved_run.font_size_pt,
            bold: resolved_run.is_bold(),
            italic: resolved_run.is_italic(),
            color_rgb,
            is_heading,
            ui_priority: def.ui_priority.unwrap_or(999),
        });
    }
    picks
}

/// Collects deterministic quick-pick style previews from the active package via `StyleCascade`.
#[must_use]
pub fn collect_style_quick_picks(session: &EditorSession) -> Vec<StyleQuickPick> {
    let pkg = session.package();
    let theme = ThemeCatalog::from_package(pkg);
    let compat = CompatibilityProfile::from_package(pkg);
    let cascade = StyleCascade::from_package(pkg, &theme, &compat);
    collect_style_quick_picks_with_cascade(session, &cascade)
}

/// Identifies matching built-in theme color and font scheme preset IDs from `pkg`.
#[must_use]
pub fn active_theme_preset_ids(pkg: &OoxmlPackage) -> (Option<&'static str>, Option<&'static str>) {
    let theme = ThemeCatalog::from_package(pkg);
    let accent1 = theme.resolve_color("accent1");
    let accent2 = theme.resolve_color("accent2");
    let color_id = THEME_PRESETS.iter().find_map(|preset| {
        let p1 = RgbColor::from_hex(preset.accents[0]);
        let p2 = RgbColor::from_hex(preset.accents[1]);
        (accent1 == p1 && accent2 == p2).then_some(preset.id)
    });
    let major = theme.fonts().major_latin.as_deref();
    let minor = theme.fonts().minor_latin.as_deref();
    let font_id = THEME_PRESETS.iter().find_map(|preset| {
        (major == Some(preset.major_latin) && minor == Some(preset.minor_latin))
            .then_some(preset.id)
    });
    (color_id, font_id)
}

#[must_use]
pub(crate) fn lucide_15_icon(icon: IconName) -> Icon {
    Icon::default().path(lucide_icon_15px_path(icon))
}

/// Maps a [`rocx_commands::FindMatchMode`] to the shared Lucide icon used by both the Find sidepanel and Find & Replace dialog.
#[must_use]
pub(crate) const fn find_match_mode_icon(mode: rocx_commands::FindMatchMode) -> IconName {
    match mode {
        rocx_commands::FindMatchMode::Literal => IconName::Type,
        rocx_commands::FindMatchMode::Regex => IconName::Regex,
        rocx_commands::FindMatchMode::Wildcard => IconName::Asterisk,
    }
}

#[must_use]
pub(crate) fn parse_rgb_hex_u24(hex: &str) -> u32 {
    RgbColor::from_hex(hex).map_or(0x4472C4, |c| {
        (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b)
    })
}

/// Maps any `SlotId` to an explicit `IconName` from `gpui_kit_assets`.
#[must_use]
pub fn slot_icon(slot_id: &str) -> IconName {
    match slot_id {
        "file.startScreen" => IconName::House,
        "file.documentLibrary" => IconName::BookOpen,
        "file.new" => IconName::FilePlus,
        "file.newFromTemplate" => IconName::FileBadge,
        "file.open" => IconName::FolderOpen,
        "file.save" => IconName::Save,
        "file.saveAs" => IconName::SavePen,
        "file.exportMarkdown" | "file.exportTxt" => IconName::FileText,
        "file.exportOdt" => IconName::FileOutput,
        "file.exportFodt" => IconName::FileBraces,
        "file.exportHwpx" => IconName::FileOutput,
        "file.exportPdf" => IconName::FileDown,
        "file.exportRtf" => IconName::FileType,
        "file.exportHtml" => IconName::FileCodeCorner,
        "file.exportEpub" => IconName::BookText,
        "file.exportMulti" => IconName::FolderOutput,
        "file.print" => IconName::Printer,
        "file.updateAttachedTemplate" => IconName::LayoutPanelTop,
        "file.exit" => IconName::LogOut,
        "edit.undo" => IconName::Undo,
        "edit.redo" => IconName::Redo,
        "edit.cut" => IconName::Scissors,
        "edit.copy" => IconName::Copy,
        "edit.paste" => IconName::ClipboardPaste,
        "edit.pastePlain" => IconName::ClipboardType,
        "edit.pasteSpecial" => IconName::ClipboardList,
        "edit.formatPainter" => IconName::Paintbrush,
        "edit.find" => IconName::Search,
        "edit.replace" => IconName::Replace,
        "edit.selectAll" => IconName::SquareDashedMousePointer,
        "text.bold" => IconName::Bold,
        "text.italic" => IconName::Italic,
        "text.underline" => IconName::Underline,
        "text.strike" => IconName::Strikethrough,
        "text.superscript" => IconName::Superscript,
        "text.subscript" => IconName::Subscript,
        "text.color" => IconName::Palette,
        "text.highlight" => IconName::Highlighter,
        "text.clearFormatting" => IconName::Eraser,
        "font.family" => IconName::Type,
        "font.size" => IconName::ALargeSmall,
        "format.font" => IconName::ALargeSmall,
        "format.paragraph" => IconName::SquarePilcrow,
        "format.tabs" => IconName::ListIndentIncrease,
        "format.bordersAndShading" => IconName::Grid2x2,
        "format.emphasisMark" => IconName::Sparkles,
        "format.ruby" => IconName::Type,
        "design.themes" => IconName::SwatchBook,
        "design.colors" => IconName::Palette,
        "design.fonts" => IconName::Type,
        "design.pageColor" => IconName::PaintBucket,
        "design.pageBorders" => IconName::Frame,
        "paragraph.alignLeft" => IconName::TextAlignStart,
        "paragraph.alignCenter" => IconName::TextAlignCenter,
        "paragraph.alignRight" => IconName::TextAlignEnd,
        "paragraph.alignJustify" => IconName::TextAlignJustify,
        "paragraph.lineSpacing" => IconName::ListChevronsUpDown,
        "paragraph.borders" => IconName::Grid3x3,
        "paragraph.listBullet" => IconName::List,
        "paragraph.listOrdered" => IconName::ListOrdered,
        "paragraph.multilevelList" => IconName::ListTree,
        "paragraph.chapterNumbering" => IconName::BookOpenText,
        "paragraph.restartNumbering" => IconName::ListRestart,
        "paragraph.continueNumbering" => IconName::ListEnd,
        "paragraph.decreaseIndent" => IconName::ListIndentDecrease,
        "paragraph.increaseIndent" => IconName::ListIndentIncrease,
        "paragraph.shading" | "table.cellFill" => IconName::PaintBucket,
        "paragraph.contextualSpacing" => IconName::ChevronsUpDown,
        "styles.gallery" | "styles.manage" => IconName::SwatchBook,
        "styles.new" => IconName::Sparkles,
        "styles.modify" => IconName::Pencil,
        "style.updateFromSelection" => IconName::RotateCw,
        "styles.inspector" => IconName::ScanEye,
        "insert.table" => IconName::Table,
        "table.properties" => IconName::TableProperties,
        "table.editTableStyle" => IconName::Table2,
        "table.cellBorders" => IconName::Grid3x3,
        "table.cellAlign" => IconName::AlignVerticalJustifyCenter,
        "table.rowHeight" => IconName::Rows3,
        "table.insertRowAbove" => IconName::BetweenHorizontalEnd,
        "table.insertRowBelow" => IconName::BetweenHorizontalStart,
        "table.insertColumnLeft" => IconName::BetweenVerticalEnd,
        "table.insertColumnRight" => IconName::BetweenVerticalStart,
        "table.deleteRow" => IconName::TableRowsSplit,
        "table.deleteColumn" => IconName::TableColumnsSplit,
        "table.mergeCells" => IconName::TableCellsMerge,
        "table.splitCell" => IconName::TableCellsSplit,
        "table.formula" => IconName::SquareFunction,
        "table.sort" => IconName::ArrowDownAZ,
        "table.convertTextToTable" => IconName::Table2,
        "table.convertTableToText" => IconName::TextAlignStart,
        "insert.image" => IconName::ImagePlus,
        "image.resize" => IconName::Scaling,
        "image.properties" => IconName::ImageUpscale,
        "image.wrap" => IconName::TextWrap,
        "image.colorMode" => IconName::Palette,
        "image.compress" => IconName::Minimize2,
        "image.resetEffects" => IconName::RotateCcw,
        "image.crop" => IconName::Crop,
        "image.rotateClockwise" => IconName::RotateCw,
        "image.flipHorizontal" => IconName::FlipHorizontal2,
        "image.flipVertical" => IconName::FlipVertical2,
        "image.delete" => IconName::ImageOff,
        "insert.hyperlink" => IconName::Link,
        "insert.bookmark" => IconName::BookmarkPlus,
        "insert.toc" | "insert.tableOfFigures" => IconName::TableOfContents,
        "insert.caption" => IconName::Tag,
        "insert.crossReference" => IconName::Link2,
        "fields.updateAll" => IconName::RotateCw,
        "insert.markIndexEntry" => IconName::BookMarked,
        "insert.markTcEntry" => IconName::BookText,
        "insert.index" => IconName::ListTree,
        "index.applyConcordance" => IconName::ScanSearch,
        "bibliography.insertCitation" => IconName::BookOpenText,
        "bibliography.manageSources" => IconName::BookOpen,
        "bibliography.style" => IconName::SwatchBook,
        "bibliography.insertBibliography" => IconName::TextQuote,
        "master.manage" => IconName::BookOpenText,
        "master.convertToMaster" => IconName::SquareSplitVertical,
        "master.applyTemplateToAll" => IconName::LayoutTemplate,
        "master.showDocument" => IconName::BookOpen,
        "master.expandCollapse" => IconName::UnfoldVertical,
        "master.createSubDocument" => IconName::FileOutput,
        "master.insertSubDocument" => IconName::FilePlus,
        "master.unlinkSubDocument" => IconName::Link,
        "master.mergeSubDocuments" => IconName::FoldVertical,
        "master.splitSubDocument" => IconName::SquareSplitVertical,
        "master.toggleLock" => IconName::Lock,
        "insert.watermark" => IconName::Droplet,
        "insert.pageBreak" | "insert.sectionBreakContinuous" => IconName::SeparatorHorizontal,
        "insert.sectionBreakNextPage" => IconName::UnfoldVertical,
        "insert.sectionBreakEvenPage" | "insert.sectionBreakOddPage" => IconName::Columns2,
        "insert.header" => IconName::PanelTop,
        "insert.footer" => IconName::PanelBottom,
        "insert.pageNumber" => IconName::Hash,
        "insert.footnote" => IconName::PanelBottomOpen,
        "insert.endnote" => IconName::ListEnd,
        "insert.contentControl" => IconName::SquareDashedText,
        "form.properties" => IconName::Settings,
        "form.designMode" => IconName::FilePenLine,
        "form.prevField" => IconName::ChevronLeft,
        "form.nextField" => IconName::ChevronRight,
        "form.validateAll" => IconName::CircleCheck,
        "form.removeControl" => IconName::Trash,
        "insert.equation" => IconName::Sigma,
        "layout.columns" => IconName::Columns3,
        "layout.lineNumbers" => IconName::ListOrdered,
        "layout.hyphenation" => IconName::ListMinus,
        "layout.paragraphComposer" => IconName::TextWrap,
        "layout.margins" => IconName::PanelLeftRightDashed,
        "layout.orientation" => IconName::RectangleHorizontal,
        "layout.pageSize" => IconName::Scaling,
        "layout.pageSetup" => IconName::FileSliders,
        "view.printLayout" => IconName::LayoutTemplate,
        "view.webLayout" => IconName::Globe,
        "view.draftView" => IconName::ScrollText,
        "view.outlineView" => IconName::ListTree,
        "view.readMode" => IconName::BookOpen,
        "view.editorMode" => IconName::Pencil,
        "view.fullScreen" => IconName::Maximize,
        "view.printPreview" => IconName::ScanEye,
        "view.singlePage" => IconName::FileImage,
        "view.multiPage" => IconName::Columns2,
        "view.bookView" => IconName::BookOpenText,
        "view.hideWhitespace" => IconName::FoldVertical,
        "view.splitView" => IconName::SquareSplitVertical,
        "view.splitSideBySide" => IconName::SquareSplitHorizontal,
        "outline.promote" => IconName::ArrowLeft,
        "outline.demote" => IconName::ArrowRight,
        "outline.demoteToBody" => IconName::ChevronsRight,
        "outline.moveUp" => IconName::ArrowUp,
        "outline.moveDown" => IconName::ArrowDown,
        "view.ruler" => IconName::Ruler,
        "view.paragraphMarks" => IconName::Pilcrow,
        "view.navigationPane" => IconName::PanelLeft,
        "view.zoom_in" | "view.zoom" => IconName::ZoomIn,
        "view.zoom_out" => IconName::ZoomOut,
        "view.zoom_fit_width" => IconName::MoveHorizontal,
        "view.zoom_fit_page" => IconName::Maximize2,
        "view.zoom_optimal" => IconName::ScanSearch,
        "view.setLocale" | "tools.language" => IconName::Globe,
        "view.theme" => IconName::Contrast,
        "view.darkCanvas" => IconName::Moon,
        "view.gridlines" => IconName::Grid3x3,
        "view.snapToGrid" => IconName::Magnet,
        "view.baselineGrid" => IconName::Baseline,
        "view.boundaries" => IconName::SquareDashed,
        "view.gridConfig" => IconName::RulerDimensionLine,
        "view.chrome_mode" => IconName::PanelRight,
        "view.direction" => IconName::ArrowLeftRight,
        "tools.spelling" => IconName::SpellCheck,
        "tools.compliance" => IconName::CheckCheck,
        "tools.languagesOverview" => IconName::Languages,
        "tools.thesaurus" => IconName::BookSearch,
        "tools.dictionaries" => IconName::BookA,
        "tools.wordCount" => IconName::BookOpen,
        "tools.fontViewer" => IconName::ALargeSmall,
        "tools.mailMerge" => IconName::FileOutput,
        "review.track_changes" => IconName::FilePenLine,
        "review.markup_mode" => IconName::Eye,
        "review.show_markup" | "review.reviewer_filter" => IconName::ListFilter,
        "review.reviewing_pane" => IconName::PanelRight,
        "review.accept" => IconName::Check,
        "review.accept_next" => IconName::CircleCheck,
        "review.accept_all" => IconName::CheckCheck,
        "review.reject" => IconName::X,
        "review.reject_next" => IconName::CircleX,
        "review.reject_all" => IconName::Trash,
        "review.prev_change" => IconName::ArrowLeft,
        "review.next_change" => IconName::ArrowRight,
        "comment.new" => IconName::MessageSquarePlus,
        "comment.delete" => IconName::MessageSquareX,
        "comment.prev" => IconName::ChevronLeft,
        "comment.next" => IconName::ChevronRight,
        "comment.show_pane" => IconName::MessagesSquare,
        "compare.documents" => IconName::GitCompareArrows,
        "review.merge" => IconName::GitMerge,
        "review.inspectPrivacy" => IconName::ShieldCheck,
        "review.redact" => IconName::EyeOff,
        "version.history" => IconName::FileClock,
        "version.save_named" => IconName::SavePlus,
        "review.protectDocument" => IconName::Lock,
        "file.properties" => IconName::FileSliders,
        "app.settings" => IconName::Settings,
        "window.newWindow" | "view.newWindow" => IconName::AppWindow,
        "help.onlineHelp" => IconName::CircleQuestionMark,
        "help.howTo" => IconName::BookOpenText,
        "help.checkForUpdates" => IconName::RefreshCw,
        "help.about" => IconName::Info,
        "edit.goTo" => IconName::TextSearch,
        "insert.symbol" => IconName::Omega,
        "insert.dropCap" => IconName::TextInitial,
        "view.uiScale" => IconName::Maximize2,
        "view.styleSpotlight" => IconName::Palette,
        "view.languageTags" => IconName::Languages,
        "view.ribbonCollapsed" => IconName::FoldVertical,
        "headerFooter.totalPages" => IconName::FileDigit,
        "headerFooter.insertDate" => IconName::Calendar,
        "headerFooter.goToHeader" => IconName::ArrowUp,
        "headerFooter.goToFooter" => IconName::ArrowDown,
        "headerFooter.prevSection" => IconName::ChevronLeft,
        "headerFooter.nextSection" => IconName::ChevronRight,
        "headerFooter.differentFirstPage" | "headerFooter.differentOddEven" => IconName::Columns2,
        "headerFooter.linkToPrevious" => IconName::Link,
        "headerFooter.headerDistance" | "headerFooter.footerDistance" => IconName::Ruler,
        "headerFooter.removeHeader" | "headerFooter.removeFooter" | "equation.remove" => {
            IconName::Trash
        }
        "headerFooter.close" => IconName::X,
        "equation.edit" => IconName::Pencil,
        "equation.fraction" => IconName::Divide,
        "equation.sqrt" => IconName::Radical,
        "equation.integral" => IconName::SquareFunction,
        "equation.sum" => IconName::Sigma,
        "equation.matrix" => IconName::Grid2x2,
        "equation.brackets" => IconName::Parentheses,
        "equation.superscript" => IconName::Superscript,
        "equation.subscript" => IconName::Subscript,
        "insert.shape" => IconName::Shapes,
        "insert.smartArt" => IconName::Workflow,
        "insert.barcode" => IconName::QrCode,
        "insert.oleObject" => IconName::Paperclip,
        "insert.media" => IconName::Film,
        "insert.textBox" => IconName::TextCursorInput,
        "shape.properties" => IconName::SquareDashed,
        "shape.fillColor" => IconName::PaintBucket,
        "shape.outlineColor" => IconName::Palette,
        "shape.outlineDash" => IconName::Minus,
        "shape.editText" => IconName::Pencil,
        "shape.linkTextBox" => IconName::Link,
        "shape.unlinkTextBox" => IconName::Unlink,
        "shape.wrap" => IconName::TextWrap,
        "shape.rotateClockwise" => IconName::RotateCw,
        "shape.flipHorizontal" => IconName::FlipHorizontal2,
        "shape.flipVertical" => IconName::FlipVertical2,
        "shape.resize" => IconName::Scaling,
        "shape.delete" => IconName::Trash,
        _ => IconName::SlidersHorizontal,
    }
}

/// Builds accessible tooltip text appending the engine's localized disabled reason when blocked.
#[must_use]
pub fn slot_tooltip_text(slot: &ProjectedSlot) -> String {
    if !slot.state.enabled && !slot.state.disabled_reason.is_empty() {
        format!("{} — {}", slot.label, slot.state.disabled_reason)
    } else if let Some(ref tip) = slot.tooltip {
        tip.clone()
    } else {
        slot.label.clone()
    }
}

/// Default scalar payload passed when invoking simple `Icon` buttons directly.
#[must_use]
pub fn default_param_for_slot(slot_id: &str) -> Option<Value> {
    match slot_id {
        "insert.table" => Some(json!({ "rows": 2, "cols": 2, "insertAfter": true })),
        "text.color" => Some(json!("000000")),
        "text.highlight" => Some(json!("yellow")),
        "paragraph.shading" => Some(json!("F3F4F6")),
        "table.cellFill" => Some(json!("D9E1F2")),
        "shape.fillColor" => Some(json!("4F81BD")),
        "shape.outlineColor" => Some(json!("2F5597")),
        _ => None,
    }
}

/// Margin preset descriptors mapping engine names to localized UI labels.
#[must_use]
pub fn margin_presets(cat: &Catalog) -> Vec<(&'static str, String)> {
    vec![
        ("normal", cat.translate("styles.normal")),
        ("narrow", cat.translate("layout.marginNarrow")),
        ("moderate", cat.translate("layout.marginModerate")),
        ("wide", cat.translate("layout.marginWide")),
    ]
}

/// Orientation preset descriptors mapping engine names to localized labels.
#[must_use]
pub fn orientation_presets(cat: &Catalog) -> Vec<(&'static str, String)> {
    vec![
        ("portrait", cat.translate("dialogs.pageSetup.portrait")),
        ("landscape", cat.translate("dialogs.pageSetup.landscape")),
    ]
}

/// Page size preset descriptors mapping engine names to localized labels.
#[must_use]
pub fn page_size_presets(cat: &Catalog) -> Vec<(&'static str, String)> {
    vec![
        (
            "letter",
            cat.translate("dialogs.pageSetup.pageSizes.letter"),
        ),
        ("a4", cat.translate("dialogs.pageSetup.pageSizes.a4")),
        ("legal", cat.translate("dialogs.pageSetup.pageSizes.legal")),
        ("a5", cat.translate("dialogs.pageSetup.pageSizes.a5")),
        ("a3", cat.translate("dialogs.pageSetup.pageSizes.a3")),
    ]
}

/// Column count presets accepted by `layout.columns`.
#[must_use]
pub fn column_presets(cat: &Catalog) -> Vec<(&'static str, String)> {
    vec![
        ("one", cat.translate("layout.columnsOne")),
        ("two", cat.translate("layout.columnsTwo")),
        ("three", cat.translate("layout.columnsThree")),
    ]
}

/// Line numbering presets accepted by `layout.lineNumbers`.
#[must_use]
pub fn line_numbers_presets(cat: &Catalog) -> [(&'static str, String); 4] {
    [
        ("none", cat.translate("dialogs.lineNumbers.none")),
        (
            "continuous",
            cat.translate("dialogs.lineNumbers.continuous"),
        ),
        (
            "restartPage",
            cat.translate("dialogs.lineNumbers.restartEachPage"),
        ),
        (
            "restartSection",
            cat.translate("dialogs.lineNumbers.restartEachSection"),
        ),
    ]
}

/// Drawing wrap mode presets accepted by `image.wrap` (`parse_drawing_wrap`).
#[must_use]
pub fn image_wrap_presets(cat: &Catalog) -> Vec<(&'static str, String)> {
    vec![
        ("inline", cat.translate("imageWrap.inline")),
        ("square", cat.translate("imageWrap.square")),
        ("tight", cat.translate("imageWrap.tight")),
        ("through", cat.translate("imageWrap.through")),
        ("topAndBottom", cat.translate("imageWrap.topAndBottom")),
        ("none", cat.translate("imageWrap.inFrontOfText")),
        ("behindText", cat.translate("imageWrap.behindText")),
    ]
}

/// Drawing color adjustment mode presets accepted by `image.colorMode` (`image.effects`).
#[must_use]
pub fn image_color_mode_presets(cat: &Catalog) -> Vec<(&'static str, String)> {
    vec![
        ("normal", cat.translate("picture.modeNormal")),
        ("grayscale", cat.translate("picture.modeGrayscale")),
        ("blackWhite", cat.translate("picture.modeBlackWhite")),
        ("washout", cat.translate("picture.modeWashout")),
        ("sepia", cat.translate("picture.modeSepia")),
        ("invert", cat.translate("picture.modeInvert")),
    ]
}

/// Shape outline dash pattern presets accepted by `shape.outlineDash` (`shape.style`).
#[must_use]
pub fn shape_dash_presets(cat: &Catalog) -> Vec<(&'static str, String)> {
    vec![
        ("solid", cat.translate("shape.pane.dashes.solid")),
        ("dash", cat.translate("shape.pane.dashes.dash")),
        ("dot", cat.translate("shape.pane.dashes.dot")),
        ("dashDot", cat.translate("shape.pane.dashes.dashDot")),
    ]
}

/// Vertical cell alignment presets for `table.cellAlign`.
#[must_use]
pub fn table_align_presets(cat: &Catalog) -> Vec<(&'static str, String)> {
    vec![
        ("top", cat.translate("tableAdvanced.top")),
        ("center", cat.translate("tableAdvanced.middle")),
        ("bottom", cat.translate("tableAdvanced.bottom")),
    ]
}

/// Markup display mode presets mapping engine wire names and [`MarkupViewMode`] to localized labels.
#[must_use]
pub fn markup_mode_presets(cat: &Catalog) -> Vec<(&'static str, MarkupViewMode, String)> {
    vec![
        (
            "allMarkup",
            MarkupViewMode::AllMarkup,
            cat.translate("review.allMarkup"),
        ),
        (
            "simpleMarkup",
            MarkupViewMode::SimpleMarkup,
            cat.translate("review.simpleMarkup"),
        ),
        (
            "noMarkup",
            MarkupViewMode::NoMarkup,
            cat.translate("review.noMarkup"),
        ),
        (
            "original",
            MarkupViewMode::Original,
            cat.translate("review.original"),
        ),
    ]
}

/// Produces the exact `review.setMarkupFilter` JSON payload toggling one markup category flag.
#[must_use]
pub fn toggle_markup_category_payload(current: &MarkupFilter, field: &'static str) -> Value {
    match field {
        "showComments" | "show_comments" => {
            json!({ "showComments": !current.show_comments })
        }
        "showInsertionsDeletions" | "show_insertions_deletions" => {
            json!({ "showInsertionsDeletions": !current.show_insertions_deletions })
        }
        "showFormatting" | "show_formatting" => {
            json!({ "showFormatting": !current.show_formatting })
        }
        _ => json!({}),
    }
}

/// Produces the exact `review.setMarkupFilter` JSON payload toggling one reviewer in `hiddenAuthors`.
#[must_use]
pub fn toggle_reviewer_filter_payload(current: &MarkupFilter, reviewer: &str) -> Value {
    let mut hidden = current.hidden_authors.clone();
    if !hidden.remove(reviewer) {
        hidden.insert(reviewer.to_owned());
    }
    json!({ "hiddenAuthors": hidden })
}

/// Produces the exact `review.setMarkupFilter` JSON payload clearing all hidden reviewers.
#[must_use]
pub fn clear_reviewer_filter_payload() -> Value {
    json!({ "hiddenAuthors": [] })
}

/// Paragraph border presets producing exact `paragraph.borders` JSON payloads.
#[must_use]
pub fn paragraph_border_presets(cat: &Catalog) -> Vec<(String, Value)> {
    let single_edge = |edge: &str| {
        json!({
            "edge": edge,
            "val": "single",
            "sizeEighthsPt": 4,
            "spacePt": 1,
            "color": "auto"
        })
    };
    vec![
        (
            cat.translate("table.borders.bottom"),
            json!({ "edges": [single_edge("bottom")] }),
        ),
        (
            cat.translate("table.borders.top"),
            json!({ "edges": [single_edge("top")] }),
        ),
        (
            cat.translate("table.borders.outside"),
            json!({
                "edges": [
                    single_edge("top"),
                    single_edge("bottom"),
                    single_edge("left"),
                    single_edge("right"),
                ]
            }),
        ),
        (cat.translate("table.borders.none"), json!({ "edges": [] })),
    ]
}

/// Table cell border presets producing exact `table.cellBorders` JSON payloads.
#[must_use]
pub fn table_border_presets(cat: &Catalog) -> Vec<(String, Value)> {
    let single_edge = |edge: &str| {
        json!({
            "edge": edge,
            "val": "single",
            "sizeEighthsPt": 4,
            "color": "auto"
        })
    };
    let none_edge = |edge: &str| {
        json!({
            "edge": edge,
            "val": "none",
            "sizeEighthsPt": 0,
            "color": "auto"
        })
    };
    vec![
        (
            cat.translate("table.borders.all"),
            json!({
                "borders": [
                    single_edge("top"),
                    single_edge("bottom"),
                    single_edge("left"),
                    single_edge("right"),
                    single_edge("insideH"),
                    single_edge("insideV"),
                ]
            }),
        ),
        (
            cat.translate("table.borders.none"),
            json!({
                "borders": [
                    none_edge("top"),
                    none_edge("bottom"),
                    none_edge("left"),
                    none_edge("right"),
                    none_edge("insideH"),
                    none_edge("insideV"),
                ]
            }),
        ),
    ]
}

fn should_show_button_label(slot_id: &str, compact: bool) -> bool {
    if compact {
        return false;
    }
    !matches!(
        slot_id,
        "edit.undo"
            | "edit.redo"
            | "edit.cut"
            | "edit.copy"
            | "edit.paste"
            | "edit.pasteSpecial"
            | "edit.formatPainter"
            | "text.bold"
            | "text.italic"
            | "text.underline"
            | "text.strike"
            | "text.subscript"
            | "text.superscript"
            | "text.clearFormatting"
            | "format.font"
            | "format.paragraph"
            | "format.tabs"
            | "format.bordersAndShading"
            | "paragraph.listBullet"
            | "paragraph.listOrdered"
            | "paragraph.decreaseIndent"
            | "paragraph.increaseIndent"
            | "paragraph.alignLeft"
            | "paragraph.alignCenter"
            | "paragraph.alignRight"
            | "paragraph.alignJustify"
            | "comment.prev"
            | "comment.next"
            | "review.prev_change"
            | "review.next_change"
            | "headerFooter.prevSection"
            | "headerFooter.nextSection"
            | "view.zoom_in"
            | "view.zoom_out"
    )
}

fn style_ribbon_dropdown_button(btn: Button, compact: bool) -> Button {
    if compact {
        btn.large().text_sm().outline()
    } else {
        btn.small()
            .text_xs()
            .h(px(RIBBON_ICON_BUTTON_PX))
            .px_1p5()
            .outline()
    }
}

/// Renders any [`ProjectedSlot`] uniformly for Ribbon groups or Classic toolbars (`R5`).
#[must_use]
pub fn render_projected_slot(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cx: &App,
) -> AnyElement {
    let cat = catalog(ctx.locale);
    let el = match slot.descriptor.shape {
        SlotShape::Dropdown => render_slot_dropdown(slot, ctx, cat, cx),
        SlotShape::ColorSplit => render_slot_color_split(slot, ctx, cat),
        SlotShape::Stepper if slot.descriptor.id == "view.zoom" => render_zoom_dropdown(slot, ctx),
        SlotShape::Stepper if slot.descriptor.id == "view.gridConfig" => {
            render_grid_config_dropdown(slot, ctx, cat)
        }
        SlotShape::Stepper
            if matches!(
                slot.descriptor.id,
                "headerFooter.headerDistance" | "headerFooter.footerDistance"
            ) =>
        {
            render_hf_distance_stepper(slot, ctx, cx)
        }
        SlotShape::Icon | SlotShape::Stepper => render_slot_icon_button(slot, ctx),
    };
    wrap_help_target(
        el,
        ctx.help_registry,
        HelpTarget::Slot(slot.descriptor.id),
        HELP_PRIORITY_CONTROL,
        slot.label.clone(),
    )
}

fn render_hf_distance_stepper(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cx: &App,
) -> AnyElement {
    let slot_id = slot.descriptor.id;
    let current_twips = if slot_id == "headerFooter.headerDistance" {
        ctx.hf_header_distance_twips
    } else {
        ctx.hf_footer_distance_twips
    }
    .clamp(0, 31_680);
    let step_twips = 72; // 0.05 in
    let dec_twips = (current_twips - step_twips).max(0);
    let inc_twips = (current_twips + step_twips).min(31_680);
    let value_label = format!("{:.2}\"", f64::from(current_twips) / 1440.0);
    let enabled = slot.state.enabled;
    let on_inc = Rc::clone(&ctx.on_slot);
    let on_dec = Rc::clone(&ctx.on_slot);

    let steppers = v_flex()
        .flex_none()
        .child(
            Button::new(SharedString::from(format!(
                "{}-inc-{slot_id}",
                ctx.id_prefix
            )))
            .icon(lucide_15_icon(IconName::ChevronUp))
            .xsmall()
            .ghost()
            .compact()
            .h(px(12.0))
            .disabled(!enabled || current_twips >= 31_680)
            .on_click(move |_, window, app| {
                on_inc(slot_id, Some(json!(inc_twips)), window, app);
            }),
        )
        .child(
            Button::new(SharedString::from(format!(
                "{}-dec-{slot_id}",
                ctx.id_prefix
            )))
            .icon(lucide_15_icon(IconName::ChevronDown))
            .xsmall()
            .ghost()
            .compact()
            .h(px(12.0))
            .disabled(!enabled || current_twips <= 0)
            .on_click(move |_, window, app| {
                on_dec(slot_id, Some(json!(dec_twips)), window, app);
            }),
        );

    h_flex()
        .id(SharedString::from(format!(
            "{}-step-{slot_id}",
            ctx.id_prefix
        )))
        .flex_none()
        .items_center()
        .gap_1()
        .px_1p5()
        .py_0p5()
        .rounded(px(4.0))
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(slot.label.clone()),
        )
        .child(
            div()
                .min_w(px(38.0))
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().foreground)
                .child(value_label),
        )
        .child(steppers)
        .into_any_element()
}

fn render_zoom_dropdown(slot: &ProjectedSlot, ctx: &SlotRenderContext<'_>) -> AnyElement {
    let options = zoom_presets()
        .iter()
        .map(|(factor, lbl)| {
            let checked = ((factor - ctx.current_zoom).abs() * 100.0) < 0.5;
            ((*lbl).to_owned(), json!(*factor), checked)
        })
        .collect();
    let zoom_pct = (ctx.current_zoom * 100.0).clamp(20.0, 600.0);
    let el = render_simple_option_dropdown(slot, ctx, format!("{zoom_pct:.0}%"), options);
    let dispatch = Rc::clone(&ctx.on_slot);
    let cur = ctx.current_zoom;
    let slot_id = slot.descriptor.id;
    wrap_dropdown_preset_scroll(slot, ctx, el, move |step, window, app| {
        let presets: Vec<f64> = zoom_presets().iter().map(|(f, _)| *f).collect();
        let next = step_preset_f64(&presets, cur, step);
        dispatch(slot_id, Some(json!(next)), window, app);
    })
}

/// Grid spacing presets in typographic points for `"view.gridConfig"`.
pub const GRID_SPACING_PRESETS_PT: &[f32] = &[6.0, 9.0, 12.0, 18.0, 24.0, 36.0, 72.0];

/// Baseline grid vertical step presets in typographic points for `"view.gridConfig"`.
pub const BASELINE_STEP_PRESETS_PT: &[f32] = &[8.0, 10.0, 12.0, 14.0, 16.0, 18.0, 24.0];

fn render_grid_config_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let elem_id = format!("{}-dd-{slot_id}", ctx.id_prefix);
    let grid = ctx.grid_config.sanitized();
    let label = if ctx.compact {
        format!("{:.0} pt", grid.grid_spacing_pt)
    } else {
        format!("{}: {:.0} pt", slot.label, grid.grid_spacing_pt)
    };
    let btn = style_ribbon_dropdown_button(
        Button::new(SharedString::from(elem_id))
            .label(label)
            .icon(lucide_15_icon(slot_icon(slot_id)))
            .tooltip(tip)
            .disabled(!slot.state.enabled),
        ctx.compact,
    );

    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }

    let grid_prefix = cat.translate("view.gridConfig");
    let base_prefix = cat.translate("view.baselineGrid");
    let _ = &grid_prefix;
    let menu_dispatch = Rc::clone(&ctx.on_slot);
    let el = btn
        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
            for &pt in GRID_SPACING_PRESETS_PT {
                let d = Rc::clone(&menu_dispatch);
                let checked = (grid.grid_spacing_pt - pt).abs() < 0.05;
                menu = menu.item(
                    PopupMenuItem::new(format!("{grid_prefix} — {pt:.0} pt"))
                        .checked(checked)
                        .on_click(move |_, window, cx| {
                            d(slot_id, Some(json!({ "gridSpacingPt": pt })), window, cx);
                        }),
                );
            }
            menu = menu.separator();
            for &pt in BASELINE_STEP_PRESETS_PT {
                let d = Rc::clone(&menu_dispatch);
                let checked = (grid.baseline_step_pt - pt).abs() < 0.05;
                menu = menu.item(
                    PopupMenuItem::new(format!("{base_prefix} — {pt:.0} pt"))
                        .checked(checked)
                        .on_click(move |_, window, cx| {
                            d(slot_id, Some(json!({ "baselineStepPt": pt })), window, cx);
                        }),
                );
            }
            menu
        })
        .into_any_element();
    let scroll_dispatch = Rc::clone(&ctx.on_slot);
    let cur_spacing = grid.grid_spacing_pt;
    wrap_dropdown_preset_scroll(slot, ctx, el, move |step, window, app| {
        let next = step_preset_f32(GRID_SPACING_PRESETS_PT, cur_spacing, step);
        scroll_dispatch(slot_id, Some(json!({ "gridSpacingPt": next })), window, app);
    })
}

/// Computes click parameters for slot buttons, enabling double-click sticky lock on Format Painter.
#[must_use]
pub fn slot_click_params_for_event(
    slot_id: &str,
    event: &ClickEvent,
    default_val: Option<Value>,
) -> Option<Value> {
    let double_clicked = match event {
        ClickEvent::Mouse(m) => m.down.click_count >= 2 || m.up.click_count >= 2,
        ClickEvent::Touch(t) => t.tap_count >= 2,
        ClickEvent::Keyboard(_) => false,
    };
    if slot_id == "edit.formatPainter" && double_clicked {
        return Some(json!({ "sticky": true }));
    }
    default_val
}

/// Renders a standard action/toggle/dialog button driven by [`ProjectedSlot`].
#[must_use]
pub fn render_slot_icon_button(slot: &ProjectedSlot, ctx: &SlotRenderContext<'_>) -> AnyElement {
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let dispatch = Rc::clone(&ctx.on_slot);
    let default_val = default_param_for_slot(slot_id);
    let show_label = should_show_button_label(slot_id, ctx.compact);
    let elem_id = format!("{}-slot-{slot_id}", ctx.id_prefix);
    let is_active = slot.state.active || (slot_id == "image.crop" && ctx.image_crop_mode);

    let mut btn = Button::new(SharedString::from(elem_id))
        .icon(lucide_15_icon(slot_icon(slot_id)))
        .selected(is_active)
        .disabled(!slot.state.enabled)
        .tooltip(tip)
        .when(ctx.compact, |b| b.large().when(show_label, |b| b.text_sm()))
        .when(!ctx.compact, |b| {
            b.with_size(Size::Size(px(RIBBON_ICON_BUTTON_PX)))
                .when(show_label, |b| {
                    b.h(px(RIBBON_ICON_BUTTON_PX)).px_1p5().text_xs()
                })
        })
        .when(is_active, |b| b.primary())
        .when(!is_active, |b| b.ghost())
        .on_click(move |event, window, cx| {
            let param = slot_click_params_for_event(slot_id, event, default_val.clone());
            dispatch(slot_id, param, window, cx);
        });

    if show_label {
        btn = btn.label(slot.label.clone());
    }
    btn.into_any_element()
}

/// Renders the contextual `Apply` / `Cancel` / `Crop…` pill shown when direct image crop mode is active.
#[must_use]
pub(crate) fn render_crop_mode_pill(
    id_prefix: &'static str,
    locale: Locale,
    on_slot: &SlotDispatcher,
    cx: &App,
) -> AnyElement {
    let cat = catalog(locale);
    let on_apply = Rc::clone(on_slot);
    let on_cancel = Rc::clone(on_slot);
    let on_dialog = Rc::clone(on_slot);
    let apply_id = SharedString::from(format!("{id_prefix}-crop-apply"));
    let cancel_id = SharedString::from(format!("{id_prefix}-crop-cancel"));
    let dialog_id = SharedString::from(format!("{id_prefix}-crop-dialog"));
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_1()
        .px_1p5()
        .py_0p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().primary)
        .bg(cx.theme().secondary)
        .child(
            Button::new(apply_id)
                .icon(lucide_15_icon(IconName::Check))
                .label(cat.translate("image.cropApply"))
                .xsmall()
                .primary()
                .on_click(move |_, window, cx| on_apply("image.cropApply", None, window, cx)),
        )
        .child(
            Button::new(cancel_id)
                .icon(lucide_15_icon(IconName::X))
                .label(cat.translate("image.cropCancel"))
                .xsmall()
                .ghost()
                .on_click(move |_, window, cx| on_cancel("image.cropCancel", None, window, cx)),
        )
        .child(
            Button::new(dialog_id)
                .icon(lucide_15_icon(IconName::Crop))
                .label(cat.translate("imageSidebar.cropCustom"))
                .xsmall()
                .ghost()
                .on_click(move |_, window, cx| {
                    on_dialog("image.crop", Some(json!({ "dialog": true })), window, cx);
                }),
        )
        .into_any_element()
}

/// Returns `true` when a dropdown or color-split slot may attach an interactive popup menu.
#[must_use]
pub(crate) const fn should_attach_slot_dropdown_menu(slot: &ProjectedSlot) -> bool {
    slot.state.enabled
}

/// Returns `true` only when a dropdown has enough entries to need vertical scrolling.
#[must_use]
pub(crate) const fn should_dropdown_scroll(item_count: usize, max_unscrolled: usize) -> bool {
    item_count > max_unscrolled
}

fn color_swatch_preview_target(slot_id: &str, payload: &str) -> Option<LivePreviewTarget> {
    match slot_id {
        "text.color" => Some(LivePreviewTarget::TextColor {
            hex: Some(payload.to_owned()),
        }),
        "text.highlight" => Some(LivePreviewTarget::HighlightColor {
            color: (payload != "none").then(|| payload.to_owned()),
        }),
        _ => None,
    }
}

fn render_slot_color_split(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let swatches = match slot_id {
        "text.color" => text_color_swatches(),
        "text.highlight" => highlight_color_swatches(),
        _ => shading_color_swatches(),
    };
    let default_val = default_param_for_slot(slot_id);
    let primary_dispatch = Rc::clone(&ctx.on_slot);
    let primary_preview = ctx.on_live_preview.clone();
    let menu_dispatch = Rc::clone(&ctx.on_slot);
    let more_picker = ctx.on_open_color_picker.clone();
    let more_preview = ctx.on_live_preview.clone();
    let more_label = cat.translate("colorPicker.moreColors");
    let menu_preview = ctx.on_live_preview.clone();
    let elem_id = format!("{}-split-{slot_id}", ctx.id_prefix);
    let inner_id = format!("{}-btn-{slot_id}", ctx.id_prefix);

    let inner_btn = Button::new(SharedString::from(inner_id))
        .icon(lucide_15_icon(slot_icon(slot_id)))
        .tooltip(tip)
        .disabled(!slot.state.enabled)
        .when(ctx.compact, |b| b.large())
        .when(!ctx.compact, |b| b.small())
        .ghost()
        .on_click(move |_, window, cx| {
            clear_live_preview_now(primary_preview.as_ref(), window, cx);
            primary_dispatch(slot_id, default_val.clone(), window, cx);
        });

    let clear_item_label: Option<String> = match slot_id {
        "shape.fillColor" => Some(cat.translate("shape.pane.noFill")),
        "shape.outlineColor" => Some(cat.translate("shape.pane.noOutline")),
        _ => None,
    };
    let swatch_items: Vec<(String, &'static str, u32)> = swatches
        .iter()
        .map(|s| (cat.translate(s.label_key), s.payload, s.rgb_hex))
        .collect();
    let id_prefix = ctx.id_prefix;

    DropdownButton::new(SharedString::from(elem_id))
        .button(inner_btn)
        .disabled(!slot.state.enabled)
        .when(ctx.compact, |b| b.large())
        .when(!ctx.compact, |b| b.small())
        .ghost()
        .when(should_attach_slot_dropdown_menu(slot), |dd| {
            dd.dropdown_menu(move |mut menu, window, cx| {
                attach_menu_dismiss_clear_preview(window, cx, menu_preview.as_ref());
                if let Some(ref clear_text) = clear_item_label {
                    let d_clear = Rc::clone(&menu_dispatch);
                    let cp_clear = menu_preview.clone();
                    menu = menu
                        .item(PopupMenuItem::new(clear_text.clone()).on_click(
                            move |_, window, cx| {
                                clear_live_preview_now(cp_clear.as_ref(), window, cx);
                                d_clear(
                                    slot_id,
                                    Some(Value::String("clear".to_owned())),
                                    window,
                                    cx,
                                );
                            },
                        ))
                        .separator();
                }
                for (idx, (label, payload, rgb_hex)) in swatch_items.iter().enumerate() {
                    let d = Rc::clone(&menu_dispatch);
                    let click_preview = menu_preview.clone();
                    let hover_preview = menu_preview.clone();
                    let payload_val = Value::String((*payload).to_owned());
                    let preview_target = color_swatch_preview_target(slot_id, payload);
                    let hex = *rgb_hex;
                    let text = label.clone();
                    let item_id = format!("{id_prefix}-{slot_id}-swatch-{idx}");
                    let item = PopupMenuItem::element(move |_, cx| {
                        let row = div()
                            .id(SharedString::from(item_id.clone()))
                            .flex_1()
                            .w_full()
                            .child(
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
                                            .bg(rgb(hex)),
                                    )
                                    .child(div().text_xs().child(text.clone())),
                            );
                        attach_hover_preview(row, preview_target.clone(), hover_preview.as_ref())
                    })
                    .on_click(move |_, window, cx| {
                        clear_live_preview_now(click_preview.as_ref(), window, cx);
                        d(slot_id, Some(payload_val.clone()), window, cx);
                    });
                    menu = menu.item(item);
                }
                if let Some(picker) = more_picker.clone() {
                    let p_preview = more_preview.clone();
                    menu = menu.separator().item(
                        PopupMenuItem::new(more_label.clone())
                            .icon(lucide_15_icon(IconName::Palette))
                            .on_click(move |_, window, cx| {
                                clear_live_preview_now(p_preview.as_ref(), window, cx);
                                picker(ColorPickerTarget::Slot(slot_id), None, window, cx);
                            }),
                    );
                }
                menu
            })
        })
        .into_any_element()
}

fn render_slot_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    match slot.descriptor.id {
        "styles.gallery" => render_styles_gallery_widget(slot, ctx, cat, cx),
        "font.family" => render_font_family_dropdown(slot, ctx),
        "font.size" => render_font_size_dropdown(slot, ctx),
        "paragraph.lineSpacing" => {
            let el = render_simple_option_dropdown(
                slot,
                ctx,
                slot.label.clone(),
                line_spacing_presets()
                    .iter()
                    .map(|(m, lbl)| ((*lbl).to_owned(), json!(m), false))
                    .collect(),
            );
            let dispatch = Rc::clone(&ctx.on_slot);
            let cur = ctx.current_line_spacing_multiple;
            let slot_id = slot.descriptor.id;
            wrap_dropdown_preset_scroll(slot, ctx, el, move |step, window, app| {
                let next = step_preset_f64(line_spacing_multiples_slice(), cur, step);
                dispatch(slot_id, Some(json!(next)), window, app);
            })
        }
        "paragraph.borders" => render_simple_option_dropdown(
            slot,
            ctx,
            slot.label.clone(),
            paragraph_border_presets(cat)
                .into_iter()
                .map(|(l, v)| (l, v, false))
                .collect(),
        ),
        "layout.margins" => render_simple_option_dropdown(
            slot,
            ctx,
            slot.label.clone(),
            margin_presets(cat)
                .into_iter()
                .map(|(k, l)| (l, Value::String(k.to_owned()), false))
                .collect(),
        ),
        "layout.orientation" => render_simple_option_dropdown(
            slot,
            ctx,
            slot.label.clone(),
            orientation_presets(cat)
                .into_iter()
                .map(|(k, l)| (l, Value::String(k.to_owned()), false))
                .collect(),
        ),
        "layout.pageSize" => render_simple_option_dropdown(
            slot,
            ctx,
            slot.label.clone(),
            page_size_presets(cat)
                .into_iter()
                .map(|(k, l)| (l, Value::String(k.to_owned()), false))
                .collect(),
        ),
        "insert.table" => render_table_grid_dropdown(slot, ctx, cat),
        "bibliography.style" => render_simple_option_dropdown(
            slot,
            ctx,
            format!("{} ({})", slot.label, ctx.citation_style.display_name()),
            [
                CitationStyle::Apa,
                CitationStyle::Mla,
                CitationStyle::Chicago,
                CitationStyle::Ieee,
                CitationStyle::Harvard,
                CitationStyle::Iso690,
            ]
            .into_iter()
            .map(|st| {
                (
                    st.display_name().to_owned(),
                    Value::String(st.as_id_str().to_owned()),
                    st == ctx.citation_style,
                )
            })
            .collect(),
        ),
        "table.cellBorders" => render_simple_option_dropdown(
            slot,
            ctx,
            slot.label.clone(),
            table_border_presets(cat)
                .into_iter()
                .map(|(l, v)| (l, v, false))
                .collect(),
        ),
        "table.cellAlign" => render_simple_option_dropdown(
            slot,
            ctx,
            slot.label.clone(),
            table_align_presets(cat)
                .into_iter()
                .map(|(k, l)| (l, Value::String(k.to_owned()), false))
                .collect(),
        ),
        "image.wrap" | "shape.wrap" => render_simple_option_dropdown(
            slot,
            ctx,
            slot.label.clone(),
            image_wrap_presets(cat)
                .into_iter()
                .map(|(k, l)| (l, Value::String(k.to_owned()), false))
                .collect(),
        ),
        "shape.outlineDash" => render_simple_option_dropdown(
            slot,
            ctx,
            slot.label.clone(),
            shape_dash_presets(cat)
                .into_iter()
                .map(|(k, l)| (l, Value::String(k.to_owned()), false))
                .collect(),
        ),
        "image.colorMode" => render_simple_option_dropdown(
            slot,
            ctx,
            slot.label.clone(),
            image_color_mode_presets(cat)
                .into_iter()
                .map(|(k, l)| (l, Value::String(k.to_owned()), false))
                .collect(),
        ),
        "view.setLocale" => {
            let options = Locale::ALL
                .iter()
                .map(|loc| {
                    (
                        format!("{} ({})", locale_display_name(*loc), loc.bcp47_tag()),
                        Value::String(loc.bcp47_tag().to_owned()),
                        *loc == ctx.locale,
                    )
                })
                .collect();
            render_simple_option_dropdown(
                slot,
                ctx,
                locale_display_name(ctx.locale).to_owned(),
                options,
            )
        }
        "view.theme" => render_theme_dropdown(slot, ctx, cat),
        "view.uiScale" => render_ui_scale_dropdown(slot, ctx),
        "review.markup_mode" => render_markup_mode_dropdown(slot, ctx, cat),
        "review.show_markup" => render_show_markup_dropdown(slot, ctx),
        "design.themes" => render_design_themes_dropdown(slot, ctx, cat),
        "design.colors" => render_design_colors_dropdown(slot, ctx, cat),
        "design.fonts" => render_design_fonts_dropdown(slot, ctx, cat),
        "design.pageColor" => render_page_color_dropdown(slot, ctx, cat),
        "layout.columns" => render_columns_dropdown(slot, ctx, cat),
        "layout.lineNumbers" => render_line_numbers_dropdown(slot, ctx, cat),
        _ => render_slot_icon_button(slot, ctx),
    }
}

fn render_page_color_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let btn = design_dropdown_button(slot, ctx);
    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }
    let swatches: Vec<(String, &'static str, u32)> = page_color_swatches()
        .iter()
        .map(|s| (cat.translate(s.label_key), s.payload, s.rgb_hex))
        .collect();
    let dispatch = Rc::clone(&ctx.on_slot);
    let more_picker = ctx.on_open_color_picker.clone();
    let more_label = cat.translate("colorPicker.moreColors");
    btn.dropdown_menu(move |mut menu: PopupMenu, _, _| {
        for (label, payload, hex_rgb) in &swatches {
            let d = Rc::clone(&dispatch);
            let payload_val = Value::String((*payload).to_owned());
            let hex = *hex_rgb;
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
                            .bg(rgb(hex)),
                    )
                    .child(div().text_xs().child(text.clone()))
            })
            .on_click(move |_, window, cx| {
                d("design.pageColor", Some(payload_val.clone()), window, cx);
            });
            menu = menu.item(item);
        }
        if let Some(picker) = more_picker.clone() {
            menu = menu.separator().item(
                PopupMenuItem::new(more_label.clone())
                    .icon(lucide_15_icon(IconName::Palette))
                    .on_click(move |_, window, cx| {
                        picker(
                            ColorPickerTarget::Slot("design.pageColor"),
                            None,
                            window,
                            cx,
                        );
                    }),
            );
        }
        menu
    })
    .into_any_element()
}

fn render_columns_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let btn = design_dropdown_button(slot, ctx);
    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }
    let presets = column_presets(cat);
    let more_label = cat.translate("layout.columnsMore");
    let dispatch = Rc::clone(&ctx.on_slot);
    btn.dropdown_menu(move |mut menu: PopupMenu, _, _| {
        for (key, label) in &presets {
            let d = Rc::clone(&dispatch);
            let val = Value::String((*key).to_owned());
            menu = menu.item(
                PopupMenuItem::new(label.clone()).on_click(move |_, window, cx| {
                    d("layout.columns", Some(val.clone()), window, cx);
                }),
            );
        }
        let d_more = Rc::clone(&dispatch);
        menu = menu
            .separator()
            .item(
                PopupMenuItem::new(more_label.clone()).on_click(move |_, window, cx| {
                    d_more("layout.pageSetup", None, window, cx);
                }),
            );
        menu
    })
    .into_any_element()
}

fn render_line_numbers_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let btn = design_dropdown_button(slot, ctx);
    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }
    let presets = line_numbers_presets(cat);
    let options_label = cat.translate("dialogs.lineNumbers.options");
    let dispatch = Rc::clone(&ctx.on_slot);
    btn.dropdown_menu(move |mut menu: PopupMenu, _, _| {
        for (key, label) in &presets {
            let d = Rc::clone(&dispatch);
            let val = Value::String((*key).to_owned());
            menu = menu.item(
                PopupMenuItem::new(label.clone()).on_click(move |_, window, cx| {
                    d("layout.lineNumbers", Some(val.clone()), window, cx);
                }),
            );
        }
        let d_opts = Rc::clone(&dispatch);
        menu = menu
            .separator()
            .item(
                PopupMenuItem::new(options_label.clone()).on_click(move |_, window, cx| {
                    d_opts("layout.lineNumbers", None, window, cx);
                }),
            );
        menu
    })
    .into_any_element()
}

fn design_dropdown_button(slot: &ProjectedSlot, ctx: &SlotRenderContext<'_>) -> Button {
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let elem_id = format!("{}-dd-{slot_id}", ctx.id_prefix);
    style_ribbon_dropdown_button(
        Button::new(SharedString::from(elem_id))
            .label(slot.label.clone())
            .icon(lucide_15_icon(slot_icon(slot_id)))
            .tooltip(tip)
            .disabled(!slot.state.enabled),
        ctx.compact,
    )
}

pub(crate) fn theme_swatch_strip(preset: &ThemePresetInfo, limit: usize, cx: &App) -> AnyElement {
    let mut row = h_flex().flex_row_dir(cx).gap_0p5().items_center();
    for hex in preset.accents.iter().take(limit) {
        row = row.child(
            div()
                .w(px(10.0))
                .h(px(10.0))
                .rounded_xs()
                .border_1()
                .border_color(cx.theme().border)
                .bg(rgb(parse_rgb_hex_u24(hex))),
        );
    }
    row.into_any_element()
}

fn render_design_themes_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let btn = design_dropdown_button(slot, ctx);
    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }
    let items: Vec<(ThemePresetInfo, String, bool)> = THEME_PRESETS
        .iter()
        .map(|p| {
            let active =
                ctx.active_color_scheme == Some(p.id) && ctx.active_font_scheme == Some(p.id);
            (*p, cat.translate(p.label_key), active)
        })
        .collect();
    let dispatch = Rc::clone(&ctx.on_slot);
    let preview = ctx.on_live_preview.clone();
    let id_prefix = ctx.id_prefix;
    btn.dropdown_menu(move |mut menu: PopupMenu, window, cx| {
        attach_menu_dismiss_clear_preview(window, cx, preview.as_ref());
        for (idx, (preset, label, active)) in items.iter().enumerate() {
            let d = Rc::clone(&dispatch);
            let click_preview = preview.clone();
            let hover_preview = preview.clone();
            let p = *preset;
            let text = label.clone();
            let item_id = format!("{id_prefix}-theme-preset-{idx}");
            let target = LivePreviewTarget::ThemePreset {
                preset_id: p.id.to_owned(),
            };
            let item = PopupMenuItem::element(move |_, cx| {
                let row = div()
                    .id(SharedString::from(item_id.clone()))
                    .flex_1()
                    .w_full()
                    .child(
                        h_flex()
                            .flex_row_dir(cx)
                            .gap_2()
                            .items_center()
                            .child(theme_swatch_strip(&p, 3, cx))
                            .child(
                                v_flex()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(text.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!(
                                                "{} / {}",
                                                p.major_latin, p.minor_latin
                                            )),
                                    ),
                            ),
                    );
                attach_hover_preview(row, Some(target.clone()), hover_preview.as_ref())
            })
            .checked(*active)
            .on_click(move |_, window, cx| {
                clear_live_preview_now(click_preview.as_ref(), window, cx);
                d(
                    "design.themes",
                    Some(Value::String(p.id.to_owned())),
                    window,
                    cx,
                );
            });
            menu = menu.item(item);
        }
        menu
    })
    .into_any_element()
}

fn render_design_colors_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let btn = design_dropdown_button(slot, ctx);
    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }
    let items: Vec<(ThemePresetInfo, String, bool)> = THEME_PRESETS
        .iter()
        .map(|p| {
            let active = ctx.active_color_scheme == Some(p.id);
            (*p, cat.translate(p.label_key), active)
        })
        .collect();
    let dispatch = Rc::clone(&ctx.on_slot);
    let preview = ctx.on_live_preview.clone();
    let id_prefix = ctx.id_prefix;
    btn.dropdown_menu(move |mut menu: PopupMenu, window, cx| {
        attach_menu_dismiss_clear_preview(window, cx, preview.as_ref());
        for (idx, (preset, label, active)) in items.iter().enumerate() {
            let d = Rc::clone(&dispatch);
            let click_preview = preview.clone();
            let hover_preview = preview.clone();
            let p = *preset;
            let text = label.clone();
            let item_id = format!("{id_prefix}-theme-color-{idx}");
            let target = LivePreviewTarget::ThemeColorScheme {
                scheme_id: p.id.to_owned(),
            };
            let item = PopupMenuItem::element(move |_, cx| {
                let row = div()
                    .id(SharedString::from(item_id.clone()))
                    .flex_1()
                    .w_full()
                    .child(
                        h_flex()
                            .flex_row_dir(cx)
                            .gap_2()
                            .items_center()
                            .child(theme_swatch_strip(&p, 6, cx))
                            .child(div().text_xs().child(text.clone())),
                    );
                attach_hover_preview(row, Some(target.clone()), hover_preview.as_ref())
            })
            .checked(*active)
            .on_click(move |_, window, cx| {
                clear_live_preview_now(click_preview.as_ref(), window, cx);
                d(
                    "design.colors",
                    Some(Value::String(p.id.to_owned())),
                    window,
                    cx,
                );
            });
            menu = menu.item(item);
        }
        menu
    })
    .into_any_element()
}

fn render_design_fonts_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let options: Vec<(String, Value, bool, Option<LivePreviewTarget>)> = THEME_PRESETS
        .iter()
        .map(|p| {
            let label = format!(
                "{} — {} / {}",
                cat.translate(p.label_key),
                p.major_latin,
                p.minor_latin
            );
            let active = ctx.active_font_scheme == Some(p.id);
            (
                label,
                Value::String(p.id.to_owned()),
                active,
                Some(LivePreviewTarget::ThemeFontScheme {
                    scheme_id: p.id.to_owned(),
                }),
            )
        })
        .collect();
    render_hover_preview_option_dropdown(slot, ctx, slot.label.clone(), options)
}

const fn rgba8_to_u24(color: rocx_paint_ir::Rgba8) -> u32 {
    ((color.r as u32) << 16) | ((color.g as u32) << 8) | (color.b as u32)
}

/// Returns the `1.5px` Lucide [`IconName`] representing `pref`.
#[must_use]
pub const fn ui_theme_icon(pref: UiThemePreference) -> IconName {
    match pref {
        UiThemePreference::System => IconName::Monitor,
        UiThemePreference::Light => IconName::Sun,
        UiThemePreference::Dark => IconName::Moon,
        UiThemePreference::HighContrastDark => IconName::Contrast,
    }
}

/// Returns `(wire_value, preference, lucide_icon, localized_label)` presets for `"view.theme"`.
#[must_use]
pub fn ui_theme_presets(cat: &Catalog) -> Vec<(&'static str, UiThemePreference, IconName, String)> {
    vec![
        (
            "system",
            UiThemePreference::System,
            IconName::Monitor,
            cat.translate("view.themeSystem"),
        ),
        (
            "light",
            UiThemePreference::Light,
            IconName::Sun,
            cat.translate("view.themeLight"),
        ),
        (
            "dark",
            UiThemePreference::Dark,
            IconName::Moon,
            cat.translate("view.themeDark"),
        ),
        (
            "highContrastDark",
            UiThemePreference::HighContrastDark,
            IconName::Contrast,
            cat.translate("view.themeHighContrastDark"),
        ),
    ]
}

fn render_ui_scale_dropdown(slot: &ProjectedSlot, ctx: &SlotRenderContext<'_>) -> AnyElement {
    let active_factor = ctx.ui_scale.sanitized().factor();
    let active_label = format!("{}%", (active_factor * 100.0).round() as i32);
    let options = UiScale::PRESETS
        .iter()
        .map(|&factor| {
            let label = format!("{}%", (factor * 100.0).round() as i32);
            let checked = ((factor - active_factor).abs() * 100.0) < 0.5;
            (label, json!(factor), checked)
        })
        .collect();
    render_simple_option_dropdown(slot, ctx, active_label, options)
}

fn render_theme_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let elem_id = format!("{}-dd-{slot_id}", ctx.id_prefix);
    let presets = ui_theme_presets(cat);
    let active_pref = ctx.ui_theme_preference;
    let active_label = presets
        .iter()
        .find(|(_, pref, _, _)| *pref == active_pref)
        .map_or_else(|| slot.label.clone(), |(_, _, _, lbl)| lbl.clone());
    let menu_dispatch = Rc::clone(&ctx.on_slot);

    let btn = style_ribbon_dropdown_button(
        Button::new(SharedString::from(elem_id))
            .label(active_label)
            .icon(lucide_15_icon(ui_theme_icon(active_pref)))
            .tooltip(tip)
            .disabled(!slot.state.enabled),
        ctx.compact,
    );

    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }

    btn.dropdown_menu(move |mut menu: PopupMenu, _, _| {
        for (wire, pref, icon, label) in &presets {
            let d = Rc::clone(&menu_dispatch);
            let val = Value::String((*wire).to_owned());
            let item = PopupMenuItem::new(label.clone())
                .icon(lucide_15_icon(*icon))
                .checked(*pref == active_pref)
                .on_click(move |_, window, cx| {
                    d(slot_id, Some(val.clone()), window, cx);
                });
            menu = menu.item(item);
        }
        menu
    })
    .into_any_element()
}

fn render_markup_mode_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let presets = markup_mode_presets(cat);
    let active_label = presets
        .iter()
        .find(|(_, mode, _)| *mode == ctx.markup_mode)
        .map(|(_, _, label)| label.clone())
        .unwrap_or_else(|| slot.label.clone());
    let options = presets
        .into_iter()
        .map(|(wire, mode, label)| {
            (
                label,
                Value::String(wire.to_owned()),
                mode == ctx.markup_mode,
            )
        })
        .collect();
    render_simple_option_dropdown(slot, ctx, active_label, options)
}

fn render_show_markup_dropdown(slot: &ProjectedSlot, ctx: &SlotRenderContext<'_>) -> AnyElement {
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let elem_id = format!("{}-dd-{slot_id}", ctx.id_prefix);
    let btn = style_ribbon_dropdown_button(
        Button::new(SharedString::from(elem_id))
            .label(slot.label.clone())
            .icon(lucide_15_icon(slot_icon(slot_id)))
            .tooltip(tip)
            .disabled(!slot.state.enabled),
        ctx.compact,
    );

    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }

    let locale = ctx.locale;
    let filter = ctx.markup_filter.clone();
    let reviewers = ctx.reviewers.to_vec();
    let author_colors = ctx.author_colors.clone();
    let enabled = slot.state.enabled;
    let dispatch = Rc::clone(&ctx.on_slot);

    btn.dropdown_menu(move |menu: PopupMenu, _, _| {
        populate_show_markup_menu(
            menu,
            catalog(locale),
            &filter,
            &reviewers,
            &author_colors,
            enabled,
            &dispatch,
        )
    })
    .into_any_element()
}

pub(crate) fn populate_show_markup_menu(
    mut menu: PopupMenu,
    cat: &Catalog,
    filter: &MarkupFilter,
    reviewers: &[String],
    author_colors: &BTreeMap<String, AuthorColorIndex>,
    enabled: bool,
    dispatch: &SlotDispatcher,
) -> PopupMenu {
    let categories = [
        ("showComments", "review.showComments", filter.show_comments),
        (
            "showInsertionsDeletions",
            "review.showInsertionsDeletions",
            filter.show_insertions_deletions,
        ),
        (
            "showFormatting",
            "review.showFormatting",
            filter.show_formatting,
        ),
    ];
    for (field, label_key, checked) in categories {
        let payload = toggle_markup_category_payload(filter, field);
        let d = Rc::clone(dispatch);
        menu = menu.item(
            PopupMenuItem::new(cat.translate(label_key))
                .checked(checked)
                .disabled(!enabled)
                .on_click(move |_, win, app| {
                    d("review.show_markup", Some(payload.clone()), win, app);
                }),
        );
    }

    menu = menu.separator().label(cat.translate("review.reviewers"));
    let all_payload = clear_reviewer_filter_payload();
    let d_all = Rc::clone(dispatch);
    menu = menu.item(
        PopupMenuItem::new(cat.translate("reviewers.all"))
            .checked(filter.hidden_authors.is_empty())
            .disabled(!enabled)
            .on_click(move |_, win, app| {
                d_all("review.show_markup", Some(all_payload.clone()), win, app);
            }),
    );

    for reviewer in reviewers {
        let color_idx = author_colors.get(reviewer).copied().unwrap_or_default();
        let hex = rgba8_to_u24(author_markup_color(color_idx));
        let visible = filter.is_author_visible(reviewer);
        let payload = toggle_reviewer_filter_payload(filter, reviewer);
        let name = reviewer.clone();
        let d = Rc::clone(dispatch);
        let item = PopupMenuItem::element(move |_, cx| {
            h_flex()
                .flex_row_dir(cx)
                .gap_2()
                .items_center()
                .child(
                    div()
                        .w(px(10.0))
                        .h(px(10.0))
                        .rounded_full()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(rgb(hex)),
                )
                .child(div().text_xs().child(name.clone()))
        })
        .checked(visible)
        .disabled(!enabled)
        .on_click(move |_, win, app| {
            d("review.show_markup", Some(payload.clone()), win, app);
        });
        menu = menu.item(item);
    }
    menu
}

fn render_font_family_dropdown(slot: &ProjectedSlot, ctx: &SlotRenderContext<'_>) -> AnyElement {
    let label = if ctx.current_font_family.is_empty() {
        slot.label.clone()
    } else {
        ctx.current_font_family.to_owned()
    };
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let elem_id = format!("{}-dd-{slot_id}", ctx.id_prefix);
    let menu_dispatch = Rc::clone(&ctx.on_slot);
    let preview = ctx.on_live_preview.clone();
    let id_prefix = ctx.id_prefix;

    let btn = style_ribbon_dropdown_button(
        Button::new(SharedString::from(elem_id))
            .label(label)
            .icon(lucide_15_icon(slot_icon(slot_id)))
            .tooltip(tip)
            .disabled(!slot.state.enabled),
        ctx.compact,
    )
    .when(!ctx.compact, |b| b.max_w(px(136.0)));

    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }

    let fonts = Arc::clone(ctx.fonts);
    let current_family = ctx.current_font_family.to_owned();
    btn.dropdown_menu(move |mut menu: PopupMenu, window, cx| {
        attach_menu_dismiss_clear_preview(window, cx, preview.as_ref());
        if should_dropdown_scroll(fonts.len(), 16) {
            menu = menu.scrollable(true).max_h(px(360.0));
        }
        for (idx, name) in fonts.iter().enumerate() {
            let d = Rc::clone(&menu_dispatch);
            let click_preview = preview.clone();
            let hover_preview = preview.clone();
            let val = Value::String(name.clone());
            let opt_text = name.clone();
            let checked = name.eq_ignore_ascii_case(&current_family);
            let tgt = Some(LivePreviewTarget::FontFamily {
                family: name.clone(),
            });
            let item_id = format!("{id_prefix}-opt-{slot_id}-{idx}");
            let item = PopupMenuItem::element(move |_, _| {
                let row = div()
                    .id(SharedString::from(item_id.clone()))
                    .flex_1()
                    .w_full()
                    .text_sm()
                    .child(opt_text.clone());
                attach_hover_preview(row, tgt.clone(), hover_preview.as_ref())
            })
            .checked(checked)
            .on_click(move |_, window, cx| {
                clear_live_preview_now(click_preview.as_ref(), window, cx);
                d(slot_id, Some(val.clone()), window, cx);
            });
            menu = menu.item(item);
        }
        menu
    })
    .into_any_element()
}

fn render_hover_preview_option_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    button_label: String,
    options: Vec<(String, Value, bool, Option<LivePreviewTarget>)>,
) -> AnyElement {
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let elem_id = format!("{}-dd-{slot_id}", ctx.id_prefix);
    let menu_dispatch = Rc::clone(&ctx.on_slot);
    let preview = ctx.on_live_preview.clone();
    let id_prefix = ctx.id_prefix;

    let btn = style_ribbon_dropdown_button(
        Button::new(SharedString::from(elem_id))
            .label(button_label)
            .icon(lucide_15_icon(slot_icon(slot_id)))
            .tooltip(tip)
            .disabled(!slot.state.enabled),
        ctx.compact,
    );

    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }

    btn.dropdown_menu(move |mut menu: PopupMenu, window, cx| {
        attach_menu_dismiss_clear_preview(window, cx, preview.as_ref());
        if should_dropdown_scroll(options.len(), 40) {
            let max_h = (f32::from(window.viewport_size().height) - 96.0).clamp(360.0, 640.0);
            menu = menu.scrollable(true).max_h(px(max_h));
        }
        for (idx, (opt_label, payload, checked, target)) in options.iter().enumerate() {
            let d = Rc::clone(&menu_dispatch);
            let click_preview = preview.clone();
            let hover_preview = preview.clone();
            let val = payload.clone();
            let opt_text = opt_label.clone();
            let tgt = target.clone();
            let item_id = format!("{id_prefix}-opt-{slot_id}-{idx}");
            let item = PopupMenuItem::element(move |_, _| {
                let row = div()
                    .id(SharedString::from(item_id.clone()))
                    .flex_1()
                    .w_full()
                    .text_sm()
                    .child(opt_text.clone());
                attach_hover_preview(row, tgt.clone(), hover_preview.as_ref())
            })
            .checked(*checked)
            .on_click(move |_, window, cx| {
                clear_live_preview_now(click_preview.as_ref(), window, cx);
                d(slot_id, Some(val.clone()), window, cx);
            });
            menu = menu.item(item);
        }
        menu
    })
    .into_any_element()
}

fn render_font_size_dropdown(slot: &ProjectedSlot, ctx: &SlotRenderContext<'_>) -> AnyElement {
    let rounded = (ctx.current_font_size_pt * 2.0).round() / 2.0;
    let label = if (rounded - rounded.round()).abs() < 0.05 {
        format!("{:.0} pt", rounded)
    } else {
        format!("{rounded:.1} pt")
    };
    let options: Vec<(String, Value, bool)> = FONT_SIZE_PRESETS
        .iter()
        .map(|sz| {
            let text = format!("{sz:.0} pt");
            let is_cur = (*sz - ctx.current_font_size_pt).abs() < 0.25;
            (text, json!(sz), is_cur)
        })
        .collect();
    let el = render_simple_option_dropdown(slot, ctx, label, options);
    let dispatch = Rc::clone(&ctx.on_slot);
    let cur = ctx.current_font_size_pt;
    let slot_id = slot.descriptor.id;
    wrap_dropdown_preset_scroll(slot, ctx, el, move |step, window, app| {
        let next = step_preset_f32(FONT_SIZE_PRESETS, cur, step);
        dispatch(slot_id, Some(json!(next)), window, app);
    })
}

fn render_table_grid_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let elem_id = format!("{}-dd-{slot_id}", ctx.id_prefix);
    let enabled = slot.state.enabled;
    let menu_dispatch = Rc::clone(&ctx.on_slot);
    let loc = cat.locale();

    let btn = style_ribbon_dropdown_button(
        Button::new(SharedString::from(elem_id))
            .label(slot.label.clone())
            .icon(lucide_15_icon(slot_icon(slot_id)))
            .tooltip(tip)
            .disabled(!enabled),
        ctx.compact,
    );

    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }

    btn.dropdown_menu(move |menu: PopupMenu, _, cx| {
        crate::ui::dialogs::shell_dialogs::populate_table_grid_popup_menu(
            menu,
            enabled,
            catalog(loc),
            Rc::clone(&menu_dispatch),
            cx,
        )
    })
    .into_any_element()
}

fn render_simple_option_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    button_label: String,
    options: Vec<(String, Value, bool)>,
) -> AnyElement {
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let elem_id = format!("{}-dd-{slot_id}", ctx.id_prefix);
    let menu_dispatch = Rc::clone(&ctx.on_slot);

    let btn = style_ribbon_dropdown_button(
        Button::new(SharedString::from(elem_id))
            .label(button_label)
            .icon(lucide_15_icon(slot_icon(slot_id)))
            .tooltip(tip)
            .disabled(!slot.state.enabled),
        ctx.compact,
    );

    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }

    btn.dropdown_menu(move |mut menu: PopupMenu, _, _| {
        for (opt_label, payload, checked) in &options {
            let d = Rc::clone(&menu_dispatch);
            let val = payload.clone();
            let item = PopupMenuItem::new(opt_label.clone())
                .checked(*checked)
                .on_click(move |_, window, cx| {
                    d(slot_id, Some(val.clone()), window, cx);
                });
            menu = menu.item(item);
        }
        menu
    })
    .into_any_element()
}

fn render_style_gallery_chip(
    chip: &StyleQuickPick,
    is_selected: bool,
    enabled: bool,
    ctx: &SlotRenderContext<'_>,
    _cx: &App,
) -> AnyElement {
    let dispatch = Rc::clone(&ctx.on_slot);
    let click_preview = ctx.on_live_preview.clone();
    let style_id = chip.style_id.clone();
    let chip_id = format!("{}-style-chip-{}", ctx.id_prefix, chip.style_id);
    let preview_size = chip.font_size_pt.clamp(10.0, 12.5);
    let tokens = ctx.tokens;
    let target = enabled.then(|| LivePreviewTarget::Style {
        style_id: chip.style_id.clone(),
    });

    let chip_btn = div()
        .id(SharedString::from(chip_id))
        .h(px(RIBBON_ICON_BUTTON_PX))
        .px_1p5()
        .min_w(px(52.0))
        .max_w(px(86.0))
        .rounded_sm()
        .border_1()
        .border_color(if is_selected {
            tokens.active_chip_border
        } else {
            tokens.ribbon_border
        })
        .bg(if is_selected {
            tokens.active_chip_bg
        } else {
            tokens.ribbon_group_bg
        })
        .when(enabled, |el| el.cursor_pointer())
        .when(enabled, |el| {
            el.on_click(move |_, window, cx| {
                clear_live_preview_now(click_preview.as_ref(), window, cx);
                dispatch(
                    "styles.gallery",
                    Some(Value::String(style_id.clone())),
                    window,
                    cx,
                );
            })
        })
        .child(
            h_flex().h_full().items_center().justify_center().child(
                div()
                    .truncate()
                    .text_size(px(preview_size))
                    .font_weight(if chip.bold {
                        FontWeight::BOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .when(chip.italic, |d| d.italic())
                    .when_some(chip.color_rgb, |d, hex| d.text_color(rgb(hex)))
                    .child(chip.display_name.clone()),
            ),
        );
    attach_hover_preview(chip_btn, target, ctx.on_live_preview.as_ref()).into_any_element()
}

fn render_styles_more_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let enabled = slot.state.enabled;
    let tip = slot_tooltip_text(slot);
    let all_styles = ctx.styles.to_vec();
    let active_style = ctx.active_style_id.map(str::to_owned);
    let menu_dispatch = Rc::clone(&ctx.on_slot);
    let menu_preview = ctx.on_live_preview.clone();
    let open_pane = ctx.on_open_styles_pane.clone();
    let pane_item_label = cat.translate("styles.selectAriaLabel");
    let more_id = format!("{}-styles-more", ctx.id_prefix);
    let id_prefix = ctx.id_prefix;

    let dropdown_btn = Button::new(SharedString::from(more_id))
        .icon(lucide_15_icon(IconName::ChevronDown))
        .tooltip(tip)
        .disabled(!enabled)
        .when(ctx.compact, |b| b.large())
        .when(!ctx.compact, |b| b.small().h(px(RIBBON_TALL_BUTTON_PX)))
        .outline();

    if !should_attach_slot_dropdown_menu(slot) {
        return dropdown_btn.into_any_element();
    }

    dropdown_btn
        .dropdown_menu(move |mut menu: PopupMenu, window, cx| {
            attach_menu_dismiss_clear_preview(window, cx, menu_preview.as_ref());
            for (idx, st) in all_styles.iter().enumerate() {
                let d = Rc::clone(&menu_dispatch);
                let click_preview = menu_preview.clone();
                let hover_preview = menu_preview.clone();
                let sid = st.style_id.clone();
                let target = LivePreviewTarget::Style {
                    style_id: sid.clone(),
                };
                let is_cur = active_style.as_deref() == Some(sid.as_str());
                let title = st.display_name.clone();
                let preview_px = st.font_size_pt.clamp(11.0, 16.0);
                let bold = st.bold;
                let color_rgb = st.color_rgb;
                let item_id = format!("{id_prefix}-style-menu-{idx}");
                let item = PopupMenuItem::element(move |_, cx| {
                    let row = div()
                        .id(SharedString::from(item_id.clone()))
                        .flex_1()
                        .w_full()
                        .child(
                            h_flex().flex_row_dir(cx).gap_2().items_center().child(
                                div()
                                    .text_size(px(preview_px))
                                    .font_weight(if bold {
                                        FontWeight::BOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .when_some(color_rgb, |el, hex| el.text_color(rgb(hex)))
                                    .child(title.clone()),
                            ),
                        );
                    attach_hover_preview(row, Some(target.clone()), hover_preview.as_ref())
                })
                .checked(is_cur)
                .on_click(move |_, window, cx| {
                    clear_live_preview_now(click_preview.as_ref(), window, cx);
                    d(
                        "styles.gallery",
                        Some(Value::String(sid.clone())),
                        window,
                        cx,
                    );
                });
                menu = menu.item(item);
            }
            if let Some(ref open) = open_pane {
                let open_cb = Rc::clone(open);
                let pane_preview = menu_preview.clone();
                menu = menu.separator().item(
                    PopupMenuItem::new(pane_item_label.clone())
                        .icon(lucide_15_icon(IconName::SwatchBook))
                        .on_click(move |_, window, cx| {
                            clear_live_preview_now(pane_preview.as_ref(), window, cx);
                            open_cb(window, cx);
                        }),
                );
            }
            menu
        })
        .into_any_element()
}

fn render_styles_gallery_widget(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    if ctx.compact {
        let active_name = ctx
            .styles
            .iter()
            .find(|s| Some(s.style_id.as_str()) == ctx.active_style_id)
            .map(|s| s.display_name.clone())
            .unwrap_or_else(|| slot.label.clone());
        let options: Vec<(String, Value, bool, Option<LivePreviewTarget>)> = ctx
            .styles
            .iter()
            .map(|st| {
                (
                    st.display_name.clone(),
                    Value::String(st.style_id.clone()),
                    Some(st.style_id.as_str()) == ctx.active_style_id,
                    Some(LivePreviewTarget::Style {
                        style_id: st.style_id.clone(),
                    }),
                )
            })
            .collect();
        return render_hover_preview_option_dropdown(slot, ctx, active_name, options);
    }

    let enabled = slot.state.enabled;
    let (top_chips, bottom_chips) = partition_style_gallery_rows(ctx.styles);
    let build_chip_row = |chips: &[StyleQuickPick]| {
        let mut row = h_flex().flex_row_dir(cx).gap_0p5().items_center();
        for chip in chips {
            let is_selected = ctx.active_style_id == Some(chip.style_id.as_str());
            row = row.child(render_style_gallery_chip(
                chip,
                is_selected,
                enabled,
                ctx,
                cx,
            ));
        }
        row
    };
    let stacked = v_flex()
        .gap_0p5()
        .child(build_chip_row(top_chips))
        .when(!bottom_chips.is_empty(), |col| {
            col.child(build_chip_row(bottom_chips))
        });

    h_flex()
        .flex_row_dir(cx)
        .gap_1()
        .items_center()
        .child(stacked)
        .child(render_styles_more_dropdown(slot, ctx, cat))
        .into_any_element()
}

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

/// Returns the Lucide 1.5px icon associated with `mode`.
#[must_use]
pub const fn editor_mode_icon(mode: EditorMode) -> IconName {
    match mode {
        EditorMode::Editing => IconName::Pencil,
        EditorMode::Reviewing => IconName::FilePenLine,
        EditorMode::Viewing => IconName::Eye,
    }
}

/// Projects the three Editor Mode options (`Editing`, `Reviewing`, `Viewing`) for `session`.
#[must_use]
pub fn editor_mode_menu_options(session: &EditorSession) -> Vec<EditorModeOption> {
    let cat = catalog(session.locale());
    let active = session.editor_mode();
    let prot = read_document_protection(session.package());
    let read_only_restricted = prot.enforced
        && matches!(
            prot.edit,
            DocumentProtectionEdit::ReadOnly
                | DocumentProtectionEdit::Comments
                | DocumentProtectionEdit::Forms
        );
    let tracked_only = prot.enforced && prot.edit == DocumentProtectionEdit::TrackedChanges;

    let specs = [
        (
            EditorMode::Editing,
            "editorMode.editing",
            "editorMode.editingDesc",
            !read_only_restricted && !tracked_only,
            if tracked_only {
                Some(cat.translate("disabledReason.trackedOnly"))
            } else if read_only_restricted {
                Some(cat.translate("disabledReason.viewing"))
            } else {
                None
            },
        ),
        (
            EditorMode::Reviewing,
            "editorMode.reviewing",
            "editorMode.reviewingDesc",
            !read_only_restricted,
            read_only_restricted.then(|| cat.translate("disabledReason.viewing")),
        ),
        (
            EditorMode::Viewing,
            "editorMode.viewing",
            "editorMode.viewingDesc",
            true,
            None,
        ),
    ];

    specs
        .into_iter()
        .map(
            |(mode, label_key, desc_key, enabled, disabled_reason)| EditorModeOption {
                mode,
                icon: editor_mode_icon(mode),
                label: cat.translate(label_key),
                description: cat.translate(desc_key),
                active: active == mode,
                enabled,
                disabled_reason,
            },
        )
        .collect()
}

/// Projects the Editor Mode options (`Editing`, `Reviewing`, `Viewing`) filtered by `allow_reviewing`.
#[must_use]
pub fn editor_mode_menu_options_filtered(
    session: &EditorSession,
    allow_reviewing: bool,
) -> Vec<EditorModeOption> {
    editor_mode_menu_options(session)
        .into_iter()
        .filter(|opt| allow_reviewing || opt.mode != EditorMode::Reviewing)
        .collect()
}

/// Renders the Editor Mode switcher button + dropdown (`Editing`, `Reviewing`, `Viewing`).
#[must_use]
pub fn render_editor_mode_menu(
    id: &'static str,
    session: &EditorSession,
    allow_reviewing: bool,
    on_slot: SlotDispatcher,
    cx: &App,
) -> AnyElement {
    let cat = catalog(session.locale());
    let options = editor_mode_menu_options_filtered(session, allow_reviewing);
    let active_mode = session.editor_mode();
    let active_opt = options.iter().find(|opt| opt.active).unwrap_or(&options[0]);
    let active_icon = editor_mode_icon(active_mode);
    let active_label = active_opt.label.clone();

    Button::new(id)
        .small()
        .outline()
        .tooltip(cat.translate("editorMode.menuTooltip"))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .child(lucide_15_icon(active_icon))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .child(active_label),
                )
                .child(lucide_15_icon(IconName::ChevronDown)),
        )
        .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu: PopupMenu, _, _| {
            for opt in &options {
                let d = Rc::clone(&on_slot);
                let mode_str = opt.mode.as_str();
                let icon = opt.icon;
                let title = opt.label.clone();
                let desc = match &opt.disabled_reason {
                    Some(reason) => format!("{} ({reason})", opt.description),
                    None => opt.description.clone(),
                };
                menu = menu.item(
                    PopupMenuItem::element(move |_, cx| {
                        h_flex()
                            .flex_row_dir(cx)
                            .items_start()
                            .gap_2p5()
                            .w(px(216.0))
                            .py_0p5()
                            .child(div().flex_none().pt(px(2.0)).child(lucide_15_icon(icon)))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(title.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .whitespace_normal()
                                            .child(desc.clone()),
                                    ),
                            )
                    })
                    .checked(opt.active)
                    .disabled(!opt.enabled)
                    .on_click(move |_, window, app| {
                        d(
                            "view.editorMode",
                            Some(json!({ "mode": mode_str })),
                            window,
                            app,
                        );
                    }),
                );
            }
            menu
        })
        .into_any_element()
}

const MASTER_SUBDOC_SCROLL_THRESHOLD: usize = 8;
const MASTER_SUBDOC_MENU_MAX_HEIGHT_PX: f32 = 280.0;
const MASTER_SUBDOC_SCROLLBAR_GUTTER_PX: f32 = 16.0;

/// Returns `(max_height_px, right_gutter_px)` for the Master subdocument dropdown menu.
#[must_use]
pub(crate) const fn master_subdoc_menu_scroll_params(item_count: usize) -> (Option<f32>, f32) {
    if item_count > MASTER_SUBDOC_SCROLL_THRESHOLD {
        (
            Some(MASTER_SUBDOC_MENU_MAX_HEIGHT_PX),
            MASTER_SUBDOC_SCROLLBAR_GUTTER_PX,
        )
    } else {
        (None, 0.0)
    }
}

/// Formats a linked [`MasterSubDocEntry`] into `(filename, directory)` matching the Recent menu style.
#[must_use]
pub(crate) fn format_master_subdoc_menu_entry(
    entry: &MasterSubDocEntry,
    master_source: Option<&Path>,
) -> (String, String) {
    let display_path =
        crate::native_io::display_path_for_master_subdoc(master_source, &entry.target_path);
    crate::ui::ribbon::format_recent_menu_entry(&display_path)
}

/// Renders the `"Master"` top-bar dropdown button listing linked subdocuments to open in a new window.
#[must_use]
pub(crate) fn render_master_subdocs_menu_button(
    id: &'static str,
    locale: Locale,
    master_source: Option<&Path>,
    subdocs: &[MasterSubDocEntry],
    on_open_subdoc: MasterSubDocOpenCallback,
    cx: &App,
) -> AnyElement {
    let cat = catalog(locale);
    let label = cat.translate("desktop.masterBarButton");
    let tooltip = cat.translate("desktop.masterBarTooltip");
    let items: Vec<(String, String, String)> = subdocs
        .iter()
        .map(|entry| {
            let (name, dir) = format_master_subdoc_menu_entry(entry, master_source);
            (entry.target_path.clone(), name, dir)
        })
        .collect();

    Button::new(id)
        .small()
        .outline()
        .tooltip(tooltip)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .child(lucide_15_icon(IconName::BookOpenText))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .line_height(gpui_kit::relative(1.35))
                        .child(label),
                )
                .child(lucide_15_icon(IconName::ChevronDown)),
        )
        .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu: PopupMenu, _, _| {
            let (max_h, right_pad) = master_subdoc_menu_scroll_params(items.len());
            if let Some(cap) = max_h {
                menu = menu.max_h(px(cap)).scrollable(true);
            }
            for (target_path, name_owned, path_owned) in &items {
                let cb = Rc::clone(&on_open_subdoc);
                let target = target_path.clone();
                let name_line = name_owned.clone();
                let path_line = path_owned.clone();
                menu = menu.item(
                    PopupMenuItem::element(move |_, _| {
                        let name_text = name_line.clone();
                        let path_text = path_line.clone();
                        v_flex()
                            .gap_0p5()
                            .py_0p5()
                            .when(right_pad > 0.0, |col| col.pr(px(right_pad)))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .line_height(gpui_kit::relative(1.3))
                                    .child(name_text),
                            )
                            .when(!path_text.is_empty(), |col| {
                                col.child(
                                    div()
                                        .text_xs()
                                        .opacity(0.72)
                                        .line_height(gpui_kit::relative(1.3))
                                        .child(path_text),
                                )
                            })
                    })
                    .icon(lucide_15_icon(IconName::FileText))
                    .on_click(move |_, win, app| cb(target.clone(), win, app)),
                );
            }
            menu
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rocx_commands::{EditorSession, RIBBON_TABS, SessionConfig, SlotShape};
    use rocx_contracts::{NodeId, ResourceLimits};
    use rocx_i18n::{Locale, catalog};
    use rocx_store::{
        NodeKind, OoxmlAttribute, OoxmlElement, PrefixTag, XmlNamespace,
        embedded_default_normal_dotx, ensure_settings_part, new_document_from_template,
        upsert_settings_element,
    };

    use crate::chrome_router::HostChromeRouter;
    use crate::profile::DesktopSettings;
    use crate::state::DesktopChromeState;

    use super::{
        clear_reviewer_filter_payload, collect_font_family_catalog, collect_style_quick_picks,
        image_wrap_presets, locale_display_name, margin_presets, markup_mode_presets,
        orientation_presets, page_size_presets, paragraph_border_presets,
        should_attach_slot_dropdown_menu, slot_icon, table_align_presets, table_border_presets,
        toggle_markup_category_payload, toggle_reviewer_filter_payload,
    };

    #[test]
    fn font_family_catalog_deduplicates_case_insensitively_and_pins_word_fonts() {
        let sys = vec![
            "calibri".to_owned(),
            "Zebra Sans".to_owned(),
            "Arial".to_owned(),
            "Alpha Mono".to_owned(),
        ];
        let doc = vec!["Alpha Mono".to_owned(), "Document Custom".to_owned()];
        let list = collect_font_family_catalog(&sys, &doc);
        assert_eq!(list[0], "Calibri");
        assert!(
            list.iter()
                .filter(|f| f.eq_ignore_ascii_case("calibri"))
                .count()
                == 1
        );
        assert!(
            list.iter()
                .filter(|f| f.eq_ignore_ascii_case("alpha mono"))
                .count()
                == 1
        );
        assert!(list.iter().any(|f| f == "Document Custom"));
        assert!(list.iter().any(|f| f == "Zebra Sans"));
    }

    #[test]
    fn style_quick_picks_resolve_valid_cascade_previews() {
        let tpl = embedded_default_normal_dotx();
        let pkg = new_document_from_template(&tpl, None, false).expect("doc");
        let session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("sess");
        let picks = collect_style_quick_picks(&session);
        assert!(!picks.is_empty());
        assert!(picks.iter().any(|p| p.style_id == "Normal"));
    }

    #[test]
    fn presets_and_slot_icons_cover_every_ribbon_slot_with_valid_i18n() {
        for loc in Locale::ALL {
            let cat = catalog(loc);
            let margins = margin_presets(cat);
            let orientations = orientation_presets(cat);
            let page_sizes = page_size_presets(cat);
            let wraps = image_wrap_presets(cat);
            let aligns = table_align_presets(cat);
            let para_borders = paragraph_border_presets(cat);
            let tbl_borders = table_border_presets(cat);

            assert_eq!(margins.len(), 4);
            assert_eq!(orientations.len(), 2);
            assert_eq!(page_sizes.len(), 5);
            assert_eq!(wraps.len(), 7);
            assert_eq!(aligns.len(), 3);
            assert_eq!(para_borders.len(), 4);
            assert_eq!(tbl_borders.len(), 2);

            for (_, label) in &margins {
                assert!(!label.is_empty() && !label.starts_with("??"), "{label}");
            }
            for (label, _) in para_borders.iter().chain(tbl_borders.iter()) {
                assert!(!label.is_empty() && !label.starts_with("??"), "{label}");
            }
            assert!(!locale_display_name(loc).is_empty());
        }
        assert_eq!(locale_display_name(Locale::Ko), "한국어");
        for tab in RIBBON_TABS {
            for group in tab.groups {
                for slot_id in group.slots {
                    let _ = slot_icon(slot_id);
                }
            }
        }
        for review_slot in [
            "review.track_changes",
            "review.markup_mode",
            "review.show_markup",
            "review.reviewing_pane",
            "review.accept",
            "review.accept_next",
            "review.accept_all",
            "review.reject",
            "review.reject_next",
            "review.reject_all",
            "review.prev_change",
            "review.next_change",
            "comment.new",
            "comment.delete",
            "comment.prev",
            "comment.next",
            "comment.show_pane",
            "compare.documents",
            "review.merge",
            "review.inspectPrivacy",
            "review.redact",
            "file.exportFodt",
            "file.exportHwpx",
            "file.exportRtf",
            "file.exportTxt",
            "file.exportHtml",
            "file.exportEpub",
            "version.history",
            "version.save_named",
            "review.protectDocument",
            "view.printLayout",
            "view.webLayout",
            "view.draftView",
            "view.outlineView",
            "view.readMode",
            "view.fullScreen",
            "view.printPreview",
            "view.singlePage",
            "view.multiPage",
            "view.bookView",
            "view.hideWhitespace",
            "view.splitView",
            "view.splitSideBySide",
            "table.sort",
            "table.convertTextToTable",
            "table.convertTableToText",
        ] {
            assert_ne!(
                slot_icon(review_slot),
                gpui_kit::assets::IconName::SlidersHorizontal,
                "review slot `{review_slot}` must map to an explicit IconName"
            );
        }
        for loc in Locale::ALL {
            let modes = markup_mode_presets(catalog(loc));
            assert_eq!(modes.len(), 4);
            for (_, _, label) in modes {
                assert!(!label.is_empty() && !label.starts_with("??"), "{label}");
            }
        }
    }

    #[test]
    fn page_layout_presets_and_swatches_resolve_all_14_locales() {
        for loc in Locale::ALL {
            let cat = catalog(loc);
            let cols = super::column_presets(cat);
            assert_eq!(cols.len(), 3);
            for (_, label) in cols {
                assert!(!label.is_empty() && !label.starts_with("??"), "{label}");
            }
            let ln = super::line_numbers_presets(cat);
            assert_eq!(ln.len(), 4);
            for (_, label) in ln {
                assert!(!label.is_empty() && !label.starts_with("??"), "{label}");
            }
            assert!(super::page_color_swatches().len() >= 8);
            for swatch in super::page_color_swatches() {
                let label = cat.translate(swatch.label_key);
                assert!(!label.is_empty() && !label.starts_with("??"), "{label}");
            }
        }
    }

    #[test]
    fn disabled_dropdown_and_color_split_slots_suppress_popup_menus() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let chrome = DesktopChromeState::from_settings(&DesktopSettings::default());

        // Editable document: wired Dropdown/ColorSplit slots allow menus.
        let editable_tabs = HostChromeRouter::project_ribbon_tabs(&session, &chrome);
        let mut saw_design_theme_dropdown = false;
        let mut saw_enabled_dropdown = false;
        let mut saw_enabled_color_split = false;
        for tab in &editable_tabs {
            for grp in &tab.groups {
                for slot in &grp.slots {
                    if matches!(
                        slot.descriptor.shape,
                        SlotShape::Dropdown | SlotShape::ColorSplit
                    ) {
                        assert_eq!(should_attach_slot_dropdown_menu(slot), slot.state.enabled);
                        if slot.descriptor.id == "design.themes" {
                            assert!(should_attach_slot_dropdown_menu(slot));
                            saw_design_theme_dropdown = true;
                        } else if slot.descriptor.shape == SlotShape::Dropdown && slot.state.enabled
                        {
                            saw_enabled_dropdown = true;
                        } else if slot.descriptor.shape == SlotShape::ColorSplit
                            && slot.state.enabled
                        {
                            saw_enabled_color_split = true;
                        }
                    }
                }
            }
        }
        assert!(saw_design_theme_dropdown);
        assert!(saw_enabled_dropdown);
        assert!(saw_enabled_color_split);

        // Read-only protected document: every formatting Dropdown and ColorSplit suppresses its popup menu.
        let mut pkg = session.package().clone();
        ensure_settings_part(&mut pkg).expect("settings");
        let prot = OoxmlElement {
            id: NodeId(0),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from("documentProtection"),
            meta: None,
            attributes: Box::new([
                OoxmlAttribute::new(
                    XmlNamespace::Wml,
                    Arc::from("edit"),
                    Some(Arc::from("w")),
                    "readOnly",
                ),
                OoxmlAttribute::new(
                    XmlNamespace::Wml,
                    Arc::from("enforcement"),
                    Some(Arc::from("w")),
                    "1",
                ),
            ]),
            children: Box::new([]),
        };
        upsert_settings_element(&mut pkg, "documentProtection", Some(prot)).expect("protect");
        let bytes = pkg.to_bytes().expect("bytes");
        let (reloaded, _) =
            rocx_store::OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reload");
        session = EditorSession::from_package(reloaded, None, SessionConfig::default()).unwrap();

        let ro_tabs = HostChromeRouter::project_ribbon_tabs(&session, &chrome);
        for slot_id in [
            "font.family",
            "font.size",
            "styles.gallery",
            "design.themes",
            "design.colors",
            "design.fonts",
            "text.color",
            "text.highlight",
            "paragraph.shading",
        ] {
            let slot = ro_tabs
                .iter()
                .flat_map(|t| &t.groups)
                .flat_map(|g| &g.slots)
                .find(|s| s.descriptor.id == slot_id)
                .unwrap_or_else(|| panic!("missing slot `{slot_id}`"));
            assert!(!slot.state.enabled, "{slot_id} should be disabled");
            assert!(
                !should_attach_slot_dropdown_menu(slot),
                "{slot_id} must not attach popup menu when disabled"
            );
        }
    }

    #[test]
    fn review_markup_mode_and_reviewer_filter_payloads_round_trip() {
        use rocx_commands::execute_slot;
        use rocx_contracts::{MarkupFilter, MarkupViewMode};

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        for loc in Locale::ALL {
            let modes = markup_mode_presets(catalog(loc));
            assert_eq!(modes.len(), 4);
            assert_eq!(modes[0].1, MarkupViewMode::AllMarkup);
            assert_eq!(modes[1].1, MarkupViewMode::SimpleMarkup);
            assert_eq!(modes[2].1, MarkupViewMode::NoMarkup);
            assert_eq!(modes[3].1, MarkupViewMode::Original);
            for (wire, mode, label) in &modes {
                assert!(!label.trim().is_empty() && !label.starts_with("??"));
                execute_slot(
                    &mut session,
                    "review.markup_mode",
                    Some(serde_json::Value::String((*wire).to_owned())),
                )
                .expect("set markup mode");
                assert_eq!(session.markup_mode(), *mode);
            }
        }

        for (field, check_fn) in [
            (
                "showComments",
                (|f: &MarkupFilter| f.show_comments) as fn(&MarkupFilter) -> bool,
            ),
            (
                "showInsertionsDeletions",
                (|f: &MarkupFilter| f.show_insertions_deletions) as fn(&MarkupFilter) -> bool,
            ),
            (
                "showFormatting",
                (|f: &MarkupFilter| f.show_formatting) as fn(&MarkupFilter) -> bool,
            ),
        ] {
            let payload = toggle_markup_category_payload(session.markup_filter(), field);
            execute_slot(&mut session, "review.show_markup", Some(payload))
                .expect("toggle category off");
            assert!(!check_fn(session.markup_filter()));
            let restore = toggle_markup_category_payload(session.markup_filter(), field);
            execute_slot(&mut session, "review.show_markup", Some(restore))
                .expect("toggle category on");
            assert!(check_fn(session.markup_filter()));
        }

        let hide_alice = toggle_reviewer_filter_payload(session.markup_filter(), "Alice");
        execute_slot(&mut session, "review.show_markup", Some(hide_alice)).expect("hide Alice");
        assert!(!session.markup_filter().is_author_visible("Alice"));
        assert!(session.markup_filter().is_author_visible("Bob"));

        let hide_bob = toggle_reviewer_filter_payload(session.markup_filter(), "Bob");
        execute_slot(&mut session, "review.show_markup", Some(hide_bob)).expect("hide Bob");
        assert!(!session.markup_filter().is_author_visible("Alice"));
        assert!(!session.markup_filter().is_author_visible("Bob"));

        let show_alice = toggle_reviewer_filter_payload(session.markup_filter(), "Alice");
        execute_slot(&mut session, "review.show_markup", Some(show_alice)).expect("show Alice");
        assert!(session.markup_filter().is_author_visible("Alice"));
        assert!(!session.markup_filter().is_author_visible("Bob"));

        let clear_all = clear_reviewer_filter_payload();
        execute_slot(&mut session, "review.show_markup", Some(clear_all)).expect("clear all");
        assert!(session.markup_filter().hidden_authors.is_empty());
        assert!(session.markup_filter().is_author_visible("Bob"));
    }

    #[test]
    fn dropdown_scroll_threshold_suppresses_scrollbars_on_short_menus() {
        assert_eq!(
            super::slot_icon("text.superscript"),
            gpui_kit::assets::IconName::Superscript
        );
        assert_eq!(
            super::slot_icon("text.subscript"),
            gpui_kit::assets::IconName::Subscript
        );
        assert!(!super::should_dropdown_scroll(0, 40));
        assert!(!super::should_dropdown_scroll(16, 40));
        assert!(!super::should_dropdown_scroll(40, 40));
        assert!(super::should_dropdown_scroll(41, 40));
    }

    #[test]
    fn design_theme_preset_detection_and_icons_cover_all_presets() {
        use rocx_commands::{THEME_PRESETS, execute_slot};

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        assert_eq!(
            super::active_theme_preset_ids(session.package()),
            (None, None)
        );

        for preset in THEME_PRESETS {
            execute_slot(
                &mut session,
                "design.themes",
                Some(serde_json::Value::String(preset.id.to_owned())),
            )
            .expect("apply theme slot");
            assert_eq!(
                super::active_theme_preset_ids(session.package()),
                (Some(preset.id), Some(preset.id))
            );
        }

        assert_eq!(super::parse_rgb_hex_u24("90C226"), 0x90C226);
        assert_eq!(super::parse_rgb_hex_u24("invalid"), 0x4472C4);

        for slot_id in [
            "design.themes",
            "design.colors",
            "design.fonts",
            "edit.pasteSpecial",
            "edit.pastePlain",
            "format.font",
            "format.paragraph",
            "format.tabs",
            "format.bordersAndShading",
            "insert.dropCap",
            "insert.watermark",
            "design.pageColor",
            "design.pageBorders",
            "layout.columns",
            "layout.lineNumbers",
            "layout.paragraphComposer",
            "insert.sectionBreakEvenPage",
            "insert.sectionBreakOddPage",
        ] {
            assert_ne!(
                super::slot_icon(slot_id),
                gpui_kit::assets::IconName::SlidersHorizontal,
                "`{slot_id}` must map to an explicit Lucide icon"
            );
        }
        assert_eq!(
            super::slot_icon("image.crop"),
            gpui_kit::assets::IconName::Crop
        );
    }

    #[test]
    fn color_swatch_preview_target_maps_text_and_highlight_swatches_cleanly() {
        use crate::ui::live_preview::LivePreviewTarget;

        assert_eq!(
            super::color_swatch_preview_target("text.color", "auto"),
            Some(LivePreviewTarget::TextColor {
                hex: Some("auto".to_owned()),
            })
        );
        assert_eq!(
            super::color_swatch_preview_target("text.color", "C00000"),
            Some(LivePreviewTarget::TextColor {
                hex: Some("C00000".to_owned()),
            })
        );
        assert_eq!(
            super::color_swatch_preview_target("text.highlight", "none"),
            Some(LivePreviewTarget::HighlightColor { color: None })
        );
        assert_eq!(
            super::color_swatch_preview_target("text.highlight", "yellow"),
            Some(LivePreviewTarget::HighlightColor {
                color: Some("yellow".to_owned()),
            })
        );
        assert_eq!(
            super::color_swatch_preview_target("paragraph.shading", "FFF2CC"),
            None
        );
    }

    #[test]
    fn ui_theme_presets_and_icons_use_expected_lucide_variants() {
        use gpui_kit::assets::IconName;
        use rocx_contracts::UiThemePreference;
        use rocx_i18n::{Locale, catalog};

        assert_eq!(super::slot_icon("view.theme"), IconName::Contrast);
        assert_eq!(super::slot_icon("view.darkCanvas"), IconName::Moon);
        assert_eq!(super::slot_icon("view.gridlines"), IconName::Grid3x3);
        assert_eq!(super::slot_icon("view.snapToGrid"), IconName::Magnet);
        assert_eq!(super::slot_icon("view.baselineGrid"), IconName::Baseline);
        assert_eq!(super::slot_icon("view.boundaries"), IconName::SquareDashed);
        assert_eq!(
            super::slot_icon("view.gridConfig"),
            IconName::RulerDimensionLine
        );
        for &pt in super::GRID_SPACING_PRESETS_PT {
            assert!((4.0..=144.0).contains(&pt));
        }
        for &pt in super::BASELINE_STEP_PRESETS_PT {
            assert!((4.0..=144.0).contains(&pt));
        }
        assert_eq!(
            super::ui_theme_icon(UiThemePreference::System),
            IconName::Monitor
        );
        assert_eq!(
            super::ui_theme_icon(UiThemePreference::Light),
            IconName::Sun
        );
        assert_eq!(
            super::ui_theme_icon(UiThemePreference::Dark),
            IconName::Moon
        );
        assert_eq!(
            super::ui_theme_icon(UiThemePreference::HighContrastDark),
            IconName::Contrast
        );

        for loc in Locale::ALL {
            let presets = super::ui_theme_presets(catalog(loc));
            assert_eq!(presets.len(), 4);
            assert_eq!(presets[0].0, "system");
            assert_eq!(presets[1].0, "light");
            assert_eq!(presets[2].0, "dark");
            assert_eq!(presets[3].0, "highContrastDark");
            assert!(presets.iter().all(|(_, _, _, lbl)| !lbl.starts_with("??")));
        }
    }

    #[test]
    fn format_painter_double_click_triggers_sticky_mode_and_new_icons_use_lucide() {
        use gpui_kit::{
            ClickEvent, MouseClickEvent, MouseDownEvent, MouseUpEvent, TouchClickEvent,
        };
        use serde_json::json;

        let single = ClickEvent::Mouse(MouseClickEvent {
            down: MouseDownEvent {
                click_count: 1,
                ..Default::default()
            },
            up: MouseUpEvent {
                click_count: 1,
                ..Default::default()
            },
        });
        let double = ClickEvent::Mouse(MouseClickEvent {
            down: MouseDownEvent {
                click_count: 2,
                ..Default::default()
            },
            up: MouseUpEvent {
                click_count: 2,
                ..Default::default()
            },
        });
        let touch_double = ClickEvent::Touch(TouchClickEvent {
            tap_count: 2,
            ..Default::default()
        });

        assert_eq!(
            super::slot_click_params_for_event("edit.formatPainter", &single, None),
            None
        );
        assert_eq!(
            super::slot_click_params_for_event("edit.formatPainter", &double, None),
            Some(json!({ "sticky": true }))
        );
        assert_eq!(
            super::slot_click_params_for_event("edit.formatPainter", &touch_double, None),
            Some(json!({ "sticky": true }))
        );
        assert_eq!(
            super::slot_click_params_for_event("edit.copy", &double, None),
            None
        );
        assert_eq!(
            super::slot_icon("style.updateFromSelection"),
            gpui_kit::assets::IconName::RotateCw
        );
        assert_eq!(
            super::slot_icon("table.editTableStyle"),
            gpui_kit::assets::IconName::Table2
        );
    }

    #[test]
    fn image_adjust_slots_and_color_mode_presets_resolve_across_all_locales() {
        for slot_id in ["image.colorMode", "image.compress", "image.resetEffects"] {
            assert_ne!(
                super::slot_icon(slot_id),
                gpui_kit::assets::IconName::SlidersHorizontal,
                "`{slot_id}` must map to an explicit Lucide icon"
            );
        }
        for loc in Locale::ALL {
            let presets = super::image_color_mode_presets(catalog(loc));
            assert_eq!(presets.len(), 6);
            assert_eq!(presets[0].0, "normal");
            assert_eq!(presets[5].0, "invert");
            assert!(
                presets
                    .iter()
                    .all(|(_, label)| !label.starts_with("??") && !label.is_empty())
            );
        }
    }

    #[test]
    fn m18_form_slots_have_explicit_lucide_icons() {
        for slot_id in [
            "insert.contentControl",
            "form.properties",
            "form.designMode",
            "form.prevField",
            "form.nextField",
            "form.validateAll",
            "form.removeControl",
        ] {
            assert_ne!(
                super::slot_icon(slot_id),
                gpui_kit::assets::IconName::SlidersHorizontal,
                "`{slot_id}` must map to an explicit Lucide 1.5px icon"
            );
        }
    }

    #[test]
    fn m19_proofing_slots_have_explicit_lucide_icons() {
        for slot_id in [
            "layout.hyphenation",
            "tools.thesaurus",
            "tools.dictionaries",
        ] {
            assert_ne!(
                super::slot_icon(slot_id),
                gpui_kit::assets::IconName::SlidersHorizontal,
                "`{slot_id}` must map to an explicit Lucide 1.5px icon"
            );
        }
    }

    #[test]
    fn editor_mode_menu_options_reflect_active_mode_and_protection() {
        use gpui_kit::assets::IconName;
        use rocx_commands::{CommandRequest, execute_slot};
        use rocx_contracts::{CommandId, EditorMode};
        use serde_json::json;

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let edit_opts = super::editor_mode_menu_options(&session);
        assert_eq!(edit_opts.len(), 3);
        assert_eq!(edit_opts[0].mode, EditorMode::Editing);
        assert_eq!(edit_opts[0].icon, IconName::Pencil);
        assert!(edit_opts[0].active && edit_opts[0].enabled);
        assert_eq!(edit_opts[1].mode, EditorMode::Reviewing);
        assert_eq!(edit_opts[1].icon, IconName::FilePenLine);
        assert!(!edit_opts[1].active && edit_opts[1].enabled);
        assert_eq!(edit_opts[2].mode, EditorMode::Viewing);
        assert_eq!(edit_opts[2].icon, IconName::Eye);
        assert!(!edit_opts[2].active && edit_opts[2].enabled);

        // Localized labels and descriptions exist cleanly across locales.
        for loc in Locale::ALL {
            session.set_locale(loc);
            for opt in super::editor_mode_menu_options(&session) {
                assert!(!opt.label.is_empty() && !opt.label.starts_with("??"));
                assert!(!opt.description.is_empty() && !opt.description.starts_with("??"));
            }
        }
        session.set_locale(Locale::En);

        // Switching via slot highlights Reviewing / Viewing accurately.
        execute_slot(&mut session, "view.editorMode", Some(json!("reviewing"))).unwrap();
        let rev_opts = super::editor_mode_menu_options(&session);
        assert!(!rev_opts[0].active && rev_opts[1].active && !rev_opts[2].active);

        execute_slot(&mut session, "view.editorMode", Some(json!("viewing"))).unwrap();
        let view_opts = super::editor_mode_menu_options(&session);
        assert!(!view_opts[0].active && !view_opts[1].active && view_opts[2].active);

        // TrackedChanges protection disables Editing while keeping Reviewing & Viewing enabled.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("review.setDocumentProtection").unwrap(),
                json!({ "edit": "trackedChanges", "enforced": true }),
            ))
            .unwrap();
        let tracked_opts = super::editor_mode_menu_options(&session);
        assert!(!tracked_opts[0].enabled);
        assert!(tracked_opts[0].disabled_reason.is_some());
        assert!(tracked_opts[1].enabled);
        assert!(tracked_opts[2].enabled);

        // ReadOnly protection enforces Viewing and disables Editing & Reviewing.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("review.setDocumentProtection").unwrap(),
                json!({ "edit": "readOnly", "enforced": true }),
            ))
            .unwrap();
        let ro_opts = super::editor_mode_menu_options(&session);
        assert!(!ro_opts[0].enabled && !ro_opts[1].enabled && ro_opts[2].enabled);
        assert!(ro_opts[2].active);
        assert_eq!(super::slot_icon("view.editorMode"), IconName::Pencil);
    }

    #[test]
    fn issue10_all_button_slots_have_explicit_lucide_icons() {
        for desc in rocx_commands::SLOT_REGISTRY {
            if desc.shape == rocx_commands::SlotShape::Icon {
                let icon = super::slot_icon(desc.id);
                assert_ne!(
                    icon,
                    gpui_kit::assets::IconName::SlidersHorizontal,
                    "icon slot `{}` fell back to default SlidersHorizontal icon",
                    desc.id
                );
            }
        }
        assert_eq!(
            super::slot_icon("paragraph.lineSpacing"),
            gpui_kit::assets::IconName::ListChevronsUpDown
        );
        assert_eq!(
            super::slot_icon("paragraph.borders"),
            gpui_kit::assets::IconName::Grid3x3
        );
        assert_eq!(
            super::slot_icon("table.rowHeight"),
            gpui_kit::assets::IconName::Rows3
        );
        assert_eq!(
            super::slot_icon("window.newWindow"),
            gpui_kit::assets::IconName::AppWindow
        );
        assert_eq!(
            super::slot_icon("help.onlineHelp"),
            gpui_kit::assets::IconName::CircleQuestionMark
        );
        assert_eq!(
            super::slot_icon("help.howTo"),
            gpui_kit::assets::IconName::BookOpenText
        );
        assert_eq!(
            super::slot_icon("help.checkForUpdates"),
            gpui_kit::assets::IconName::RefreshCw
        );
        assert_eq!(
            super::slot_icon("help.about"),
            gpui_kit::assets::IconName::Info
        );
        assert_eq!(
            super::slot_icon("file.exit"),
            gpui_kit::assets::IconName::LogOut
        );
        assert_eq!(
            super::slot_icon("tools.fontViewer"),
            gpui_kit::assets::IconName::ALargeSmall
        );
        assert_eq!(
            super::slot_icon("tools.mailMerge"),
            gpui_kit::assets::IconName::FileOutput
        );
    }

    #[test]
    fn step_preset_f32_and_f64_step_exact_intermediate_and_boundary_values() {
        let fonts = super::font_size_presets();
        assert_eq!(super::step_preset_f32(fonts, 11.0, 1), 12.0);
        assert_eq!(super::step_preset_f32(fonts, 11.0, -1), 10.0);
        // Intermediate non-preset value jumps to next/prev preset cleanly
        assert_eq!(super::step_preset_f32(fonts, 11.5, 1), 12.0);
        assert_eq!(super::step_preset_f32(fonts, 11.5, -1), 11.0);
        // Shift (2x preset step) and boundary clamping
        assert_eq!(super::step_preset_f32(fonts, 11.0, 2), 14.0);
        assert_eq!(super::step_preset_f32(fonts, 8.0, -1), 8.0);
        assert_eq!(super::step_preset_f32(fonts, 72.0, 2), 72.0);

        let lines = super::line_spacing_multiples_slice();
        assert_eq!(super::step_preset_f64(lines, 1.15, 1), 1.5);
        assert_eq!(super::step_preset_f64(lines, 1.15, -1), 1.0);
    }

    #[test]
    fn ribbon_compact_sizing_partition_and_icon_only_labels_behave_consistently() {
        use super::{
            MAX_RIBBON_STYLE_CHIPS, RIBBON_ICON_BUTTON_PX, RIBBON_TALL_BUTTON_PX, StyleQuickPick,
            partition_style_gallery_rows, should_show_button_label,
        };

        const {
            assert!(RIBBON_ICON_BUTTON_PX < 36.0);
        }
        assert_eq!(RIBBON_TALL_BUTTON_PX, 2.0 * RIBBON_ICON_BUTTON_PX + 2.0);

        let make_chip = |idx: usize| StyleQuickPick {
            style_id: format!("s{idx}"),
            display_name: format!("Style {idx}"),
            font_family: None,
            font_size_pt: 11.0,
            bold: false,
            italic: false,
            color_rgb: None,
            is_heading: false,
            ui_priority: idx as u32,
        };

        let empty: Vec<StyleQuickPick> = Vec::new();
        let (t0, b0) = partition_style_gallery_rows(&empty);
        assert!(t0.is_empty() && b0.is_empty());

        let one = vec![make_chip(0)];
        let (t1, b1) = partition_style_gallery_rows(&one);
        assert_eq!(t1.len(), 1);
        assert!(b1.is_empty());

        let three: Vec<_> = (0..3).map(make_chip).collect();
        let (t3, b3) = partition_style_gallery_rows(&three);
        assert_eq!(t3.len(), 3);
        assert!(b3.is_empty());

        let four: Vec<_> = (0..4).map(make_chip).collect();
        let (t4, b4) = partition_style_gallery_rows(&four);
        assert_eq!(t4.len(), 3);
        assert_eq!(b4.len(), 1);

        let ten: Vec<_> = (0..10).map(make_chip).collect();
        let (t10, b10) = partition_style_gallery_rows(&ten);
        assert_eq!(t10.len(), 3);
        assert_eq!(b10.len(), 3);
        assert_eq!(t10.len() + b10.len(), MAX_RIBBON_STYLE_CHIPS);

        for icon_only in [
            "edit.paste",
            "edit.formatPainter",
            "comment.prev",
            "comment.next",
            "review.prev_change",
            "review.next_change",
            "headerFooter.prevSection",
            "headerFooter.nextSection",
        ] {
            assert!(!should_show_button_label(icon_only, false));
            assert!(!should_show_button_label(icon_only, true));
        }
        assert!(should_show_button_label("insert.hyperlink", false));
        assert!(!should_show_button_label("insert.hyperlink", true));
    }

    #[test]
    fn master_subdoc_menu_entry_formats_resolved_path() {
        use std::path::Path;

        use rocx_store::MasterSubDocEntry;

        let master_path = if cfg!(windows) {
            Path::new(r"C:\Books\Thesis\master.docx")
        } else {
            Path::new("/books/thesis/master.docx")
        };
        let expected_nested_dir = if cfg!(windows) {
            r"C:\Books\Thesis\chapters".to_owned()
        } else {
            "/books/thesis/chapters".to_owned()
        };

        let rel_entry = MasterSubDocEntry {
            rel_id: "rId1".to_owned(),
            target_path: "chapters/ch1.docx".to_owned(),
            node_id: NodeId(10),
            order: 0,
        };
        assert_eq!(
            super::format_master_subdoc_menu_entry(&rel_entry, Some(master_path)),
            ("ch1.docx".to_owned(), expected_nested_dir)
        );

        // Without saved master_source, relative directory stays visible.
        assert_eq!(
            super::format_master_subdoc_menu_entry(&rel_entry, None),
            ("ch1.docx".to_owned(), "chapters".to_owned())
        );

        // Bare filename without directory yields empty line 2.
        let bare_entry = MasterSubDocEntry {
            rel_id: "rId2".to_owned(),
            target_path: "ch2.docx".to_owned(),
            node_id: NodeId(11),
            order: 1,
        };
        assert_eq!(
            super::format_master_subdoc_menu_entry(&bare_entry, None),
            ("ch2.docx".to_owned(), String::new())
        );

        // Scrollable threshold (> 8 items) enables 280px cap and 16px right gutter.
        assert_eq!(super::master_subdoc_menu_scroll_params(8), (None, 0.0));
        assert_eq!(
            super::master_subdoc_menu_scroll_params(9),
            (Some(280.0), 16.0)
        );
    }
}
