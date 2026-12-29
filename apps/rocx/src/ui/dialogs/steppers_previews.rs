#![forbid(unsafe_code)]

//! Unit-aware numeric stepper controls and live formatting preview cards for dialogs.

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Bounds, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement as _,
    Modifiers, ParentElement as _, PathBuilder, Pixels, ScrollDelta, ScrollEvent, SharedString,
    Styled as _, WeakEntity, canvas, div, fill, point, px, rgb, size,
};
use rocx_contracts::{DropCapMode, LineNumberRestart};
use rocx_i18n::Catalog;
use rocx_layout::NumberFormat;
use rocx_store::TableStyleRegion;

use crate::measurement::{
    LengthUnit, MeasurementError, MeasurementSystem, StepModifier, eval_angle_deg, eval_length_pt,
    eval_percent, eval_scalar, format_angle_deg, format_length, format_num_trim, format_percent,
};
use crate::ui::AppWorkspaceView;
use crate::ui::slot_widgets::lucide_15_icon;
use crate::ui::theme::DocumentSurfaceTokens;

use super::DialogHost;
use super::formatting_dialogs::{
    BordersShadingDialogState, DropCapDialogState, FontDialogState, ImageDimensionUnit,
    LineNumbersDialogState, MultilevelListDialogState, PageBordersDialogState,
    PageSetupDialogState, ParagraphDialogState, SpecialIndentKind,
};
use super::style_dialogs::{ModifyStyleDialogState, NewStyleDialogState, TableStyleDialogState};

const INTEGER_EPSILON: f64 = 1e-9;

/// Semantic numeric value kind used by [`step_numeric_field`] and `render_numeric_stepper`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StepperValueKind {
    /// Linear length expressed in canonical points and formatted in `system.default_length_unit()`.
    LengthPt {
        step_pt: f64,
        min_pt: f64,
        max_pt: f64,
    },
    /// Linear length always formatted in an explicit [`LengthUnit`] (e.g. `pt` or active image unit).
    LengthInUnit {
        unit: LengthUnit,
        step_pt: f64,
        min_pt: f64,
        max_pt: f64,
    },
    /// Font size in points (`1 pt ..= 1638 pt`), stepped in `1 pt` increments.
    FontSizePt,
    /// Percentage value formatted with `%` suffix.
    Percent { step: f64, min: f64, max: f64 },
    /// Integer count value (`min ..= max`).
    Integer { step: i32, min: i32, max: i32 },
    /// Dimensionless floating-point multiplier (e.g. line spacing multiple).
    Scalar { step: f64, min: f64, max: f64 },
    /// Rotation angle in degrees (`-360° ..= 360°`), stepped in `1°` increments.
    AngleDeg,
}

mod step;
#[cfg(test)]
pub(crate) use self::step::apply_step_to_dialog_host;
pub(crate) use self::step::stepper_button_tooltips;
pub use self::step::{default_length_step_pt, image_unit_step_pt, step_numeric_field};
use self::step::{dispatch_stepper_click, read_host_numeric_text};

mod preview;
#[cfg(test)]
pub(crate) use self::preview::compute_font_decorations;
pub use self::preview::{
    build_borders_preview_spec, build_font_preview_spec, build_page_borders_preview_spec,
    build_page_setup_preview_spec, build_paragraph_preview_spec, build_style_preview_spec,
    mouse_scroll_step_kind, render_font_live_preview, scroll_direction_from_delta,
    step_modifier_from_gpui,
};
use self::preview::{eval_pt_clamped, parse_rgb_u24, preview_card_shell};
pub(crate) use self::preview::{render_numeric_stepper, wrap_numeric_input_with_scroll};

mod drop_cap_live_preview;
use self::drop_cap_live_preview::clean_preview_hex;
pub use self::drop_cap_live_preview::{
    build_drop_cap_preview_spec, build_line_numbers_preview_spec,
    build_multilevel_list_preview_spec, render_borders_live_preview,
    render_borders_live_preview_from_spec, render_drop_cap_live_preview,
    render_line_numbers_live_preview, render_multilevel_list_live_preview,
    render_page_borders_live_preview, render_page_setup_live_preview,
    render_paragraph_live_preview, render_style_live_preview,
};
#[cfg(test)]
pub(crate) use self::drop_cap_live_preview::{
    page_setup_preview_summary, style_preview_sample_text,
};

mod overlay;

pub use self::overlay::{build_table_style_preview_spec, render_table_style_live_preview};

/// Configuration for rendering a localized unit-aware [`render_numeric_stepper`].
pub(crate) struct NumericStepperConfig<'a> {
    pub key: &'static str,
    pub kind: StepperValueKind,
    pub system: MeasurementSystem,
    pub width_px: f32,
    pub cat: &'a Catalog,
}

/// Pure descriptor model for [`render_font_live_preview`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FontPreviewSpec {
    pub family: String,
    pub size_pt: f64,
    pub preview_px: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline_style: String,
    pub has_underline: bool,
    pub strike: bool,
    pub double_strike: bool,
    pub all_caps: bool,
    pub small_caps: bool,
    pub subscript: bool,
    pub superscript: bool,
    pub baseline_shift_px: f32,
    pub letter_spacing_pt: f64,
    pub color_rgb: Option<u32>,
    pub highlight_rgb: Option<u32>,
    pub sample_text: String,
    pub clear_formatting: bool,
}

/// Pure descriptor model for [`render_paragraph_live_preview`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParagraphPreviewSpec {
    pub alignment: String,
    pub left_indent_px: f32,
    pub right_indent_px: f32,
    pub first_line_offset_px: f32,
    pub subsequent_line_offset_px: f32,
    pub space_before_px: f32,
    pub space_after_px: f32,
    pub line_gap_px: f32,
    pub line_widths_pct: [f32; 3],
}

/// Pure descriptor model for [`render_page_setup_live_preview`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PageSetupPreviewSpec {
    pub is_landscape: bool,
    pub mirror_margins: bool,
    pub sheet_count: usize,
    pub sheet_width_px: f32,
    pub sheet_height_px: f32,
    pub margin_top_px: f32,
    pub margin_bottom_px: f32,
    pub margin_left_px: f32,
    pub margin_right_px: f32,
    pub gutter_px: f32,
    pub rtl_gutter: bool,
    pub vertical_align: String,
    pub column_count: usize,
    pub actual_column_count: usize,
    pub column_gap_px: f32,
    pub column_separator: bool,
}

/// Pure descriptor model for [`render_borders_live_preview`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BordersPreviewSpec {
    pub top: bool,
    pub bottom: bool,
    pub left: bool,
    pub right: bool,
    pub border_style: String,
    pub width_eighths_pt: u32,
    pub stroke_px: f32,
    pub is_double: bool,
    pub is_dashed: bool,
    pub is_dotted: bool,
    pub border_color_rgb: Option<u32>,
    pub shading_fill_rgb: Option<u32>,
}

/// Shared parameter struct for [`render_style_live_preview`] and [`build_style_preview_spec`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StylePreviewInput<'a> {
    pub font_family: &'a str,
    pub font_size_pt: &'a str,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub caps: bool,
    pub color_hex: &'a str,
    pub shading_hex: &'a str,
    pub has_border: bool,
    pub alignment: &'a str,
    pub space_before_pt: &'a str,
    pub space_after_pt: &'a str,
    pub redacted: bool,
    pub summary: Option<&'a str>,
}

impl<'a> StylePreviewInput<'a> {
    /// Borrows preview inputs from [`NewStyleDialogState`].
    #[must_use]
    pub fn from_new_style(st: &'a NewStyleDialogState) -> Self {
        let f = &st.format;
        Self {
            font_family: &st.font_family,
            font_size_pt: &st.font_size_pt,
            bold: st.bold,
            italic: st.italic,
            underline: f.font.underline != "none",
            strike: f.font.strike || f.font.double_strike,
            caps: f.font.caps,
            color_hex: &st.color_hex,
            shading_hex: &f.borders.shading_fill,
            has_border: f.borders.top.is_some()
                || f.borders.bottom.is_some()
                || f.borders.left.is_some()
                || f.borders.right.is_some()
                || f.borders.char_border.is_some(),
            alignment: &st.alignment,
            space_before_pt: &st.space_before_pt,
            space_after_pt: &st.space_after_pt,
            redacted: st.kind == rocx_store::StyleKind::Paragraph && st.redact,
            summary: None,
        }
    }

    /// Borrows preview inputs from [`ModifyStyleDialogState`].
    #[must_use]
    pub fn from_modify_style(st: &'a ModifyStyleDialogState) -> Self {
        let f = &st.format;
        Self {
            font_family: &st.font_family,
            font_size_pt: &st.font_size_pt,
            bold: st.bold,
            italic: st.italic,
            underline: f.font.underline != "none",
            strike: f.font.strike || f.font.double_strike,
            caps: f.font.caps,
            color_hex: &st.color_hex,
            shading_hex: &f.borders.shading_fill,
            has_border: f.borders.top.is_some()
                || f.borders.bottom.is_some()
                || f.borders.left.is_some()
                || f.borders.right.is_some()
                || f.borders.char_border.is_some(),
            alignment: &st.alignment,
            space_before_pt: &st.space_before_pt,
            space_after_pt: &st.space_after_pt,
            redacted: st.kind == rocx_store::StyleKind::Paragraph && st.redact,
            summary: None,
        }
    }
}

/// Pure descriptor model for [`render_style_live_preview`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StylePreviewSpec {
    pub font_family: String,
    pub size_pt: f64,
    pub preview_px: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub caps: bool,
    pub color_rgb: Option<u32>,
    pub shading_rgb: Option<u32>,
    pub has_border: bool,
    pub alignment: String,
    pub space_before_px: f32,
    pub space_after_px: f32,
    pub redacted: bool,
    pub summary_override: Option<String>,
}

/// Concrete pixel-space geometry for font underlines and strikethroughs over a sample box of
/// size `(width_px, height_px)`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FontDecorationGeometry {
    pub bars: Vec<(f32, f32, f32, f32)>,
    pub wave_points: Vec<(f32, f32)>,
}

/// Pure descriptor model for [`render_drop_cap_live_preview`].
#[derive(Debug, Clone, PartialEq)]
pub struct DropCapPreviewSpec {
    pub mode: DropCapMode,
    pub lines: usize,
    pub distance_pt: f64,
    pub gap_px: f32,
    pub font_family: String,
    pub cap_sample: String,
}

/// Pure descriptor model for [`render_line_numbers_live_preview`].
#[derive(Debug, Clone, PartialEq)]
pub struct LineNumbersPreviewSpec {
    pub enabled: bool,
    pub restart: LineNumberRestart,
    pub start_at: u32,
    pub count_by: u16,
    pub distance_pt: f64,
    pub gap_px: f32,
    pub suppress_paragraph: bool,
    pub lines: Vec<Option<u32>>,
}

/// Preview entry for a single level in [`MultilevelListPreviewSpec`].
#[derive(Debug, Clone, PartialEq)]
pub struct MultilevelListPreviewRow {
    pub ilvl: u8,
    pub marker: String,
    pub indent_px: f32,
    pub linked_style_id: Option<String>,
}

/// Pure preview specification for `ActiveDialog::MultilevelList`.
#[derive(Debug, Clone, PartialEq)]
pub struct MultilevelListPreviewSpec {
    pub active_level: u8,
    pub rows: Vec<MultilevelListPreviewRow>,
}

/// Resolved cell visual state in the 4x4 [`TableStylePreviewSpec`] preview matrix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableStylePreviewCellSpec {
    pub fill_hex: Option<String>,
    pub text_color_hex: Option<String>,
    pub bold: bool,
    pub italic: bool,
    pub border_style: String,
    pub border_color_hex: Option<String>,
    pub vertical_align: String,
}

impl Default for TableStylePreviewCellSpec {
    fn default() -> Self {
        Self {
            fill_hex: None,
            text_color_hex: None,
            bold: false,
            italic: false,
            border_style: "single".to_owned(),
            border_color_hex: None,
            vertical_align: "top".to_owned(),
        }
    }
}

/// Pure 4x4 matrix descriptor model for [`render_table_style_live_preview`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableStylePreviewSpec {
    pub style_id: String,
    pub table_fill_hex: Option<String>,
    pub cells: [[TableStylePreviewCellSpec; 4]; 4],
}

#[derive(Debug, Clone, Default)]
struct TableRegionOverlay {
    fill_hex: Option<String>,
    text_color_hex: Option<String>,
    bold: Option<bool>,
    italic: Option<bool>,
    border_style: Option<String>,
    border_color_hex: Option<String>,
    vertical_align: Option<String>,
}

#[cfg(test)]
mod tests;
