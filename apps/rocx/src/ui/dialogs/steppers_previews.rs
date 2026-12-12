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

/// Default linear step in typographic points for `system` (`0.25 cm` Metric, `0.1 in` Imperial).
#[must_use]
pub const fn default_length_step_pt(system: MeasurementSystem) -> f64 {
    match system {
        MeasurementSystem::Metric => LengthUnit::Cm.to_points(0.25),
        MeasurementSystem::Imperial => LengthUnit::In.to_points(0.1),
    }
}

/// Default dimension step in typographic points for [`ImageDimensionUnit`].
#[must_use]
pub const fn image_unit_step_pt(unit: ImageDimensionUnit) -> f64 {
    match unit {
        ImageDimensionUnit::Mm => LengthUnit::Mm.to_points(1.0),
        ImageDimensionUnit::Cm => LengthUnit::Cm.to_points(0.25),
        ImageDimensionUnit::Pt => 1.0,
        ImageDimensionUnit::Px => LengthUnit::Px.to_points(5.0),
        ImageDimensionUnit::In => LengthUnit::In.to_points(0.1),
    }
}

fn describe_measurement_error(err: MeasurementError) -> String {
    match err {
        MeasurementError::Empty => "numeric field is empty".to_owned(),
        MeasurementError::TooLong => "expression exceeds maximum length".to_owned(),
        MeasurementError::TooDeep => "expression exceeds nesting depth".to_owned(),
        MeasurementError::InvalidSyntax => "invalid numeric expression".to_owned(),
        MeasurementError::UnknownUnit => "unknown measurement unit".to_owned(),
        MeasurementError::InvalidDimensions => "incompatible unit dimensions".to_owned(),
        MeasurementError::DivisionByZero => "division by zero".to_owned(),
        MeasurementError::NotFinite => "result is not finite".to_owned(),
    }
}

fn step_float_clamped(
    cur: f64,
    delta_steps: i32,
    step: f64,
    min: f64,
    max: f64,
) -> Result<f64, String> {
    if !cur.is_finite() || !step.is_finite() || !min.is_finite() || !max.is_finite() || min > max {
        return Err("invalid numeric stepper bounds".to_owned());
    }
    let delta = f64::from(delta_steps) * step;
    let raw_next = if delta.is_infinite() {
        if delta.is_sign_positive() { max } else { min }
    } else {
        cur + delta
    };
    if raw_next.is_nan() {
        return Err("non-finite stepper result".to_owned());
    }
    Ok(raw_next.clamp(min, max))
}

fn step_length_field(
    raw: &str,
    unit: LengthUnit,
    step_pt: f64,
    min_pt: f64,
    max_pt: f64,
    delta_steps: i32,
) -> Result<String, String> {
    let cur_pt = eval_length_pt(raw, unit).map_err(describe_measurement_error)?;
    let next_pt = step_float_clamped(cur_pt, delta_steps, step_pt, min_pt, max_pt)?;
    Ok(format_length(next_pt, unit))
}

fn step_float_field(
    parsed: Result<f64, MeasurementError>,
    step: f64,
    min: f64,
    max: f64,
    delta_steps: i32,
    format_fn: fn(f64) -> String,
) -> Result<String, String> {
    let cur = parsed.map_err(describe_measurement_error)?;
    let next = step_float_clamped(cur, delta_steps, step, min, max)?;
    Ok(format_fn(next))
}

fn step_integer_field(
    raw: &str,
    step: i32,
    min: i32,
    max: i32,
    delta_steps: i32,
) -> Result<String, String> {
    if min > max {
        return Err("invalid integer stepper bounds".to_owned());
    }
    let val = eval_scalar(raw).map_err(describe_measurement_error)?;
    let rounded = val.round();
    if !val.is_finite()
        || (val - rounded).abs() > INTEGER_EPSILON
        || rounded < f64::from(i32::MIN)
        || rounded > f64::from(i32::MAX)
    {
        return Err("expected an integer value".to_owned());
    }
    let cur = rounded as i64;
    let delta = i64::from(delta_steps).saturating_mul(i64::from(step));
    let next = cur
        .saturating_add(delta)
        .clamp(i64::from(min), i64::from(max));
    Ok(next.to_string())
}

/// Pure stepping math evaluating expressions (e.g. `"1 cm + 5 mm"`), applying `delta_steps`,
/// clamping to bounds, and formatting cleanly in the active unit system.
pub fn step_numeric_field(
    raw: &str,
    kind: StepperValueKind,
    delta_steps: i32,
    system: MeasurementSystem,
) -> Result<String, String> {
    match kind {
        StepperValueKind::LengthPt {
            step_pt,
            min_pt,
            max_pt,
        } => step_length_field(
            raw,
            system.default_length_unit(),
            step_pt,
            min_pt,
            max_pt,
            delta_steps,
        ),
        StepperValueKind::LengthInUnit {
            unit,
            step_pt,
            min_pt,
            max_pt,
        } => step_length_field(raw, unit, step_pt, min_pt, max_pt, delta_steps),
        StepperValueKind::FontSizePt => {
            step_length_field(raw, LengthUnit::Pt, 1.0, 1.0, 1638.0, delta_steps)
        }
        StepperValueKind::Percent { step, min, max } => step_float_field(
            eval_percent(raw),
            step,
            min,
            max,
            delta_steps,
            format_percent,
        ),
        StepperValueKind::Integer { step, min, max } => {
            step_integer_field(raw, step, min, max, delta_steps)
        }
        StepperValueKind::Scalar { step, min, max } => step_float_field(
            eval_scalar(raw),
            step,
            min,
            max,
            delta_steps,
            format_num_trim,
        ),
        StepperValueKind::AngleDeg => step_float_field(
            eval_angle_deg(raw),
            1.0,
            -360.0,
            360.0,
            delta_steps,
            format_angle_deg,
        ),
    }
}

fn read_host_numeric_text(host: &DialogHost, key: &str) -> Option<String> {
    let val = match key {
        "font.size" => &host.font.size_pt_text,
        "font.letter_spacing" => &host.font.letter_spacing_text,
        "font.position" => &host.font.position_text,
        "font.char_scale" => &host.font.char_scale_pct_text,
        "font.kerning_min" => &host.font.kerning_min_pt_text,
        "para.left" => &host.paragraph.left_indent_pt_text,
        "para.right" => &host.paragraph.right_indent_pt_text,
        "para.special" => &host.paragraph.special_by_pt_text,
        "para.before" => &host.paragraph.space_before_pt_text,
        "para.after" => &host.paragraph.space_after_pt_text,
        "para.line" => &host.paragraph.line_value_text,
        "para.font_size" => &host.paragraph.font.size_pt_text,
        "para.font_ls" => &host.paragraph.font.letter_spacing_text,
        "para.font_pos" => &host.paragraph.font.position_text,
        "para.bdr_width" => {
            return Some(format_length(
                f64::from(host.paragraph.borders.width_eighths_pt) / 8.0,
                LengthUnit::Pt,
            ));
        }
        "para.tab_pos" => &host.paragraph.tabs.position_pt_text,
        "para.tab_default" => &host.paragraph.default_tab_stop_text,
        "para.pad_top" => &host.paragraph.pad_top_pt_text,
        "para.pad_bottom" => &host.paragraph.pad_bottom_pt_text,
        "para.pad_left" => &host.paragraph.pad_left_pt_text,
        "para.pad_right" => &host.paragraph.pad_right_pt_text,
        "tabs.pos" => &host.tabs.position_pt_text,
        "borders.width" => {
            return Some(format_length(
                f64::from(host.borders.width_eighths_pt) / 8.0,
                LengthUnit::Pt,
            ));
        }
        "page_borders.width" => {
            return Some(format_length(
                f64::from(host.page_borders.width_eighths_pt) / 8.0,
                LengthUnit::Pt,
            ));
        }
        "page_borders.space" => &host.page_borders.space_pt_text,
        "page.width" => &host.page_setup.width_in_text,
        "page.height" => &host.page_setup.height_in_text,
        "page.m_top" => &host.page_setup.margin_top_in_text,
        "page.m_bottom" => &host.page_setup.margin_bottom_in_text,
        "page.m_left" => &host.page_setup.margin_left_in_text,
        "page.m_right" => &host.page_setup.margin_right_in_text,
        "page.gutter" => &host.page_setup.gutter_text,
        "page.cols_count" => &host.page_setup.columns_count_text,
        "page.cols_space" => &host.page_setup.columns_space_text,
        "table.width" => &host.table_props.table_width_pt_text,
        "table.indent" => &host.table_props.table_indent_pt_text,
        "table.cell_spacing" => &host.table_props.cell_spacing_text,
        "table.def_mar_top" => &host.table_props.def_mar_top_text,
        "table.def_mar_left" => &host.table_props.def_mar_left_text,
        "table.def_mar_bottom" => &host.table_props.def_mar_bottom_text,
        "table.def_mar_right" => &host.table_props.def_mar_right_text,
        "table.row_height" => &host.table_props.row_height_text,
        "table.col_width" => &host.table_props.col_width_text,
        "table.cell_width" => &host.table_props.cell_width_text,
        "table.cell_mar_top" => &host.table_props.cell_mar_top_text,
        "table.cell_mar_left" => &host.table_props.cell_mar_left_text,
        "table.cell_mar_bottom" => &host.table_props.cell_mar_bottom_text,
        "table.cell_mar_right" => &host.table_props.cell_mar_right_text,
        "table.pos_x" => &host.table_props.pos_x_text,
        "table.pos_y" => &host.table_props.pos_y_text,
        "table.pos_top" => &host.table_props.pos_dist_top_text,
        "table.pos_left" => &host.table_props.pos_dist_left_text,
        "table.pos_bottom" => &host.table_props.pos_dist_bottom_text,
        "table.pos_right" => &host.table_props.pos_dist_right_text,
        "table.insert_cols" => &host.insert_table.cols_text,
        "table.insert_rows" => &host.insert_table.rows_text,
        "table.insert_width" => &host.insert_table.width_pt_text,
        "table.split_cols" => &host.split_cell.cols_text,
        "table.split_rows" => &host.split_cell.rows_text,
        "dropcap.lines" => &host.drop_cap.lines_text,
        "dropcap.chars" => &host.drop_cap.char_count_text,
        "dropcap.distance" => &host.drop_cap.distance_pt_text,
        "ln.start" => &host.line_numbers.start_at_text,
        "ln.count_by" => &host.line_numbers.count_by_text,
        "ln.distance" => &host.line_numbers.from_text_pt_text,
        "ml.start" => &host.multilevel_list.start_at_text,
        "ml.left" => &host.multilevel_list.left_indent_pt_text,
        "ml.hanging" => &host.multilevel_list.hanging_indent_pt_text,
        "image.width" => &host.image.width_pt_text,
        "image.height" => &host.image.height_pt_text,
        "image.rot" => &host.image.rotation_deg_text,
        "image.crop_l" => &host.image.crop_left_pct_text,
        "image.crop_t" => &host.image.crop_top_pct_text,
        "image.crop_r" => &host.image.crop_right_pct_text,
        "image.crop_b" => &host.image.crop_bottom_pct_text,
        "compress.quality" => &host.compress_image.jpeg_quality_text,
        "compress.custom_ppi" => &host.compress_image.custom_ppi_text,
        "shape.stroke_width" => &host.shape_properties.stroke_width_pt_text,
        "shape.margin_l" => &host.shape_properties.margin_left_pt_text,
        "shape.margin_t" => &host.shape_properties.margin_top_pt_text,
        "shape.margin_r" => &host.shape_properties.margin_right_pt_text,
        "shape.margin_b" => &host.shape_properties.margin_bottom_pt_text,
        "barcode.width" => &host.barcode.width_pt_text,
        "barcode.height" => &host.barcode.height_pt_text,
        "style.new_size" => &host.new_style.font_size_pt,
        "style.new_before" => &host.new_style.space_before_pt,
        "style.new_after" => &host.new_style.space_after_pt,
        "style.mod_size" => &host.modify_style.font_size_pt,
        "style.mod_before" => &host.modify_style.space_before_pt,
        "style.mod_after" => &host.modify_style.space_after_pt,
        "tstyle.row_band" => &host.table_style.row_band_size_text,
        "tstyle.col_band" => &host.table_style.col_band_size_text,
        "settings.ui_scale" => &host.settings.ui_scale_pct_text,
        "settings.grid_spacing" => &host.settings.grid_spacing_pt_text,
        "settings.baseline_step" => &host.settings.baseline_step_pt_text,
        "settings.lt_timeout" => &host.settings.languagetool_timeout_ms_text,
        "hyph.zone" => &host.hyphenation.zone_pt_text,
        "hyph.consecutive" => &host.hyphenation.consecutive_limit_text,
        "hyph.min_word" => &host.hyphenation.min_word_length_text,
        "hyph.min_leading" => &host.hyphenation.min_leading_chars_text,
        "hyph.min_trailing" => &host.hyphenation.min_trailing_chars_text,
        "hyph.ws_min" => &host.hyphenation.word_spacing_min_text,
        "hyph.ws_desired" => &host.hyphenation.word_spacing_desired_text,
        "hyph.ws_max" => &host.hyphenation.word_spacing_max_text,
        "find.fmt_size" => {
            return Some(if host.find_replace.find_font_size_text.trim().is_empty() {
                "11 pt".to_owned()
            } else {
                host.find_replace.find_font_size_text.clone()
            });
        }
        "find.rep_size" => {
            return Some(
                if host.find_replace.replace_font_size_text.trim().is_empty() {
                    "11 pt".to_owned()
                } else {
                    host.find_replace.replace_font_size_text.clone()
                },
            );
        }
        "index.columns" => &host.insert_index.columns_text,
        "print.copies" => &host.print.copies_text,
        "table.convert_cols" => &host.convert_text_table.column_count_text,
        "watermark.pic_scale" => {
            return Some(
                if host
                    .watermark
                    .picture_scale_pct
                    .trim()
                    .eq_ignore_ascii_case("auto")
                    || host.watermark.picture_scale_pct.trim().is_empty()
                {
                    "100%".to_owned()
                } else {
                    host.watermark.picture_scale_pct.clone()
                },
            );
        }
        "redact.rect_page" => &host.redaction.rect_page,
        "redact.rect_x" => &host.redaction.rect_x_pt,
        "redact.rect_y" => &host.redaction.rect_y_pt,
        "redact.rect_w" => &host.redaction.rect_width_pt,
        "redact.rect_h" => &host.redaction.rect_height_pt,
        "goto.value" => &host.go_to.input_text,
        "docprops.first_page_number" => {
            if host
                .document_properties
                .first_page_number_text
                .trim()
                .is_empty()
            {
                return Some("0".to_owned());
            }
            &host.document_properties.first_page_number_text
        }
        _ => return None,
    };
    Some(val.clone())
}

fn write_host_numeric_text(
    host: &mut DialogHost,
    key: &str,
    next: String,
) -> Option<(&'static str, String)> {
    match key {
        "font.size" => host.font.size_pt_text = next,
        "font.letter_spacing" => host.font.letter_spacing_text = next,
        "font.position" => host.font.position_text = next,
        "font.char_scale" => host.font.char_scale_pct_text = next,
        "font.kerning_min" => host.font.kerning_min_pt_text = next,
        "para.left" => host.paragraph.left_indent_pt_text = next,
        "para.right" => host.paragraph.right_indent_pt_text = next,
        "para.special" => host.paragraph.special_by_pt_text = next,
        "para.before" => host.paragraph.space_before_pt_text = next,
        "para.after" => host.paragraph.space_after_pt_text = next,
        "para.line" => host.paragraph.line_value_text = next,
        "para.font_size" => {
            host.paragraph.font.size_pt_text = next;
            host.paragraph.font_dirty = true;
        }
        "para.font_ls" => {
            host.paragraph.font.letter_spacing_text = next;
            host.paragraph.font_dirty = true;
        }
        "para.font_pos" => {
            host.paragraph.font.position_text = next;
            host.paragraph.font_dirty = true;
        }
        "para.bdr_width" => {
            if let Ok(pt) = eval_length_pt(&next, LengthUnit::Pt) {
                host.paragraph.borders.width_eighths_pt =
                    (pt * 8.0).round().clamp(1.0, 255.0) as u32;
                host.paragraph.borders_dirty = true;
            }
        }
        "para.tab_pos" => host.paragraph.tabs.position_pt_text = next,
        "para.tab_default" => {
            host.paragraph.default_tab_stop_text = next;
            host.paragraph.default_tab_stop_dirty = true;
        }
        "para.pad_top" => {
            host.paragraph.pad_top_pt_text = next;
            host.paragraph.paddings_dirty = true;
        }
        "para.pad_bottom" => {
            host.paragraph.pad_bottom_pt_text = next;
            host.paragraph.paddings_dirty = true;
        }
        "para.pad_left" => {
            host.paragraph.pad_left_pt_text = next;
            host.paragraph.paddings_dirty = true;
        }
        "para.pad_right" => {
            host.paragraph.pad_right_pt_text = next;
            host.paragraph.paddings_dirty = true;
        }
        "tabs.pos" => host.tabs.position_pt_text = next,
        "borders.width" => {
            if let Ok(pt) = eval_length_pt(&next, LengthUnit::Pt) {
                host.borders.width_eighths_pt = (pt * 8.0).round().clamp(1.0, 255.0) as u32;
            }
        }
        "page_borders.width" => {
            if let Ok(pt) = eval_length_pt(&next, LengthUnit::Pt) {
                host.page_borders.width_eighths_pt = (pt * 8.0).round().clamp(1.0, 255.0) as u32;
            }
        }
        "page_borders.space" => host.page_borders.space_pt_text = next,
        "page.width" => {
            host.page_setup.width_in_text = next;
            host.page_setup.preset = "custom".to_owned();
        }
        "page.height" => {
            host.page_setup.height_in_text = next;
            host.page_setup.preset = "custom".to_owned();
        }
        "page.m_top" => host.page_setup.margin_top_in_text = next,
        "page.m_bottom" => host.page_setup.margin_bottom_in_text = next,
        "page.m_left" => host.page_setup.margin_left_in_text = next,
        "page.m_right" => host.page_setup.margin_right_in_text = next,
        "page.gutter" => host.page_setup.gutter_text = next,
        "page.cols_count" => host.page_setup.columns_count_text = next,
        "page.cols_space" => host.page_setup.columns_space_text = next,
        "table.width" => {
            host.table_props.table_width_pt_text = next;
            host.table_props.advanced_table_dirty = true;
        }
        "table.indent" => {
            host.table_props.table_indent_pt_text = next;
            host.table_props.advanced_table_dirty = true;
        }
        "table.cell_spacing" => {
            host.table_props.cell_spacing_text = next;
            host.table_props.advanced_table_dirty = true;
        }
        "table.def_mar_top" => {
            host.table_props.def_mar_top_text = next;
            host.table_props.advanced_table_dirty = true;
        }
        "table.def_mar_left" => {
            host.table_props.def_mar_left_text = next;
            host.table_props.advanced_table_dirty = true;
        }
        "table.def_mar_bottom" => {
            host.table_props.def_mar_bottom_text = next;
            host.table_props.advanced_table_dirty = true;
        }
        "table.def_mar_right" => {
            host.table_props.def_mar_right_text = next;
            host.table_props.advanced_table_dirty = true;
        }
        "table.row_height" => {
            host.table_props.row_height_text = next;
            host.table_props.row_dirty = true;
        }
        "table.col_width" => {
            host.table_props.col_width_text = next;
            host.table_props.col_dirty = true;
        }
        "table.cell_width" => {
            host.table_props.cell_width_text = next;
            host.table_props.cell_dirty = true;
        }
        "table.cell_mar_top" => {
            host.table_props.cell_mar_top_text = next;
            host.table_props.cell_dirty = true;
        }
        "table.cell_mar_left" => {
            host.table_props.cell_mar_left_text = next;
            host.table_props.cell_dirty = true;
        }
        "table.cell_mar_bottom" => {
            host.table_props.cell_mar_bottom_text = next;
            host.table_props.cell_dirty = true;
        }
        "table.cell_mar_right" => {
            host.table_props.cell_mar_right_text = next;
            host.table_props.cell_dirty = true;
        }
        "table.pos_x" => {
            host.table_props.pos_x_text = next;
            host.table_props.advanced_table_dirty = true;
        }
        "table.pos_y" => {
            host.table_props.pos_y_text = next;
            host.table_props.advanced_table_dirty = true;
        }
        "table.pos_top" => {
            host.table_props.pos_dist_top_text = next;
            host.table_props.advanced_table_dirty = true;
        }
        "table.pos_left" => {
            host.table_props.pos_dist_left_text = next;
            host.table_props.advanced_table_dirty = true;
        }
        "table.pos_bottom" => {
            host.table_props.pos_dist_bottom_text = next;
            host.table_props.advanced_table_dirty = true;
        }
        "table.pos_right" => {
            host.table_props.pos_dist_right_text = next;
            host.table_props.advanced_table_dirty = true;
        }
        "table.insert_cols" => host.insert_table.cols_text = next,
        "table.insert_rows" => host.insert_table.rows_text = next,
        "table.insert_width" => host.insert_table.width_pt_text = next,
        "table.split_cols" => host.split_cell.cols_text = next,
        "table.split_rows" => host.split_cell.rows_text = next,
        "dropcap.lines" => host.drop_cap.lines_text = next,
        "dropcap.chars" => host.drop_cap.char_count_text = next,
        "dropcap.distance" => host.drop_cap.distance_pt_text = next,
        "ln.start" => host.line_numbers.start_at_text = next,
        "ln.count_by" => host.line_numbers.count_by_text = next,
        "ln.distance" => host.line_numbers.from_text_pt_text = next,
        "ml.start" => {
            host.multilevel_list.start_at_text = next;
            host.multilevel_list.flush_active_level_inputs();
        }
        "ml.left" => {
            host.multilevel_list.left_indent_pt_text = next;
            host.multilevel_list.flush_active_level_inputs();
        }
        "ml.hanging" => {
            host.multilevel_list.hanging_indent_pt_text = next;
            host.multilevel_list.flush_active_level_inputs();
        }
        "image.width" => {
            if let Some(paired_h) = host.image.on_width_text_changed(next) {
                return Some(("image.height", paired_h));
            }
        }
        "image.height" => {
            if let Some(paired_w) = host.image.on_height_text_changed(next) {
                return Some(("image.width", paired_w));
            }
        }
        "image.rot" => host.image.rotation_deg_text = next,
        "image.crop_l" => host.image.crop_left_pct_text = next,
        "image.crop_t" => host.image.crop_top_pct_text = next,
        "image.crop_r" => host.image.crop_right_pct_text = next,
        "image.crop_b" => host.image.crop_bottom_pct_text = next,
        "compress.quality" => {
            host.compress_image.jpeg_quality_text = next;
            host.compress_image.validation_error = None;
        }
        "compress.custom_ppi" => {
            host.compress_image.custom_ppi_text = next;
            host.compress_image.validation_error = None;
        }
        "shape.stroke_width" => {
            host.shape_properties.stroke_width_pt_text = next;
            host.shape_properties.validation_error = None;
        }
        "shape.margin_l" => {
            host.shape_properties.margin_left_pt_text = next;
            host.shape_properties.validation_error = None;
        }
        "shape.margin_t" => {
            host.shape_properties.margin_top_pt_text = next;
            host.shape_properties.validation_error = None;
        }
        "shape.margin_r" => {
            host.shape_properties.margin_right_pt_text = next;
            host.shape_properties.validation_error = None;
        }
        "shape.margin_b" => {
            host.shape_properties.margin_bottom_pt_text = next;
            host.shape_properties.validation_error = None;
        }
        "barcode.width" => {
            host.barcode.width_pt_text = next;
            host.barcode.validation_error = None;
        }
        "barcode.height" => {
            host.barcode.height_pt_text = next;
            host.barcode.validation_error = None;
        }
        "style.new_size" => host.new_style.font_size_pt = next,
        "style.new_before" => host.new_style.space_before_pt = next,
        "style.new_after" => host.new_style.space_after_pt = next,
        "style.mod_size" => host.modify_style.font_size_pt = next,
        "style.mod_before" => host.modify_style.space_before_pt = next,
        "style.mod_after" => host.modify_style.space_after_pt = next,
        "tstyle.row_band" => host.table_style.row_band_size_text = next,
        "tstyle.col_band" => host.table_style.col_band_size_text = next,
        "settings.ui_scale" => host.settings.ui_scale_pct_text = next,
        "settings.grid_spacing" => host.settings.grid_spacing_pt_text = next,
        "settings.baseline_step" => host.settings.baseline_step_pt_text = next,
        "settings.lt_timeout" => {
            host.settings.languagetool_timeout_ms_text = next;
            host.settings.validation_error = None;
        }
        "hyph.zone" => {
            host.hyphenation.zone_pt_text = next;
            host.hyphenation.validation_error = None;
        }
        "hyph.consecutive" => {
            host.hyphenation.consecutive_limit_text = next;
            host.hyphenation.validation_error = None;
        }
        "hyph.min_word" => {
            host.hyphenation.min_word_length_text = next;
            host.hyphenation.validation_error = None;
        }
        "hyph.min_leading" => {
            host.hyphenation.min_leading_chars_text = next;
            host.hyphenation.validation_error = None;
        }
        "hyph.min_trailing" => {
            host.hyphenation.min_trailing_chars_text = next;
            host.hyphenation.validation_error = None;
        }
        "hyph.ws_min" => {
            host.hyphenation.word_spacing_min_text = next;
            host.hyphenation.validation_error = None;
        }
        "hyph.ws_desired" => {
            host.hyphenation.word_spacing_desired_text = next;
            host.hyphenation.validation_error = None;
        }
        "hyph.ws_max" => {
            host.hyphenation.word_spacing_max_text = next;
            host.hyphenation.validation_error = None;
        }
        "find.fmt_size" => host.find_replace.set_find_font_size_text(next),
        "find.rep_size" => host.find_replace.set_replace_font_size_text(next),
        "index.columns" => {
            host.insert_index.columns_text = next;
            host.insert_index.validation_error = None;
            host.insert_index.recompute_preview();
        }
        "print.copies" => {
            host.print.copies_text = next;
            host.print.validation_error = None;
        }
        "table.convert_cols" => {
            host.convert_text_table.column_count_text = next;
            host.convert_text_table.validation_error = None;
            host.convert_text_table.recompute_preview();
        }
        "watermark.pic_scale" => host.watermark.picture_scale_pct = next,
        "redact.rect_page" => {
            host.redaction.rect_page = next;
            host.redaction.validation_error = None;
        }
        "redact.rect_x" => {
            host.redaction.rect_x_pt = next;
            host.redaction.validation_error = None;
        }
        "redact.rect_y" => {
            host.redaction.rect_y_pt = next;
            host.redaction.validation_error = None;
        }
        "redact.rect_w" => {
            host.redaction.rect_width_pt = next;
            host.redaction.validation_error = None;
        }
        "redact.rect_h" => {
            host.redaction.rect_height_pt = next;
            host.redaction.validation_error = None;
        }
        "goto.value" => {
            host.go_to_last_values
                .insert(host.go_to.target_kind, next.clone());
            host.go_to.input_text = next;
            host.go_to.validation_error = None;
        }
        "docprops.first_page_number" => {
            host.document_properties.first_page_number_text = next;
            host.document_properties.validation_error = None;
        }
        _ => {}
    }
    None
}

/// Applies one stepper delta directly to `DialogHost` (for unit testing & GPUI click handlers).
pub(crate) fn apply_step_to_dialog_host(
    host: &mut DialogHost,
    key: &str,
    raw_override: Option<&str>,
    kind: StepperValueKind,
    delta_steps: i32,
    system: MeasurementSystem,
) -> Option<(String, Option<(&'static str, String)>)> {
    let raw = match raw_override {
        Some(val) if !val.trim().is_empty() => val.to_owned(),
        _ => read_host_numeric_text(host, key)?,
    };
    let next = step_numeric_field(&raw, kind, delta_steps, system).ok()?;
    let paired = write_host_numeric_text(host, key, next.clone());
    Some((next, paired))
}

fn dispatch_stepper_click(
    weak: &WeakEntity<AppWorkspaceView>,
    key: &'static str,
    kind: StepperValueKind,
    delta_steps: i32,
    system: MeasurementSystem,
    window: &mut gpui_kit::Window,
    app: &mut App,
) {
    let _ = weak.update(app, |view, cx| {
        let input_raw = view
            .dialog_host
            .inputs
            .get(key)
            .map(|ent| ent.read(cx).value().to_string());
        let Some((next, paired)) = apply_step_to_dialog_host(
            &mut view.dialog_host,
            key,
            input_raw.as_deref(),
            kind,
            delta_steps,
            system,
        ) else {
            return;
        };
        let is_image_dim = matches!(key, "image.width" | "image.height");
        if is_image_dim {
            view.dialog_host.syncing_image_dimensions = true;
        }
        view.dialog_host.set_input_text(key, &next, window, cx);
        if let Some((paired_key, paired_val)) = paired {
            view.dialog_host
                .set_input_text(paired_key, &paired_val, window, cx);
        }
        if is_image_dim {
            view.dialog_host.syncing_image_dimensions = false;
        }
        if matches!(key, "compress.quality" | "compress.custom_ppi") {
            view.dialog_host
                .compress_image
                .refresh_preview(&view.state.session);
        }
        if matches!(key, "barcode.width" | "barcode.height") {
            view.refresh_barcode_dialog_preview();
        }
        cx.notify();
    });
}

/// Configuration for rendering a localized unit-aware [`render_numeric_stepper`].
pub(crate) struct NumericStepperConfig<'a> {
    pub key: &'static str,
    pub kind: StepperValueKind,
    pub system: MeasurementSystem,
    pub width_px: f32,
    pub cat: &'a Catalog,
}

pub(crate) fn stepper_button_tooltips(cat: &Catalog) -> (String, String) {
    (
        cat.translate("dialogs.stepper.decrease"),
        cat.translate("dialogs.stepper.increase"),
    )
}

/// Maps GPUI keyboard modifiers into [`StepModifier`] (`Shift` = Coarse 10x, `Ctrl/Cmd` = Fine 0.1x).
#[must_use]
pub const fn step_modifier_from_gpui(mods: Modifiers) -> StepModifier {
    if mods.shift {
        StepModifier::Coarse
    } else if mods.control || mods.platform {
        StepModifier::Fine
    } else {
        StepModifier::Normal
    }
}

/// Extracts signed wheel step direction (`+1` scroll up / increment, `-1` scroll down / decrement, `0` none).
#[must_use]
pub fn scroll_direction_from_delta(delta: ScrollDelta) -> i32 {
    let dy = match delta {
        ScrollDelta::Lines(pt) => pt.y,
        ScrollDelta::Pixels(pt) => f32::from(pt.y),
    };
    if !dy.is_finite() || dy.abs() <= f32::EPSILON {
        0
    } else if dy > 0.0 {
        1
    } else {
        -1
    }
}

/// Computes unit-aware [`StepperValueKind`] for mouse-scroll stepping (`0.1 cm`, `1 mm`, `0.1 in`, `1 px`, `1 pt`)
/// scaled by `modifier`.
#[must_use]
pub fn mouse_scroll_step_kind(
    raw: &str,
    kind: StepperValueKind,
    system: MeasurementSystem,
    modifier: StepModifier,
) -> StepperValueKind {
    match kind {
        StepperValueKind::LengthPt { min_pt, max_pt, .. } => {
            let unit = LengthUnit::infer_from_text(raw, system.default_length_unit());
            StepperValueKind::LengthInUnit {
                unit,
                step_pt: unit.step_points(modifier),
                min_pt,
                max_pt,
            }
        }
        StepperValueKind::LengthInUnit {
            unit,
            min_pt,
            max_pt,
            ..
        } => {
            let active_unit = LengthUnit::infer_from_text(raw, unit);
            StepperValueKind::LengthInUnit {
                unit: active_unit,
                step_pt: active_unit.step_points(modifier),
                min_pt,
                max_pt,
            }
        }
        StepperValueKind::FontSizePt => StepperValueKind::LengthInUnit {
            unit: LengthUnit::Pt,
            step_pt: LengthUnit::Pt.step_points(modifier),
            min_pt: 1.0,
            max_pt: 1638.0,
        },
        StepperValueKind::Percent { step, min, max } => {
            let scaled = match modifier {
                StepModifier::Normal => step,
                StepModifier::Coarse => step * 10.0,
                StepModifier::Fine => (step * 0.1).max(0.1),
            };
            StepperValueKind::Percent {
                step: scaled,
                min,
                max,
            }
        }
        StepperValueKind::Integer { step, min, max } => {
            let scaled = match modifier {
                StepModifier::Normal => step,
                StepModifier::Coarse => step.saturating_mul(10),
                StepModifier::Fine => 1,
            };
            StepperValueKind::Integer {
                step: scaled,
                min,
                max,
            }
        }
        StepperValueKind::Scalar { step, min, max } => {
            let scaled = match modifier {
                StepModifier::Normal => step,
                StepModifier::Coarse => step * 10.0,
                StepModifier::Fine => (step * 0.1).max(0.01),
            };
            StepperValueKind::Scalar {
                step: scaled,
                min,
                max,
            }
        }
        StepperValueKind::AngleDeg => StepperValueKind::Scalar {
            step: match modifier {
                StepModifier::Normal => 1.0,
                StepModifier::Coarse => 10.0,
                StepModifier::Fine => 0.1,
            },
            min: -360.0,
            max: 360.0,
        },
    }
}

/// Renders a `[−] Input [+]` numeric stepper row wired to `DialogHost` and live dialog state,
/// supporting mouse-scroll increments with `Shift` (10x coarse) and `Ctrl` (0.1x fine) modifiers.
pub(crate) fn render_numeric_stepper(
    host: &DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cfg: NumericStepperConfig<'_>,
    cx: &App,
) -> AnyElement {
    let Some(entity) = host.inputs.get(cfg.key) else {
        return div().w(px(cfg.width_px)).h(px(32.0)).into_any_element();
    };
    let input_w = (cfg.width_px.max(132.0) - 56.0).max(68.0);
    let key = cfg.key;
    let kind = cfg.kind;
    let system = cfg.system;
    let w_dec = weak.clone();
    let w_inc = weak.clone();
    let w_scroll = weak;
    let dec_id = SharedString::from(format!("step-dec-{key}"));
    let inc_id = SharedString::from(format!("step-inc-{key}"));
    let scroll_id = SharedString::from(format!("step-scroll-{key}"));
    let (dec_tip, inc_tip) = stepper_button_tooltips(cfg.cat);

    h_flex()
        .id(scroll_id)
        .flex_row_dir(cx)
        .items_center()
        .gap_1()
        .on_scroll(move |ev: &ScrollEvent, window, app| {
            step_numeric_field_on_scroll(&w_scroll, key, kind, system, ev, window, app);
        })
        .child(
            Button::new(dec_id)
                .small()
                .h(gpui_kit::rems(2.0))
                .flex_shrink_0()
                .outline()
                .icon(lucide_15_icon(IconName::Minus))
                .tooltip(dec_tip)
                .on_click(move |_, window, app| {
                    dispatch_stepper_click(&w_dec, key, kind, -1, system, window, app);
                }),
        )
        .child(
            super::configure_dialog_single_line_input(
                Input::new(entity).small().w(px(input_w)),
                true,
            )
            .flex_shrink_0(),
        )
        .child(
            Button::new(inc_id)
                .small()
                .h(gpui_kit::rems(2.0))
                .flex_shrink_0()
                .outline()
                .icon(lucide_15_icon(IconName::Plus))
                .tooltip(inc_tip)
                .on_click(move |_, window, app| {
                    dispatch_stepper_click(&w_inc, key, kind, 1, system, window, app);
                }),
        )
        .into_any_element()
}

// --- Pure Live Preview Models & Helpers ---

fn step_numeric_field_on_scroll(
    weak: &WeakEntity<AppWorkspaceView>,
    key: &'static str,
    kind: StepperValueKind,
    system: MeasurementSystem,
    ev: &ScrollEvent,
    window: &mut gpui_kit::Window,
    app: &mut App,
) {
    let dir = scroll_direction_from_delta(ev.delta);
    if dir == 0 {
        return;
    }
    app.stop_propagation();
    window.prevent_default();
    let modifier = step_modifier_from_gpui(ev.modifiers);
    let raw = weak
        .upgrade()
        .map(|ent| {
            let view = ent.read(app);
            view.dialog_host
                .inputs
                .get(key)
                .map(|i| i.read(app).value().to_string())
                .filter(|s| key != "watermark.pic_scale" || !s.trim().eq_ignore_ascii_case("auto"))
                .or_else(|| read_host_numeric_text(&view.dialog_host, key))
                .unwrap_or_default()
        })
        .unwrap_or_default();
    let scroll_kind = mouse_scroll_step_kind(&raw, kind, system, modifier);
    dispatch_stepper_click(weak, key, scroll_kind, dir, system, window, app);
}

/// Renders a standalone numeric `Input` wrapped with mouse-scroll increment/decrement support
/// honoring unit-specific steps and `Shift` (10x) / `Ctrl` (0.1x) modifiers.
pub(crate) fn wrap_numeric_input_with_scroll(
    weak: WeakEntity<AppWorkspaceView>,
    host: &DialogHost,
    key: &'static str,
    width_px: Option<f32>,
    kind: StepperValueKind,
    system: MeasurementSystem,
) -> AnyElement {
    let input_el = match width_px {
        Some(w) => super::input_control(host, key, w),
        None => super::input_control_full_width(host, key),
    };
    let scroll_id = SharedString::from(format!("num-scroll-{key}"));
    div()
        .id(scroll_id)
        .when(width_px.is_none(), |d| d.w_full().min_w_0())
        .on_scroll(move |ev: &ScrollEvent, window, app| {
            step_numeric_field_on_scroll(&weak, key, kind, system, ev, window, app);
        })
        .child(input_el)
        .into_any_element()
}

fn parse_rgb_u24(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("auto")
        || trimmed.eq_ignore_ascii_case("clear")
    {
        return None;
    }
    let (r, g, b) = super::color_picker::parse_hex_rgb(trimmed)?;
    Some((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b))
}

fn eval_pt_clamped(raw: &str, unit: LengthUnit, min: f64, max: f64, fallback: f64) -> f64 {
    eval_length_pt(raw, unit)
        .ok()
        .filter(|v| v.is_finite())
        .map_or(fallback, |v| v.clamp(min, max))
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

/// Computes the pure [`FontPreviewSpec`] from live [`FontDialogState`].
#[must_use]
pub fn build_font_preview_spec(st: &FontDialogState, _cat: &Catalog) -> FontPreviewSpec {
    let family = {
        let t = st.family.trim();
        if t.is_empty() {
            "Calibri".to_owned()
        } else {
            t.to_owned()
        }
    };
    if st.clear_formatting {
        return FontPreviewSpec {
            family,
            size_pt: 11.0,
            preview_px: 12.0,
            underline_style: "none".to_owned(),
            sample_text: "AaBbCcYyZz 123".to_owned(),
            clear_formatting: true,
            ..FontPreviewSpec::default()
        };
    }
    let size_pt = eval_pt_clamped(&st.size_pt_text, LengthUnit::Pt, 1.0, 1638.0, 11.0);
    let preview_px = (size_pt as f32).clamp(9.0, 34.0);
    let letter_spacing_pt = eval_pt_clamped(
        &st.letter_spacing_text,
        LengthUnit::Pt,
        -1584.0,
        1584.0,
        0.0,
    );
    let pos_pt = eval_pt_clamped(&st.position_text, LengthUnit::Pt, -1584.0, 1584.0, 0.0);
    let subscript = st.subscript;
    let superscript = !subscript && st.superscript;
    let script_shift = if subscript {
        4.0
    } else if superscript {
        -4.0
    } else {
        0.0
    };
    let baseline_shift_px = script_shift - ((pos_pt as f32) * 0.4).clamp(-10.0, 10.0);
    let all_caps = st.all_caps;
    let small_caps = !all_caps && st.small_caps;
    let base_sample = "AaBbCcYyZz 123";
    let sample_text = if all_caps || small_caps {
        base_sample.to_uppercase()
    } else {
        base_sample.to_owned()
    };

    FontPreviewSpec {
        family,
        size_pt,
        preview_px,
        bold: st.bold,
        italic: st.italic,
        underline_style: st.underline.clone(),
        has_underline: st.underline != "none",
        strike: st.strike,
        double_strike: st.double_strike,
        all_caps,
        small_caps,
        subscript,
        superscript,
        baseline_shift_px,
        letter_spacing_pt,
        color_rgb: parse_rgb_u24(&st.color_hex),
        highlight_rgb: None,
        sample_text,
        clear_formatting: false,
    }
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

/// Computes the pure [`ParagraphPreviewSpec`] from live [`ParagraphDialogState`].
#[must_use]
pub fn build_paragraph_preview_spec(st: &ParagraphDialogState) -> ParagraphPreviewSpec {
    let unit = st.indent_unit();
    let left_pt = eval_pt_clamped(&st.left_indent_pt_text, unit, -1584.0, 1584.0, 0.0);
    let right_pt = eval_pt_clamped(&st.right_indent_pt_text, unit, -1584.0, 1584.0, 0.0);
    let special_pt = eval_pt_clamped(&st.special_by_pt_text, unit, 0.0, 1584.0, 36.0);
    let before_pt = eval_pt_clamped(&st.space_before_pt_text, LengthUnit::Pt, 0.0, 1584.0, 0.0);
    let after_pt = eval_pt_clamped(&st.space_after_pt_text, LengthUnit::Pt, 0.0, 1584.0, 8.0);

    let (first_line_offset_px, subsequent_line_offset_px) = match st.special_indent {
        SpecialIndentKind::None => (0.0, 0.0),
        SpecialIndentKind::FirstLine => (((special_pt as f32) * 0.25).clamp(0.0, 32.0), 0.0),
        SpecialIndentKind::Hanging => (0.0, ((special_pt as f32) * 0.25).clamp(0.0, 32.0)),
    };

    let line_gap_px = if st.line_rule == "auto" {
        let mult = eval_scalar(&st.line_value_text)
            .ok()
            .filter(|v| v.is_finite())
            .map_or(1.15, |v| v.clamp(0.5, 4.0));
        (((mult as f32) - 1.0) * 6.0 + 3.0).clamp(1.0, 18.0)
    } else {
        let pt = eval_pt_clamped(&st.line_value_text, LengthUnit::Pt, 1.0, 1584.0, 14.0);
        (((pt as f32) / 12.0 - 1.0) * 6.0 + 3.0).clamp(1.0, 18.0)
    };

    let line_widths_pct = match st.alignment.as_str() {
        "both" | "distribute" => [1.0, 1.0, 0.64],
        "center" => [0.84, 0.92, 0.56],
        "right" => [0.86, 0.78, 0.54],
        _ => [0.90, 0.82, 0.54],
    };

    ParagraphPreviewSpec {
        alignment: st.alignment.clone(),
        left_indent_px: ((left_pt as f32) * 0.22).clamp(0.0, 56.0),
        right_indent_px: ((right_pt as f32) * 0.22).clamp(0.0, 56.0),
        first_line_offset_px,
        subsequent_line_offset_px,
        space_before_px: ((before_pt as f32) * 0.35).clamp(2.0, 22.0),
        space_after_px: ((after_pt as f32) * 0.35).clamp(2.0, 22.0),
        line_gap_px,
        line_widths_pct,
    }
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

/// Computes the pure [`PageSetupPreviewSpec`] from live [`PageSetupDialogState`].
#[must_use]
pub fn build_page_setup_preview_spec(st: &PageSetupDialogState) -> PageSetupPreviewSpec {
    let unit = st.unit();
    let mut w_pt = eval_pt_clamped(&st.width_in_text, unit, 72.0, 1584.0, 612.0);
    let mut h_pt = eval_pt_clamped(&st.height_in_text, unit, 72.0, 1584.0, 792.0);
    let is_landscape = st.orientation == "landscape";
    if (is_landscape && w_pt < h_pt) || (!is_landscape && w_pt > h_pt) {
        std::mem::swap(&mut w_pt, &mut h_pt);
    }

    let max_box_h = 84.0_f64;
    let max_box_w = if st.mirror_margins {
        96.0_f64
    } else {
        116.0_f64
    };
    let scale = (max_box_w / w_pt).min(max_box_h / h_pt);

    let m_top = eval_pt_clamped(&st.margin_top_in_text, unit, 0.0, 720.0, 72.0);
    let m_bot = eval_pt_clamped(&st.margin_bottom_in_text, unit, 0.0, 720.0, 72.0);
    let m_left = eval_pt_clamped(&st.margin_left_in_text, unit, 0.0, 720.0, 72.0);
    let m_right = eval_pt_clamped(&st.margin_right_in_text, unit, 0.0, 720.0, 72.0);
    let gutter = eval_pt_clamped(&st.gutter_text, unit, 0.0, 720.0, 0.0);
    let col_space = eval_pt_clamped(&st.columns_space_text, unit, 0.0, 720.0, 36.0);
    let actual_cols = eval_scalar(&st.columns_count_text)
        .ok()
        .filter(|v| v.is_finite() && *v >= 1.0)
        .map_or(1usize, |v| (v.round() as usize).clamp(1, 45));

    let sheet_w = (w_pt * scale).max(32.0) as f32;
    let sheet_h = (h_pt * scale).max(32.0) as f32;

    PageSetupPreviewSpec {
        is_landscape,
        mirror_margins: st.mirror_margins,
        sheet_count: if st.mirror_margins { 2 } else { 1 },
        sheet_width_px: sheet_w,
        sheet_height_px: sheet_h,
        margin_top_px: ((m_top * scale) as f32).clamp(2.0, sheet_h * 0.32),
        margin_bottom_px: ((m_bot * scale) as f32).clamp(2.0, sheet_h * 0.32),
        margin_left_px: ((m_left * scale) as f32).clamp(2.0, sheet_w * 0.32),
        margin_right_px: ((m_right * scale) as f32).clamp(2.0, sheet_w * 0.32),
        gutter_px: ((gutter * scale) as f32).clamp(0.0, sheet_w * 0.22),
        rtl_gutter: st.rtl_gutter,
        vertical_align: st.vertical_align.clone(),
        column_count: actual_cols.min(6),
        actual_column_count: actual_cols,
        column_gap_px: ((col_space * scale) as f32).clamp(2.0, 8.0),
        column_separator: st.columns_separator,
    }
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

fn build_borders_spec_common(
    edges: [bool; 4],
    border_style: &str,
    width_eighths_pt: u32,
    color_hex: &str,
    shading_fill_hex: Option<&str>,
) -> BordersPreviewSpec {
    let [top, bottom, left, right] = edges;
    let base_pt = ((width_eighths_pt.min(255) as f32) / 8.0).clamp(0.5, 8.0);
    let is_double = border_style == "double";
    let stroke_px = if border_style == "thick" {
        (base_pt * 1.35).clamp(1.5, 9.0)
    } else if is_double {
        base_pt.max(2.0)
    } else {
        base_pt.max(1.0)
    };
    BordersPreviewSpec {
        top,
        bottom,
        left,
        right,
        border_style: border_style.to_owned(),
        width_eighths_pt,
        stroke_px,
        is_double,
        is_dashed: border_style == "dashed",
        is_dotted: border_style == "dotted",
        border_color_rgb: parse_rgb_u24(color_hex),
        shading_fill_rgb: shading_fill_hex.and_then(parse_rgb_u24),
    }
}

/// Computes the pure [`BordersPreviewSpec`] from live [`BordersShadingDialogState`].
#[must_use]
pub fn build_borders_preview_spec(st: &BordersShadingDialogState) -> BordersPreviewSpec {
    build_borders_spec_common(
        [st.top, st.bottom, st.left, st.right],
        &st.border_style,
        st.width_eighths_pt,
        &st.color_hex,
        Some(&st.shading_fill_hex),
    )
}

/// Computes the pure [`BordersPreviewSpec`] from live [`PageBordersDialogState`].
#[must_use]
pub fn build_page_borders_preview_spec(st: &PageBordersDialogState) -> BordersPreviewSpec {
    build_borders_spec_common(
        [st.top, st.bottom, st.left, st.right],
        &st.border_style,
        st.width_eighths_pt,
        &st.color_hex,
        None,
    )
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
    pub summary_override: Option<String>,
}

/// Computes the pure [`StylePreviewSpec`] from shared [`StylePreviewInput`].
#[must_use]
pub fn build_style_preview_spec(input: &StylePreviewInput<'_>) -> StylePreviewSpec {
    let font_family = {
        let t = input.font_family.trim();
        if t.is_empty() {
            "Calibri".to_owned()
        } else {
            t.to_owned()
        }
    };
    let size_pt = eval_pt_clamped(input.font_size_pt, LengthUnit::Pt, 1.0, 1638.0, 11.0);
    let before_pt = eval_pt_clamped(input.space_before_pt, LengthUnit::Pt, 0.0, 1584.0, 0.0);
    let after_pt = eval_pt_clamped(input.space_after_pt, LengthUnit::Pt, 0.0, 1584.0, 8.0);
    StylePreviewSpec {
        font_family,
        size_pt,
        preview_px: (size_pt as f32).clamp(9.0, 26.0),
        bold: input.bold,
        italic: input.italic,
        underline: input.underline,
        strike: input.strike,
        caps: input.caps,
        color_rgb: parse_rgb_u24(input.color_hex),
        shading_rgb: parse_rgb_u24(input.shading_hex),
        has_border: input.has_border,
        alignment: input.alignment.to_owned(),
        space_before_px: ((before_pt as f32) * 0.35).clamp(2.0, 18.0),
        space_after_px: ((after_pt as f32) * 0.35).clamp(2.0, 18.0),
        summary_override: input.summary.map(str::to_owned),
    }
}

// --- GPUI Live Preview Renderers ---

fn preview_card_shell(
    title: impl Into<SharedString>,
    summary: impl Into<SharedString>,
    paper_content: AnyElement,
    tokens: &DocumentSurfaceTokens,
    cx: &App,
) -> AnyElement {
    v_flex()
        .w_full()
        .gap_1p5()
        .p_2p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().muted_foreground)
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(summary.into()),
                ),
        )
        .child(
            div()
                .w_full()
                .p_2p5()
                .rounded_sm()
                .border_1()
                .border_color(tokens.page_border)
                .bg(tokens.paper_bg)
                .child(paper_content),
        )
        .into_any_element()
}

/// Concrete pixel-space geometry for font underlines and strikethroughs over a sample box of
/// size `(width_px, height_px)`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FontDecorationGeometry {
    pub bars: Vec<(f32, f32, f32, f32)>,
    pub wave_points: Vec<(f32, f32)>,
}

/// Computes full-width underline and strikethrough geometry for the Font preview overlay without
/// affecting layout box height across decoration toggles.
#[must_use]
pub(crate) fn compute_font_decorations(
    width_px: f32,
    height_px: f32,
    has_underline: bool,
    underline_style: &str,
    strike: bool,
    double_strike: bool,
) -> FontDecorationGeometry {
    let mut bars = Vec::new();
    let mut wave_points = Vec::new();
    if width_px <= 0.5 || height_px <= 0.5 {
        return FontDecorationGeometry { bars, wave_points };
    }

    if has_underline {
        let ul_y = (height_px - 4.0).max(2.0);
        match underline_style {
            "double" => {
                bars.push((0.0, ul_y - 1.5, width_px, 1.0));
                bars.push((0.0, ul_y + 1.0, width_px, 1.0));
            }
            "thick" => {
                bars.push((0.0, ul_y - 0.5, width_px, 2.0));
            }
            "dotted" => {
                let mut x = 0.0_f32;
                while x < width_px {
                    bars.push((x, ul_y, (width_px - x).min(1.5), 1.5));
                    x += 3.5;
                }
            }
            "dash" => {
                let mut x = 0.0_f32;
                while x < width_px {
                    bars.push((x, ul_y, (width_px - x).min(4.5), 1.0));
                    x += 7.5;
                }
            }
            "wave" => {
                let step = 3.0_f32;
                let mut x = 0.0_f32;
                let mut idx = 0_usize;
                while x < width_px {
                    let dy = if idx.is_multiple_of(2) { -1.25 } else { 1.25 };
                    wave_points.push((x, ul_y + dy));
                    x += step;
                    idx += 1;
                }
                let end_dy = if idx.is_multiple_of(2) { -1.25 } else { 1.25 };
                wave_points.push((width_px, ul_y + end_dy));
            }
            _ => {
                bars.push((0.0, ul_y, width_px, 1.0));
            }
        }
    }

    if double_strike {
        let mid_y = 2.0 + (height_px - 7.0).max(4.0) * 0.52;
        bars.push((0.0, mid_y - 2.0, width_px, 1.0));
        bars.push((0.0, mid_y + 1.5, width_px, 1.0));
    } else if strike {
        let mid_y = 2.0 + (height_px - 7.0).max(4.0) * 0.52;
        bars.push((0.0, mid_y - 0.5, width_px, 1.0));
    }

    FontDecorationGeometry { bars, wave_points }
}

/// Renders the live Font dialog preview card.
pub fn render_font_live_preview(st: &FontDialogState, cat: &Catalog, cx: &App) -> AnyElement {
    let spec = build_font_preview_spec(st, cat);
    let tokens = DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), false);
    let ink: Hsla = spec.color_rgb.map_or(tokens.caret, |c| rgb(c).into());
    let draw_px = if spec.subscript || spec.superscript {
        (spec.preview_px * 0.74).max(8.0)
    } else {
        spec.preview_px
    };
    let letter_gap = ((spec.letter_spacing_pt as f32) * 0.5).clamp(0.0, 8.0);
    let weight = if spec.bold {
        FontWeight::BOLD
    } else {
        FontWeight::NORMAL
    };

    let mut sample_box = div()
        .relative()
        .mt(px(spec.baseline_shift_px.max(0.0)))
        .mb(px((-spec.baseline_shift_px).max(0.0)))
        .when_some(spec.highlight_rgb, |d, hl| d.px_1().bg(rgb(hl)));

    if letter_gap > 0.25 {
        let chars = spec.sample_text.chars().map(|ch| {
            let s = ch.to_string();
            let char_px = if spec.small_caps && ch.is_alphabetic() {
                (draw_px * 0.85).max(8.0)
            } else {
                draw_px
            };
            let mut el = div()
                .font_family(SharedString::from(spec.family.clone()))
                .text_size(px(char_px))
                .font_weight(weight)
                .text_color(ink)
                .child(s);
            if spec.italic {
                el = el.italic();
            }
            el
        });
        sample_box = sample_box.child(h_flex().gap(px(letter_gap)).children(chars));
    } else {
        let text_px = if spec.small_caps {
            (draw_px * 0.85).max(8.0)
        } else {
            draw_px
        };
        let mut el = div()
            .font_family(SharedString::from(spec.family.clone()))
            .text_size(px(text_px))
            .font_weight(weight)
            .text_color(ink)
            .child(spec.sample_text.clone());
        if spec.italic {
            el = el.italic();
        }
        sample_box = sample_box.child(el);
    }

    let has_underline = spec.has_underline;
    let underline_style = spec.underline_style.clone();
    let strike = spec.strike;
    let double_strike = spec.double_strike;
    let overlay = canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| {
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            let geom = compute_font_decorations(
                w,
                h,
                has_underline,
                &underline_style,
                strike,
                double_strike,
            );
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            for (bx, by, bw, bh) in geom.bars {
                window.paint_quad(fill(
                    Bounds::new(point(px(ox + bx), px(oy + by)), size(px(bw), px(bh))),
                    ink,
                ));
            }
            if geom.wave_points.len() >= 2 {
                let mut builder = PathBuilder::stroke(px(1.1));
                let first = geom.wave_points[0];
                builder.move_to(point(px(ox + first.0), px(oy + first.1)));
                for &(wx, wy) in &geom.wave_points[1..] {
                    builder.line_to(point(px(ox + wx), px(oy + wy)));
                }
                if let Ok(path) = builder.build() {
                    window.paint_path(path, ink);
                }
            }
        },
    )
    .absolute()
    .inset_0();

    // Fixed padding keeps the text baseline identical regardless of active decorations.
    let decorated = div()
        .relative()
        .pt(px(2.0))
        .pb(px(5.0))
        .child(sample_box)
        .child(overlay);

    let paper = h_flex()
        .w_full()
        .h(px(64.0))
        .items_center()
        .justify_center()
        .child(decorated)
        .into_any_element();
    let summary = format!("{} · {} pt", spec.family, format_num_trim(spec.size_pt));
    preview_card_shell(
        cat.translate("dialogs.preview"),
        summary,
        paper,
        &tokens,
        cx,
    )
}

fn render_schematic_context_para(muted_ink: Hsla) -> AnyElement {
    v_flex()
        .w_full()
        .gap(px(2.5))
        .child(div().w(px(180.0)).h(px(2.5)).rounded_sm().bg(muted_ink))
        .child(div().w(px(152.0)).h(px(2.5)).rounded_sm().bg(muted_ink))
        .into_any_element()
}

fn apply_alignment_to_row(row: Div, alignment: &str) -> Div {
    match alignment {
        "center" => row.justify_center(),
        "right" => row.justify_end(),
        _ => row.justify_start(),
    }
}

/// Renders the live Paragraph 3-paragraph schematic preview card.
pub fn render_paragraph_live_preview(
    st: &ParagraphDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let spec = build_paragraph_preview_spec(st);
    let tokens = DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), false);
    let muted_ink = tokens.page_border;
    let active_ink = tokens.caret;

    let mut active_lines = v_flex().w_full().gap(px(spec.line_gap_px));
    for (idx, pct) in spec.line_widths_pct.iter().enumerate() {
        let extra_left = if idx == 0 {
            spec.first_line_offset_px
        } else {
            spec.subsequent_line_offset_px
        };
        let mut row = h_flex().w_full().pl(px(extra_left)).child(
            div()
                .w(gpui_kit::relative(*pct))
                .h(px(3.5))
                .rounded_sm()
                .bg(active_ink),
        );
        row = apply_alignment_to_row(row, &spec.alignment);
        active_lines = active_lines.child(row);
    }

    let paper = v_flex()
        .w_full()
        .child(render_schematic_context_para(muted_ink))
        .child(
            div()
                .w_full()
                .mt(px(spec.space_before_px))
                .mb(px(spec.space_after_px))
                .pl(px(spec.left_indent_px))
                .pr(px(spec.right_indent_px))
                .child(active_lines),
        )
        .child(render_schematic_context_para(muted_ink))
        .into_any_element();

    let summary = format!(
        "{} · {}",
        spec.alignment,
        format_length(
            eval_pt_clamped(
                &st.left_indent_pt_text,
                st.indent_unit(),
                -1584.0,
                1584.0,
                0.0
            ),
            st.indent_unit(),
        )
    );
    preview_card_shell(
        cat.translate("dialogs.preview"),
        summary,
        paper,
        &tokens,
        cx,
    )
}

fn render_mini_page_sheet(
    spec: &PageSetupPreviewSpec,
    is_even_left_page: bool,
    tokens: &DocumentSurfaceTokens,
    cx: &App,
) -> AnyElement {
    let (base_l, base_r) = if spec.mirror_margins && is_even_left_page {
        (spec.margin_right_px, spec.margin_left_px)
    } else {
        (spec.margin_left_px, spec.margin_right_px)
    };
    let gutter_on_right = if spec.mirror_margins {
        is_even_left_page ^ spec.rtl_gutter
    } else {
        spec.rtl_gutter
    };
    let pad_l = base_l + if gutter_on_right { 0.0 } else { spec.gutter_px };
    let pad_r = base_r + if gutter_on_right { spec.gutter_px } else { 0.0 };

    let mut cols_row = h_flex()
        .flex_1()
        .w_full()
        .h_full()
        .gap(px(spec.column_gap_px));
    for col_idx in 0..spec.column_count {
        if col_idx > 0 && spec.column_separator {
            cols_row = cols_row.child(div().w(px(1.0)).h_full().bg(tokens.page_border));
        }
        let mut col = v_flex().flex_1().h_full().gap(px(2.0));
        col = match spec.vertical_align.as_str() {
            "center" => col.justify_center(),
            "bottom" => col.justify_end(),
            "both" => col.justify_between(),
            _ => col.justify_start(),
        };
        for line_i in 0..4 {
            let w_pct = if line_i == 3 { 0.65 } else { 1.0 };
            col = col.child(
                div()
                    .w(gpui_kit::relative(w_pct))
                    .h(px(2.0))
                    .rounded_sm()
                    .bg(tokens.caret.opacity(0.65)),
            );
        }
        cols_row = cols_row.child(col);
    }

    let mut sheet = div()
        .relative()
        .w(px(spec.sheet_width_px))
        .h(px(spec.sheet_height_px))
        .bg(tokens.paper_bg)
        .border_1()
        .border_color(tokens.active_page_border)
        .pt(px(spec.margin_top_px))
        .pb(px(spec.margin_bottom_px))
        .pl(px(pad_l))
        .pr(px(pad_r))
        .child(
            div()
                .w_full()
                .h_full()
                .border_1()
                .border_color(tokens.page_border.opacity(0.6))
                .p(px(2.0))
                .child(cols_row),
        );

    if spec.gutter_px >= 1.5 {
        let mut band = div()
            .absolute()
            .top_0()
            .bottom_0()
            .w(px(spec.gutter_px))
            .bg(cx.theme().primary.opacity(0.16));
        band = if gutter_on_right {
            band.right_0()
        } else {
            band.left_0()
        };
        sheet = sheet.child(band);
    }
    sheet.into_any_element()
}

pub(crate) fn page_setup_preview_summary(
    st: &PageSetupDialogState,
    actual_column_count: usize,
    cat: &Catalog,
) -> String {
    let orientation_key = if st.orientation == "landscape" {
        "dialogs.pageSetup.landscape"
    } else {
        "dialogs.pageSetup.portrait"
    };
    let orientation = cat.translate(orientation_key);
    let count_str = actual_column_count.to_string();
    let cols = super::fmt_key(
        cat,
        "dialogs.pageSetup.columnsBadge",
        &[("count", &count_str)],
    );
    format!("{orientation} · {cols}")
}

/// Renders the live Page Setup sheet/spread preview card.
pub fn render_page_setup_live_preview(
    st: &PageSetupDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let spec = build_page_setup_preview_spec(st);
    let tokens = DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), false);

    let mut sheets = h_flex()
        .w_full()
        .min_h(px(92.0))
        .items_center()
        .justify_center()
        .gap_3()
        .p_1()
        .rounded_sm()
        .bg(tokens.workspace_bg);
    if spec.mirror_margins {
        sheets = sheets
            .child(render_mini_page_sheet(&spec, true, &tokens, cx))
            .child(render_mini_page_sheet(&spec, false, &tokens, cx));
    } else {
        sheets = sheets.child(render_mini_page_sheet(&spec, false, &tokens, cx));
    }

    let summary = page_setup_preview_summary(st, spec.actual_column_count, cat);
    preview_card_shell(
        cat.translate("dialogs.preview"),
        summary,
        sheets.into_any_element(),
        &tokens,
        cx,
    )
}

fn render_horizontal_border_edge(spec: &BordersPreviewSpec, ink: Hsla) -> AnyElement {
    if spec.is_double {
        let seg = (spec.stroke_px / 3.0).max(1.0);
        return v_flex()
            .w_full()
            .gap(px(seg))
            .child(div().w_full().h(px(seg)).bg(ink))
            .child(div().w_full().h(px(seg)).bg(ink))
            .into_any_element();
    }
    if spec.is_dashed || spec.is_dotted {
        let count = if spec.is_dotted { 24 } else { 12 };
        let w = if spec.is_dotted {
            spec.stroke_px.max(1.5)
        } else {
            6.0
        };
        return h_flex()
            .w_full()
            .justify_between()
            .children((0..count).map(|_| div().w(px(w)).h(px(spec.stroke_px)).bg(ink)))
            .into_any_element();
    }
    div()
        .w_full()
        .h(px(spec.stroke_px))
        .bg(ink)
        .into_any_element()
}

fn render_vertical_border_edge(spec: &BordersPreviewSpec, ink: Hsla) -> AnyElement {
    if spec.is_double {
        let seg = (spec.stroke_px / 3.0).max(1.0);
        return h_flex()
            .h_full()
            .gap(px(seg))
            .child(div().h_full().w(px(seg)).bg(ink))
            .child(div().h_full().w(px(seg)).bg(ink))
            .into_any_element();
    }
    if spec.is_dashed || spec.is_dotted {
        let count = if spec.is_dotted { 10 } else { 6 };
        let h = if spec.is_dotted {
            spec.stroke_px.max(1.5)
        } else {
            5.0
        };
        return v_flex()
            .h_full()
            .justify_between()
            .children((0..count).map(|_| div().w(px(spec.stroke_px)).h(px(h)).bg(ink)))
            .into_any_element();
    }
    div()
        .h_full()
        .w(px(spec.stroke_px))
        .bg(ink)
        .into_any_element()
}

/// Renders the live Borders & Shading preview card.
pub fn render_borders_live_preview_from_spec(
    spec: &BordersPreviewSpec,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let tokens = DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), false);
    let edge_ink: Hsla = spec
        .border_color_rgb
        .map_or(tokens.caret, |c| rgb(c).into());
    let fill_bg: Hsla = spec
        .shading_fill_rgb
        .map_or(tokens.paper_bg, |c| rgb(c).into());

    let inner_lines = v_flex()
        .flex_1()
        .gap(px(4.0))
        .p_2()
        .bg(fill_bg)
        .child(
            div()
                .w(gpui_kit::relative(0.92))
                .h(px(3.0))
                .rounded_sm()
                .bg(tokens.caret),
        )
        .child(
            div()
                .w(gpui_kit::relative(0.84))
                .h(px(3.0))
                .rounded_sm()
                .bg(tokens.caret),
        )
        .child(
            div()
                .w(gpui_kit::relative(0.58))
                .h(px(3.0))
                .rounded_sm()
                .bg(tokens.caret),
        );

    let middle = h_flex()
        .w_full()
        .items_stretch()
        .when(spec.left, |r| {
            r.child(render_vertical_border_edge(spec, edge_ink))
        })
        .child(inner_lines)
        .when(spec.right, |r| {
            r.child(render_vertical_border_edge(spec, edge_ink))
        });

    let framed = v_flex()
        .w_full()
        .when(spec.top, |b| {
            b.child(render_horizontal_border_edge(spec, edge_ink))
        })
        .child(middle)
        .when(spec.bottom, |b| {
            b.child(render_horizontal_border_edge(spec, edge_ink))
        })
        .into_any_element();

    let pt = f64::from(spec.width_eighths_pt) / 8.0;
    let summary = format!("{} · {} pt", spec.border_style, format_num_trim(pt));
    preview_card_shell(
        cat.translate("dialogs.preview"),
        summary,
        framed,
        &tokens,
        cx,
    )
}

pub fn render_borders_live_preview(
    st: &BordersShadingDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let spec = build_borders_preview_spec(st);
    render_borders_live_preview_from_spec(&spec, cat, cx)
}

pub fn render_page_borders_live_preview(
    st: &PageBordersDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let spec = build_page_borders_preview_spec(st);
    render_borders_live_preview_from_spec(&spec, cat, cx)
}

pub(crate) fn style_preview_sample_text(cat: &Catalog) -> String {
    cat.translate("stylesDialog.previewSample")
}

/// Renders the shared live Style preview card used by `NewStyle` and `ModifyStyle`.
pub fn render_style_live_preview(
    input: &StylePreviewInput<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let spec = build_style_preview_spec(input);
    let tokens = DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), false);
    let ink: Hsla = spec.color_rgb.map_or(tokens.caret, |c| rgb(c).into());
    let weight = if spec.bold {
        FontWeight::BOLD
    } else {
        FontWeight::NORMAL
    };

    let raw_sample = style_preview_sample_text(cat);
    let sample_text = if spec.caps {
        raw_sample.to_uppercase()
    } else {
        raw_sample
    };
    let mut sample = div()
        .font_family(SharedString::from(spec.font_family.clone()))
        .text_size(px(spec.preview_px))
        .font_weight(weight)
        .text_color(ink)
        .child(sample_text);
    if spec.italic {
        sample = sample.italic();
    }
    if spec.underline {
        sample = sample.underline();
    }
    if spec.strike {
        sample = sample.line_through();
    }

    let mut sample_row = apply_alignment_to_row(h_flex().w_full(), &spec.alignment).child(sample);
    if let Some(bg) = spec.shading_rgb {
        sample_row = sample_row.bg(rgb(bg)).px_2().py_1().rounded(px(3.0));
    }
    if spec.has_border {
        sample_row = sample_row
            .border_1()
            .border_color(ink)
            .px_2()
            .py_1()
            .rounded(px(3.0));
    }
    let paper = v_flex()
        .w_full()
        .child(render_schematic_context_para(tokens.page_border))
        .child(
            div()
                .w_full()
                .mt(px(spec.space_before_px))
                .mb(px(spec.space_after_px))
                .child(sample_row),
        )
        .child(render_schematic_context_para(tokens.page_border))
        .into_any_element();

    let summary = spec.summary_override.unwrap_or_else(|| {
        format!(
            "{} · {} pt",
            spec.font_family,
            format_num_trim(spec.size_pt)
        )
    });
    preview_card_shell(
        cat.translate("dialogs.preview"),
        summary,
        paper,
        &tokens,
        cx,
    )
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

/// Computes the pure [`DropCapPreviewSpec`] from live [`DropCapDialogState`].
#[must_use]
pub fn build_drop_cap_preview_spec(st: &DropCapDialogState) -> DropCapPreviewSpec {
    let lines = eval_scalar(&st.lines_text)
        .ok()
        .filter(|v| v.is_finite())
        .map_or(3usize, |v| (v.round() as usize).clamp(1, 10));
    let char_count = eval_scalar(&st.char_count_text)
        .ok()
        .filter(|v| v.is_finite())
        .map_or(1usize, |v| (v.round() as usize).clamp(1, 10));
    let distance_pt = eval_pt_clamped(&st.distance_pt_text, LengthUnit::Pt, 0.0, 72.0, 0.0);
    let gap_px = ((distance_pt as f32) * 0.35).clamp(2.0, 14.0);
    let font_family = if st.font_family.trim().is_empty() {
        "Calibri".to_owned()
    } else {
        st.font_family.trim().to_owned()
    };
    let sample = "DropCapTxt";
    let cap_sample: String = sample.chars().take(char_count).collect();
    DropCapPreviewSpec {
        mode: st.mode,
        lines,
        distance_pt,
        gap_px,
        font_family,
        cap_sample,
    }
}

fn render_drop_cap_line_bar(width_pct: f32, tokens: &DocumentSurfaceTokens) -> AnyElement {
    div()
        .w(gpui_kit::relative(width_pct))
        .h(px(3.5))
        .rounded_sm()
        .bg(tokens.caret)
        .into_any_element()
}

/// Renders the schematic live preview card for `ActiveDialog::DropCap`.
pub fn render_drop_cap_live_preview(
    st: &DropCapDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let spec = build_drop_cap_preview_spec(st);
    let tokens = DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), false);
    let visible_dropped_lines = spec.lines.min(5);
    let cap_h = (visible_dropped_lines as f32) * 8.5;
    let cap_box = div()
        .px(px(5.0))
        .h(px(cap_h))
        .rounded_sm()
        .border_1()
        .border_color(tokens.page_border)
        .bg(tokens.paper_bg)
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .font_family(SharedString::from(spec.font_family.clone()))
                .text_size(px((cap_h * 0.72).clamp(14.0, 32.0)))
                .font_weight(FontWeight::BOLD)
                .text_color(tokens.caret)
                .child(spec.cap_sample.clone()),
        );

    let paper = match spec.mode {
        DropCapMode::None => v_flex()
            .w_full()
            .gap(px(5.0))
            .child(render_drop_cap_line_bar(0.95, &tokens))
            .child(render_drop_cap_line_bar(0.90, &tokens))
            .child(render_drop_cap_line_bar(0.88, &tokens))
            .child(render_drop_cap_line_bar(0.65, &tokens))
            .into_any_element(),
        DropCapMode::Dropped => {
            let mut side_lines = v_flex().flex_1().gap(px(5.0));
            for i in 0..visible_dropped_lines {
                let w = if i + 1 == visible_dropped_lines {
                    0.88
                } else {
                    0.96
                };
                side_lines = side_lines.child(render_drop_cap_line_bar(w, &tokens));
            }
            v_flex()
                .w_full()
                .gap(px(5.0))
                .child(
                    h_flex()
                        .w_full()
                        .items_start()
                        .gap(px(spec.gap_px))
                        .child(cap_box)
                        .child(side_lines),
                )
                .child(render_drop_cap_line_bar(0.95, &tokens))
                .child(render_drop_cap_line_bar(0.72, &tokens))
                .into_any_element()
        }
        DropCapMode::InMargin => {
            let mut body_lines = v_flex().flex_1().gap(px(5.0));
            for _ in 0..visible_dropped_lines {
                body_lines = body_lines.child(render_drop_cap_line_bar(0.95, &tokens));
            }
            body_lines = body_lines
                .child(render_drop_cap_line_bar(0.92, &tokens))
                .child(render_drop_cap_line_bar(0.64, &tokens));
            h_flex()
                .w_full()
                .items_start()
                .gap(px(spec.gap_px))
                .child(cap_box)
                .child(
                    div()
                        .flex_1()
                        .pl(px(4.0))
                        .border_l_1()
                        .border_color(tokens.page_border)
                        .child(body_lines),
                )
                .into_any_element()
        }
    };

    let mode_label = match spec.mode {
        DropCapMode::None => cat.translate("dropCap.none"),
        DropCapMode::Dropped => cat.translate("dropCap.dropped"),
        DropCapMode::InMargin => cat.translate("dropCap.inMargin"),
    };
    let summary = format!(
        "{} · {} · {} pt",
        mode_label,
        spec.lines,
        format_num_trim(spec.distance_pt)
    );
    preview_card_shell(
        cat.translate("dialogs.preview"),
        summary,
        paper,
        &tokens,
        cx,
    )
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

/// Computes the pure [`LineNumbersPreviewSpec`] from live [`LineNumbersDialogState`].
#[must_use]
pub fn build_line_numbers_preview_spec(st: &LineNumbersDialogState) -> LineNumbersPreviewSpec {
    let start_at = eval_scalar(&st.start_at_text)
        .ok()
        .filter(|v| v.is_finite())
        .map_or(1u32, |v| (v.round() as i64).clamp(1, 32_767) as u32);
    let count_by = eval_scalar(&st.count_by_text)
        .ok()
        .filter(|v| v.is_finite())
        .map_or(1u16, |v| (v.round() as i64).clamp(1, 100) as u16);
    let distance_pt = eval_pt_clamped(&st.from_text_pt_text, LengthUnit::Pt, 0.0, 720.0, 18.0);
    let gap_px = ((distance_pt as f32) * 0.4).clamp(4.0, 22.0);
    let mut lines = Vec::with_capacity(5);
    if st.enabled {
        let mut next_num = start_at;
        for idx in 0..5usize {
            if st.suppress_paragraph && idx < 2 {
                lines.push(None);
                continue;
            }
            let num = next_num;
            next_num = next_num.saturating_add(1);
            if count_by <= 1 || num.is_multiple_of(u32::from(count_by)) {
                lines.push(Some(num));
            } else {
                lines.push(None);
            }
        }
    } else {
        lines.resize(5, None);
    }
    LineNumbersPreviewSpec {
        enabled: st.enabled,
        restart: st.restart,
        start_at,
        count_by,
        distance_pt,
        gap_px,
        suppress_paragraph: st.suppress_paragraph,
        lines,
    }
}

/// Renders the schematic live preview card for `ActiveDialog::LineNumbers`.
pub fn render_line_numbers_live_preview(
    st: &LineNumbersDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let spec = build_line_numbers_preview_spec(st);
    let tokens = DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), false);
    let widths = [0.92f32, 0.72, 0.95, 0.88, 0.64];
    let mut rows = v_flex().w_full().gap(px(4.5));
    for (idx, width_pct) in widths.iter().enumerate() {
        let num_label = spec
            .lines
            .get(idx)
            .copied()
            .flatten()
            .map(|n| n.to_string())
            .unwrap_or_default();
        rows = rows.child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(spec.gap_px))
                .child(
                    div()
                        .w(px(28.0))
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .flex()
                        .justify_end()
                        .child(num_label),
                )
                .child(
                    div()
                        .flex_1()
                        .child(render_drop_cap_line_bar(*width_pct, &tokens)),
                ),
        );
    }
    let summary = if spec.enabled {
        let mode_key = match spec.restart {
            LineNumberRestart::NewPage => "dialogs.lineNumbers.restartEachPage",
            LineNumberRestart::NewSection => "dialogs.lineNumbers.restartEachSection",
            LineNumberRestart::Continuous => "dialogs.lineNumbers.continuous",
        };
        format!(
            "{} · {} · {} pt",
            cat.translate(mode_key),
            spec.start_at,
            format_num_trim(spec.distance_pt)
        )
    } else {
        cat.translate("dialogs.lineNumbers.none")
    };
    preview_card_shell(
        cat.translate("dialogs.preview"),
        summary,
        rows.into_any_element(),
        &tokens,
        cx,
    )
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

fn expand_preview_lvl_text(
    pattern: &str,
    starts: &[u32; 9],
    formats: &[NumberFormat; 9],
    is_lgl: bool,
) -> String {
    let mut out = String::new();
    let mut chars = pattern.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '%'
            && let Some(&next) = chars.peek()
            && ('1'..='9').contains(&next)
        {
            chars.next();
            let idx = (next as usize) - ('1' as usize);
            let fmt =
                if is_lgl && !matches!(formats[idx], NumberFormat::Bullet | NumberFormat::None) {
                    NumberFormat::Decimal
                } else {
                    formats[idx]
                };
            out.push_str(&fmt.format_value(starts[idx]));
            continue;
        }
        out.push(ch);
    }
    out
}

/// Computes the pure [`MultilevelListPreviewSpec`] from live [`MultilevelListDialogState`].
#[must_use]
pub fn build_multilevel_list_preview_spec(
    st: &MultilevelListDialogState,
) -> MultilevelListPreviewSpec {
    let mut snapshot = st.clone();
    snapshot.flush_active_level_inputs();
    let mut starts = [1u32; 9];
    let mut formats = [NumberFormat::Decimal; 9];
    for (idx, lvl) in snapshot.levels.iter().enumerate() {
        starts[idx] = lvl.start;
        formats[idx] = NumberFormat::from_wml(&lvl.num_fmt);
    }
    let rows = snapshot
        .levels
        .iter()
        .take(5)
        .map(|lvl| {
            let marker = if formats[usize::from(lvl.ilvl)] == NumberFormat::Bullet
                && !lvl.lvl_text.contains('%')
            {
                lvl.lvl_text.clone()
            } else {
                expand_preview_lvl_text(&lvl.lvl_text, &starts, &formats, lvl.is_lgl)
            };
            let indent_px =
                ((f64::from(lvl.indent_left_twips) / 20.0).clamp(0.0, 96.0) * 0.5) as f32;
            MultilevelListPreviewRow {
                ilvl: lvl.ilvl,
                marker,
                indent_px,
                linked_style_id: lvl.linked_style_id.clone(),
            }
        })
        .collect();
    MultilevelListPreviewSpec {
        active_level: snapshot.active_level.min(8),
        rows,
    }
}

/// Renders the schematic live preview card for `ActiveDialog::MultilevelList`.
pub fn render_multilevel_list_live_preview(
    st: &MultilevelListDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let spec = build_multilevel_list_preview_spec(st);
    let tokens = DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), false);
    let mut rows = v_flex().w_full().gap(px(4.0));
    for row in &spec.rows {
        let is_active = row.ilvl == spec.active_level;
        let sample_lbl = row
            .linked_style_id
            .as_ref()
            .map_or_else(|| format!("Level {}", row.ilvl + 1), Clone::clone);
        let marker_color = if is_active {
            cx.theme().primary
        } else {
            cx.theme().foreground
        };
        rows = rows.child(
            h_flex()
                .w_full()
                .pl(px(row.indent_px))
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(if is_active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(marker_color)
                        .child(format!("{} {}", row.marker, sample_lbl)),
                )
                .child(
                    div()
                        .flex_1()
                        .child(render_drop_cap_line_bar(0.65, &tokens)),
                ),
        );
    }
    let summary = format!(
        "{} {}",
        cat.translate("dialogs.multilevelList.level"),
        spec.active_level + 1
    );
    preview_card_shell(
        cat.translate("dialogs.multilevelList.preview"),
        summary,
        rows.into_any_element(),
        &tokens,
        cx,
    )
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

fn clean_preview_hex(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('#');
    if trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(trimmed.to_ascii_uppercase())
    } else {
        None
    }
}

fn region_overlay_from_draft(draft: &super::style_dialogs::TableRegionDraft) -> TableRegionOverlay {
    let border_style = if draft.border_style == "inherit" {
        None
    } else {
        Some(draft.border_style.clone())
    };
    TableRegionOverlay {
        fill_hex: clean_preview_hex(&draft.cell_fill_hex),
        text_color_hex: clean_preview_hex(&draft.text_color_hex),
        bold: (draft.bold || draft.had_region_r_pr).then_some(draft.bold),
        italic: (draft.italic || draft.had_region_r_pr).then_some(draft.italic),
        border_style,
        border_color_hex: clean_preview_hex(&draft.border_color_hex),
        vertical_align: (!draft.cell_vertical_align.is_empty())
            .then(|| draft.cell_vertical_align.clone()),
    }
}

fn region_overlay_from_dialog_state(st: &TableStyleDialogState) -> TableRegionOverlay {
    region_overlay_from_draft(&super::style_dialogs::TableRegionDraft::from_state(st))
}

fn region_overlay_from_def(
    st: &TableStyleDialogState,
    region: Option<TableStyleRegion>,
) -> TableRegionOverlay {
    if region == st.region {
        if st.remove_region && st.region.is_some() {
            return TableRegionOverlay::default();
        }
        return region_overlay_from_dialog_state(st);
    }
    let reg_key = region.map(TableStyleRegion::as_wml_str);
    if let Some(draft) = st.staged_regions.get(&reg_key) {
        if draft.remove_region && region.is_some() {
            return TableRegionOverlay::default();
        }
        return region_overlay_from_draft(draft);
    }
    let Some(def) = st.style_defs.get(&st.style_id) else {
        return TableRegionOverlay::default();
    };
    let (tc_pr, tc_borders, tbl_borders, r_pr) = match region {
        None => (
            def.tc_pr.as_slice(),
            def.tc_borders.as_slice(),
            def.tbl_borders.as_slice(),
            def.r_pr.as_slice(),
        ),
        Some(r) => {
            let Some(cond) = def.tbl_style_pr.iter().find(|c| c.region == r) else {
                return TableRegionOverlay::default();
            };
            (
                cond.tc_pr.as_slice(),
                cond.tc_borders.as_slice(),
                cond.tbl_borders.as_slice(),
                cond.r_pr.as_slice(),
            )
        }
    };
    let fill_hex = tc_pr
        .iter()
        .find(|p| p.local_name == "shd")
        .and_then(|p| p.attributes.get("fill"))
        .and_then(|f| clean_preview_hex(f));
    let vertical_align = tc_pr
        .iter()
        .rfind(|p| p.local_name == "vAlign")
        .and_then(|p| p.attributes.get("val"))
        .cloned();
    let borders = if !tc_borders.is_empty() {
        tc_borders
    } else {
        tbl_borders
    };
    let first_border = borders
        .iter()
        .find(|b| b.val != "nil")
        .or_else(|| borders.first());
    let border_style = first_border.map(|b| b.val.clone());
    let border_color_hex = first_border
        .and_then(|b| b.color.as_deref())
        .and_then(clean_preview_hex);
    let rpr_flag = |name: &str| {
        r_pr.iter().rfind(|p| p.local_name == name).map(|p| {
            p.attributes
                .get("val")
                .is_none_or(|v| !matches!(v.as_str(), "0" | "false" | "off"))
        })
    };
    let text_color_hex = r_pr
        .iter()
        .rfind(|p| p.local_name == "color")
        .and_then(|p| p.attributes.get("val"))
        .and_then(|v| clean_preview_hex(v));
    TableRegionOverlay {
        fill_hex,
        text_color_hex,
        bold: rpr_flag("b"),
        italic: rpr_flag("i"),
        border_style,
        border_color_hex,
        vertical_align,
    }
}

fn apply_table_overlay(cell: &mut TableStylePreviewCellSpec, ov: &TableRegionOverlay) {
    if let Some(ref f) = ov.fill_hex {
        cell.fill_hex = Some(f.clone());
    }
    if let Some(ref c) = ov.text_color_hex {
        cell.text_color_hex = Some(c.clone());
    }
    if let Some(b) = ov.bold {
        cell.bold = b;
    }
    if let Some(i) = ov.italic {
        cell.italic = i;
    }
    if let Some(ref bs) = ov.border_style {
        cell.border_style = bs.clone();
    }
    if let Some(ref bc) = ov.border_color_hex {
        cell.border_color_hex = Some(bc.clone());
    }
    if let Some(ref va) = ov.vertical_align {
        cell.vertical_align = va.clone();
    }
}

/// Builds the pure 4x4 OOXML composite preview matrix for [`render_table_style_live_preview`].
#[must_use]
pub fn build_table_style_preview_spec(st: &TableStyleDialogState) -> TableStylePreviewSpec {
    let rb = st
        .row_band_size_text
        .trim()
        .parse::<usize>()
        .unwrap_or(1)
        .clamp(1, 8);
    let cb = st
        .col_band_size_text
        .trim()
        .parse::<usize>()
        .unwrap_or(1)
        .clamp(1, 8);
    let table_fill_hex = if st.region.is_none() {
        clean_preview_hex(&st.tbl_fill_hex)
    } else {
        st.style_defs.get(&st.style_id).and_then(|d| {
            d.tbl_pr
                .iter()
                .find(|p| p.local_name == "shd")
                .and_then(|p| p.attributes.get("fill"))
                .and_then(|f| clean_preview_hex(f))
        })
    };

    let base = region_overlay_from_def(st, None);
    let whole = region_overlay_from_def(st, Some(TableStyleRegion::WholeTable));
    let b1h = region_overlay_from_def(st, Some(TableStyleRegion::Band1Horz));
    let b2h = region_overlay_from_def(st, Some(TableStyleRegion::Band2Horz));
    let b1v = region_overlay_from_def(st, Some(TableStyleRegion::Band1Vert));
    let b2v = region_overlay_from_def(st, Some(TableStyleRegion::Band2Vert));
    let fcol = region_overlay_from_def(st, Some(TableStyleRegion::FirstCol));
    let lcol = region_overlay_from_def(st, Some(TableStyleRegion::LastCol));
    let frow = region_overlay_from_def(st, Some(TableStyleRegion::FirstRow));
    let lrow = region_overlay_from_def(st, Some(TableStyleRegion::LastRow));
    let nw = region_overlay_from_def(st, Some(TableStyleRegion::NwCell));
    let ne = region_overlay_from_def(st, Some(TableStyleRegion::NeCell));
    let sw = region_overlay_from_def(st, Some(TableStyleRegion::SwCell));
    let se = region_overlay_from_def(st, Some(TableStyleRegion::SeCell));

    let mut cells: [[TableStylePreviewCellSpec; 4]; 4] = Default::default();
    for (r, row_cells) in cells.iter_mut().enumerate() {
        for (c, cell) in row_cells.iter_mut().enumerate() {
            apply_table_overlay(cell, &base);
            apply_table_overlay(cell, &whole);
            if c > 0 && c < 3 {
                let band = if ((c - 1) / cb).is_multiple_of(2) {
                    &b1v
                } else {
                    &b2v
                };
                apply_table_overlay(cell, band);
            }
            if r > 0 && r < 3 {
                let band = if ((r - 1) / rb).is_multiple_of(2) {
                    &b1h
                } else {
                    &b2h
                };
                apply_table_overlay(cell, band);
            }
            if c == 0 {
                apply_table_overlay(cell, &fcol);
            } else if c == 3 {
                apply_table_overlay(cell, &lcol);
            }
            if r == 0 {
                apply_table_overlay(cell, &frow);
            } else if r == 3 {
                apply_table_overlay(cell, &lrow);
            }
            match (r, c) {
                (0, 0) => apply_table_overlay(cell, &nw),
                (0, 3) => apply_table_overlay(cell, &ne),
                (3, 0) => apply_table_overlay(cell, &sw),
                (3, 3) => apply_table_overlay(cell, &se),
                _ => {}
            }
        }
    }

    TableStylePreviewSpec {
        style_id: st.style_id.clone(),
        table_fill_hex,
        cells,
    }
}

/// Renders the live 4x4 color/border/banding/typography matrix for `ActiveDialog::TableStyle`.
#[must_use]
pub fn render_table_style_live_preview(
    st: &TableStyleDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let spec = build_table_style_preview_spec(st);
    let tokens = DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), false);
    let mut matrix = v_flex().w_full().rounded_sm().overflow_hidden();
    if let Some(bg_hex) = spec.table_fill_hex.as_deref().and_then(parse_rgb_u24) {
        matrix = matrix.bg(rgb(bg_hex));
    }
    let labels = [
        ["H1", "Hdr", "Hdr", "Tot"],
        ["C1", "Aa", "12", "R1"],
        ["C2", "Bb", "34", "R2"],
        ["Sum", "99", "88", "44"],
    ];

    for (r, row_cells) in spec.cells.iter().enumerate() {
        let mut row_el = h_flex().flex_row_dir(cx).w_full();
        for (c, cell) in row_cells.iter().enumerate() {
            let bdr_px = match cell.border_style.as_str() {
                "none" | "nil" => 0.0,
                "double" => 2.0,
                _ => 1.0,
            };
            let bdr_color: Hsla = cell
                .border_color_hex
                .as_deref()
                .and_then(parse_rgb_u24)
                .map_or(tokens.page_border, |hex| rgb(hex).into());
            let ink: Hsla = cell
                .text_color_hex
                .as_deref()
                .and_then(parse_rgb_u24)
                .map_or(tokens.caret, |hex| rgb(hex).into());
            let mut text = div()
                .text_xs()
                .font_weight(if cell.bold {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(ink)
                .child(labels[r][c]);
            if cell.italic {
                text = text.italic();
            }
            let mut cell_box = div()
                .flex_1()
                .h(px(24.0))
                .px_1p5()
                .py_0p5()
                .flex()
                .justify_center()
                .border_color(bdr_color);
            cell_box = match cell.vertical_align.as_str() {
                "center" => cell_box.items_center(),
                "bottom" => cell_box.items_end(),
                _ => cell_box.items_start(),
            };
            if bdr_px > 0.0 {
                cell_box = cell_box.border_1();
            }
            if let Some(fill) = cell.fill_hex.as_deref().and_then(parse_rgb_u24) {
                cell_box = cell_box.bg(rgb(fill));
            }
            row_el = row_el.child(cell_box.child(text));
        }
        matrix = matrix.child(row_el);
    }

    let summary = format!("{} · 4×4", spec.style_id);
    preview_card_shell(
        cat.translate("dialogs.preview"),
        summary,
        matrix.into_any_element(),
        &tokens,
        cx,
    )
}

#[cfg(test)]
mod tests {
    use rocx_i18n::{Locale, catalog};

    use crate::measurement::{LengthUnit, MeasurementSystem, StepModifier, eval_length_pt};
    use crate::ui::dialogs::DialogHost;
    use crate::ui::dialogs::formatting_dialogs::{
        BordersShadingDialogState, FontDialogState, ImageDimensionUnit, PageSetupDialogState,
        ParagraphDialogState, SpecialIndentKind,
    };
    use crate::ui::dialogs::style_dialogs::{ModifyStyleDialogState, NewStyleDialogState};

    use super::{
        StepperValueKind, StylePreviewInput, apply_step_to_dialog_host, build_borders_preview_spec,
        build_font_preview_spec, build_page_setup_preview_spec, build_paragraph_preview_spec,
        build_style_preview_spec, default_length_step_pt, image_unit_step_pt, step_numeric_field,
    };

    #[test]
    fn numeric_stepper_steps_unit_expressions_integers_percents_and_clamps_bounds() {
        let metric = MeasurementSystem::Metric;
        let imperial = MeasurementSystem::Imperial;

        let cm_quarter = default_length_step_pt(metric);
        let up_metric = step_numeric_field(
            "1 cm + 5 mm",
            StepperValueKind::LengthPt {
                step_pt: cm_quarter,
                min_pt: 0.0,
                max_pt: LengthUnit::Cm.to_points(5.0),
            },
            1,
            metric,
        )
        .expect("metric +1 step");
        assert_eq!(up_metric, "1.75 cm");

        let down_metric = step_numeric_field(
            "1 cm + 5 mm",
            StepperValueKind::LengthPt {
                step_pt: cm_quarter,
                min_pt: 0.0,
                max_pt: LengthUnit::Cm.to_points(5.0),
            },
            -1,
            metric,
        )
        .expect("metric -1 step");
        assert_eq!(down_metric, "1.25 cm");

        let up_imperial = step_numeric_field(
            "1 cm + 5 mm",
            StepperValueKind::LengthPt {
                step_pt: default_length_step_pt(imperial),
                min_pt: 0.0,
                max_pt: LengthUnit::In.to_points(10.0),
            },
            1,
            imperial,
        )
        .expect("imperial +1 step");
        let up_imp_pt = eval_length_pt(&up_imperial, LengthUnit::In).expect("valid imperial");
        assert!(up_imperial.ends_with(" in"));
        assert!((up_imp_pt - (LengthUnit::Cm.to_points(1.5) + 7.2)).abs() < 0.8);

        // Clamps cleanly at min & max without overflow even on extreme delta_steps.
        let clamped_min = step_numeric_field(
            "1 cm",
            StepperValueKind::LengthPt {
                step_pt: cm_quarter,
                min_pt: 0.0,
                max_pt: 72.0,
            },
            -10_000,
            metric,
        )
        .expect("clamp min");
        assert_eq!(clamped_min, "0 cm");

        let clamped_max = step_numeric_field(
            "1 cm",
            StepperValueKind::LengthPt {
                step_pt: cm_quarter,
                min_pt: 0.0,
                max_pt: LengthUnit::Cm.to_points(2.0),
            },
            i32::MAX,
            metric,
        )
        .expect("clamp max");
        assert_eq!(clamped_max, "2 cm");

        // Explicit LengthInUnit preserves target unit regardless of MeasurementSystem.
        assert_eq!(
            step_numeric_field(
                "12 pt + 4 px",
                StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 0.5,
                    min_pt: 0.0,
                    max_pt: 100.0,
                },
                1,
                imperial,
            )
            .unwrap(),
            "15.5 pt"
        );

        // Integer stepping + extreme delta clamping without overflow.
        let int_up = step_numeric_field(
            "2 + 1",
            StepperValueKind::Integer {
                step: 1,
                min: 1,
                max: 45,
            },
            2,
            metric,
        )
        .expect("int +2");
        assert_eq!(int_up, "5");
        let int_max = step_numeric_field(
            "44",
            StepperValueKind::Integer {
                step: 10,
                min: 1,
                max: 45,
            },
            i32::MAX,
            metric,
        )
        .expect("int clamp max");
        assert_eq!(int_max, "45");
        let int_min = step_numeric_field(
            "2",
            StepperValueKind::Integer {
                step: 5,
                min: 1,
                max: 45,
            },
            i32::MIN,
            metric,
        )
        .expect("int clamp min");
        assert_eq!(int_min, "1");
        assert_eq!(
            step_numeric_field(
                "-2",
                StepperValueKind::Integer {
                    step: 1,
                    min: -5,
                    max: 5,
                },
                -1,
                metric,
            )
            .unwrap(),
            "-3"
        );

        // FontSizePt, Percent, AngleDeg, Scalar.
        assert_eq!(
            step_numeric_field("11 pt", StepperValueKind::FontSizePt, 1, metric).unwrap(),
            "12 pt"
        );
        assert_eq!(
            step_numeric_field("1 pt", StepperValueKind::FontSizePt, -5, metric).unwrap(),
            "1 pt"
        );
        assert_eq!(
            step_numeric_field(
                "10% + 5%",
                StepperValueKind::Percent {
                    step: 2.5,
                    min: 0.0,
                    max: 99.0,
                },
                2,
                metric,
            )
            .unwrap(),
            "20%"
        );
        assert_eq!(
            step_numeric_field("90° / 2", StepperValueKind::AngleDeg, 1, metric).unwrap(),
            "46°"
        );
        assert_eq!(
            step_numeric_field("360°", StepperValueKind::AngleDeg, 5, metric).unwrap(),
            "360°"
        );
        assert_eq!(
            step_numeric_field(
                "1.15",
                StepperValueKind::Scalar {
                    step: 0.05,
                    min: 0.05,
                    max: 100.0,
                },
                1,
                metric,
            )
            .unwrap(),
            "1.2"
        );

        // Graceful invalid / empty string / invalid bounds handling.
        assert!(step_numeric_field("", StepperValueKind::FontSizePt, 1, metric).is_err());
        assert!(step_numeric_field("   ", StepperValueKind::AngleDeg, -1, metric).is_err());
        assert!(step_numeric_field("abc", StepperValueKind::FontSizePt, 1, metric).is_err());
        assert!(step_numeric_field("1 / 0", StepperValueKind::FontSizePt, 1, metric).is_err());
        assert!(
            step_numeric_field(
                "1.5",
                StepperValueKind::Integer {
                    step: 1,
                    min: 1,
                    max: 10,
                },
                1,
                metric,
            )
            .is_err()
        );
        assert!(
            step_numeric_field(
                "5",
                StepperValueKind::Integer {
                    step: 1,
                    min: 10,
                    max: 1,
                },
                1,
                metric,
            )
            .is_err()
        );
        assert!(
            step_numeric_field(
                "5 pt",
                StepperValueKind::LengthPt {
                    step_pt: f64::NAN,
                    min_pt: 0.0,
                    max_pt: 10.0,
                },
                1,
                metric,
            )
            .is_err()
        );
    }

    fn verify_font_preview_spec(cat: &rocx_i18n::Catalog) {
        let mut font = FontDialogState {
            family: "Georgia".to_owned(),
            size_pt_text: "18 pt".to_owned(),
            bold: true,
            italic: true,
            underline: "double".to_owned(),
            double_strike: true,
            all_caps: true,
            subscript: true,
            letter_spacing_text: "2 pt".to_owned(),
            color_hex: "#1a2b3c".to_owned(),
            ..FontDialogState::default()
        };
        let f_spec = build_font_preview_spec(&font, cat);
        assert_eq!(f_spec.family, "Georgia");
        assert_eq!(f_spec.size_pt, 18.0);
        assert!(f_spec.bold && f_spec.italic && f_spec.has_underline && f_spec.double_strike);
        assert_eq!(f_spec.color_rgb, Some(0x1A2B3C));
        assert_eq!(f_spec.letter_spacing_pt, 2.0);
        assert_eq!(f_spec.sample_text, f_spec.sample_text.to_uppercase());
        assert!(f_spec.baseline_shift_px > 0.0);

        font.all_caps = false;
        font.small_caps = true;
        font.subscript = false;
        font.superscript = true;
        let f_spec2 = build_font_preview_spec(&font, cat);
        assert!(f_spec2.small_caps);
        assert!(f_spec2.baseline_shift_px < 0.0);

        font.clear_formatting = true;
        let f_cleared = build_font_preview_spec(&font, cat);
        assert!(f_cleared.clear_formatting && !f_cleared.bold && !f_cleared.has_underline);
    }

    fn verify_paragraph_preview_spec() {
        let mut para = ParagraphDialogState {
            alignment: "both".to_owned(),
            left_indent_pt_text: "1 cm + 5 mm".to_owned(),
            right_indent_pt_text: "1 cm".to_owned(),
            special_indent: SpecialIndentKind::FirstLine,
            special_by_pt_text: "1 cm".to_owned(),
            space_before_pt_text: "12 pt".to_owned(),
            space_after_pt_text: "6 pt".to_owned(),
            line_rule: "auto".to_owned(),
            line_value_text: "2".to_owned(),
            ..ParagraphDialogState::default()
        };
        let p_spec = build_paragraph_preview_spec(&para);
        assert_eq!(p_spec.alignment, "both");
        assert!(p_spec.left_indent_px > p_spec.right_indent_px);
        assert!(p_spec.first_line_offset_px > 0.0);
        assert_eq!(p_spec.subsequent_line_offset_px, 0.0);
        assert!(p_spec.space_before_px > p_spec.space_after_px);
        assert!((p_spec.line_widths_pct[0] - 1.0).abs() < 1e-4);

        para.special_indent = SpecialIndentKind::Hanging;
        para.line_rule = "exact".to_owned();
        para.line_value_text = "24 pt".to_owned();
        let p_hang = build_paragraph_preview_spec(&para);
        assert_eq!(p_hang.first_line_offset_px, 0.0);
        assert!(p_hang.subsequent_line_offset_px > 0.0);
        assert!(p_hang.line_gap_px >= 9.0);
    }

    fn verify_page_setup_preview_spec() {
        let mut page = PageSetupDialogState {
            orientation: "landscape".to_owned(),
            mirror_margins: true,
            gutter_text: "1 cm".to_owned(),
            columns_count_text: "3".to_owned(),
            columns_separator: true,
            vertical_align: "center".to_owned(),
            ..PageSetupDialogState::default()
        };
        let pg_spec = build_page_setup_preview_spec(&page);
        assert!(pg_spec.is_landscape);
        assert!(pg_spec.sheet_width_px > pg_spec.sheet_height_px);
        assert_eq!(pg_spec.sheet_count, 2);
        assert_eq!(pg_spec.column_count, 3);
        assert!(pg_spec.column_separator);
        assert!(pg_spec.gutter_px > 0.0);
        assert_eq!(pg_spec.vertical_align, "center");

        page.mirror_margins = false;
        page.orientation = "portrait".to_owned();
        page.columns_count_text = "12".to_owned();
        let pg_single = build_page_setup_preview_spec(&page);
        assert_eq!(pg_single.sheet_count, 1);
        assert!(pg_single.sheet_height_px > pg_single.sheet_width_px);
        assert_eq!(pg_single.actual_column_count, 12);
        assert_eq!(pg_single.column_count, 6);
    }

    fn verify_borders_and_style_preview_specs() {
        let mut bdr = BordersShadingDialogState {
            top: true,
            bottom: true,
            left: false,
            right: true,
            border_style: "double".to_owned(),
            width_eighths_pt: 16,
            color_hex: "336699".to_owned(),
            shading_fill_hex: "F5F7FA".to_owned(),
            validation_error: None,
        };
        let b_spec = build_borders_preview_spec(&bdr);
        assert!(b_spec.top && b_spec.bottom && !b_spec.left && b_spec.right);
        assert!(b_spec.is_double);
        assert_eq!(b_spec.border_color_rgb, Some(0x336699));
        assert_eq!(b_spec.shading_fill_rgb, Some(0xF5F7FA));
        assert!(b_spec.stroke_px >= 2.0);

        bdr.border_style = "dotted".to_owned();
        bdr.color_hex = "auto".to_owned();
        bdr.shading_fill_hex = "clear".to_owned();
        let b_dot = build_borders_preview_spec(&bdr);
        assert!(b_dot.is_dotted && !b_dot.is_double);
        assert_eq!(b_dot.border_color_rgb, None);
        assert_eq!(b_dot.shading_fill_rgb, None);

        let ns = NewStyleDialogState {
            font_family: "Garamond".to_owned(),
            font_size_pt: "14 pt".to_owned(),
            bold: true,
            color_hex: "224466".to_owned(),
            alignment: "center".to_owned(),
            space_before_pt: "10 pt".to_owned(),
            space_after_pt: "4 pt".to_owned(),
            ..NewStyleDialogState::default()
        };
        let ns_spec = build_style_preview_spec(&StylePreviewInput::from_new_style(&ns));
        assert_eq!(ns_spec.font_family, "Garamond");
        assert_eq!(ns_spec.size_pt, 14.0);
        assert!(ns_spec.bold);
        assert_eq!(ns_spec.color_rgb, Some(0x224466));
        assert_eq!(ns_spec.alignment, "center");
        assert!(ns_spec.space_before_px > ns_spec.space_after_px);

        let ms = ModifyStyleDialogState::default();
        let ms_spec = build_style_preview_spec(&StylePreviewInput::from_modify_style(&ms));
        assert_eq!(ms_spec.font_family, "Calibri");
    }

    #[test]
    fn dialog_live_preview_models_reflect_font_paragraph_page_and_border_changes() {
        let cat = catalog(Locale::En);
        verify_font_preview_spec(cat);
        verify_paragraph_preview_spec();
        verify_page_setup_preview_spec();
        verify_borders_and_style_preview_specs();
    }

    #[test]
    fn host_stepper_dispatch_updates_all_dialog_fields_and_image_aspect_lock() {
        let sys = MeasurementSystem::Metric;
        let mut host = DialogHost::default();
        host.image.unit = ImageDimensionUnit::Cm;
        host.image.lock_aspect_ratio = true;
        host.image.aspect_ratio = 2.0;
        host.image.width_pt_text = "10 cm".to_owned();
        host.image.height_pt_text = "5 cm".to_owned();

        // Image width step also updates paired height when aspect ratio is locked.
        let (next_w, paired) = apply_step_to_dialog_host(
            &mut host,
            "image.width",
            None,
            StepperValueKind::LengthInUnit {
                unit: LengthUnit::Cm,
                step_pt: image_unit_step_pt(ImageDimensionUnit::Cm),
                min_pt: 1.0,
                max_pt: 1584.0,
            },
            4,
            sys,
        )
        .expect("image width step");
        assert_eq!(next_w, "11 cm");
        assert_eq!(paired, Some(("image.height", "5.5 cm".to_owned())));
        assert_eq!(host.image.height_pt_text, "5.5 cm");

        // Borders width step updates width_eighths_pt.
        let (next_bdr, _) = apply_step_to_dialog_host(
            &mut host,
            "borders.width",
            None,
            StepperValueKind::LengthInUnit {
                unit: LengthUnit::Pt,
                step_pt: 0.25,
                min_pt: 0.25,
                max_pt: 12.0,
            },
            2,
            sys,
        )
        .expect("borders width");
        assert_eq!(next_bdr, "1.25 pt");
        assert_eq!(host.borders.width_eighths_pt, 10);

        // Page width step switches preset to custom.
        let (next_pw, _) = apply_step_to_dialog_host(
            &mut host,
            "page.width",
            Some("20 cm"),
            StepperValueKind::LengthPt {
                step_pt: default_length_step_pt(sys),
                min_pt: 72.0,
                max_pt: 1584.0,
            },
            2,
            sys,
        )
        .expect("page width");
        assert_eq!(next_pw, "20.5 cm");
        assert_eq!(host.page_setup.preset, "custom");

        // Spot-check all remaining dialog numeric keys.
        let cases = [
            ("font.size", StepperValueKind::FontSizePt, "12 pt"),
            (
                "para.before",
                StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 2.0,
                    min_pt: 0.0,
                    max_pt: 1584.0,
                },
                "2 pt",
            ),
            (
                "page.cols_count",
                StepperValueKind::Integer {
                    step: 1,
                    min: 1,
                    max: 45,
                },
                "2",
            ),
            (
                "page_borders.space",
                StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 1.0,
                    min_pt: 0.0,
                    max_pt: 31.0,
                },
                "25 pt",
            ),
            (
                "table.insert_cols",
                StepperValueKind::Integer {
                    step: 1,
                    min: 1,
                    max: 32,
                },
                "4",
            ),
            ("image.rot", StepperValueKind::AngleDeg, "1°"),
            (
                "image.crop_l",
                StepperValueKind::Percent {
                    step: 1.0,
                    min: 0.0,
                    max: 99.0,
                },
                "1%",
            ),
            ("style.new_size", StepperValueKind::FontSizePt, "12 pt"),
            ("style.mod_size", StepperValueKind::FontSizePt, "12 pt"),
            (
                "dropcap.lines",
                StepperValueKind::Integer {
                    step: 1,
                    min: 1,
                    max: 10,
                },
                "4",
            ),
            (
                "dropcap.chars",
                StepperValueKind::Integer {
                    step: 1,
                    min: 1,
                    max: 10,
                },
                "2",
            ),
            (
                "dropcap.distance",
                StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 1.0,
                    min_pt: 0.0,
                    max_pt: 72.0,
                },
                "1 pt",
            ),
        ];
        for (key, kind, expected) in cases {
            let (out, _) = apply_step_to_dialog_host(&mut host, key, None, kind, 1, sys)
                .unwrap_or_else(|| panic!("failed stepping `{key}`"));
            assert_eq!(out, expected, "unexpected step output for `{key}`");
        }
        assert!(
            apply_step_to_dialog_host(
                &mut host,
                "unknown.key",
                None,
                StepperValueKind::FontSizePt,
                1,
                sys,
            )
            .is_none()
        );
    }

    #[test]
    fn stepper_tooltips_and_preview_strings_are_localized_across_all_14_locales() {
        use super::{
            page_setup_preview_summary, stepper_button_tooltips, style_preview_sample_text,
        };

        let en = catalog(Locale::En);
        let en_tips = stepper_button_tooltips(en);
        let page = PageSetupDialogState {
            orientation: "landscape".to_owned(),
            ..PageSetupDialogState::default()
        };
        let en_summary = page_setup_preview_summary(&page, 3, en);
        let en_sample = style_preview_sample_text(en);
        assert_eq!(en_summary, "Landscape · 3 col");
        assert_eq!(en_sample, "AaBbCcYyZz — Sample Style Paragraph");

        for locale in Locale::ALL {
            let cat = catalog(locale);
            let (dec, inc) = stepper_button_tooltips(cat);
            assert!(!dec.trim().is_empty() && !dec.contains("??"));
            assert!(!inc.trim().is_empty() && !inc.contains("??"));

            let summary = page_setup_preview_summary(&page, 3, cat);
            assert!(!summary.trim().is_empty() && !summary.contains("??"));
            assert!(summary.contains('3'), "missing col count in {locale:?}");

            let sample = style_preview_sample_text(cat);
            assert!(!sample.trim().is_empty() && !sample.contains("??"));

            if locale != Locale::En {
                assert_ne!(
                    (dec, inc),
                    en_tips,
                    "untranslated stepper tips in {locale:?}"
                );
                assert_ne!(
                    summary, en_summary,
                    "untranslated page summary in {locale:?}"
                );
                assert_ne!(sample, en_sample, "untranslated style sample in {locale:?}");
            }
        }
    }

    #[test]
    fn drop_cap_preview_spec_tracks_mode_lines_chars_and_distance() {
        use super::build_drop_cap_preview_spec;
        use rocx_contracts::DropCapMode;

        let st = super::DropCapDialogState {
            mode: DropCapMode::Dropped,
            font_family: "Georgia".to_owned(),
            lines_text: "4".to_owned(),
            char_count_text: "2".to_owned(),
            distance_pt_text: "7.2 pt".to_owned(),
            validation_error: None,
        };
        let spec = build_drop_cap_preview_spec(&st);
        assert_eq!(spec.mode, DropCapMode::Dropped);
        assert_eq!(spec.lines, 4);
        assert_eq!(spec.cap_sample, "Dr");
        assert_eq!(spec.font_family, "Georgia");
        assert!((spec.distance_pt - 7.2).abs() < 1e-6);
    }

    #[test]
    fn table_style_preview_spec_composites_corners_banding_and_live_edits() {
        use std::collections::BTreeMap;

        use rocx_store::{
            OoxmlProperty, StyleDefinition, StyleKind, TableStyleConditional, TableStyleRegion,
        };

        use super::build_table_style_preview_spec;

        let mut def = StyleDefinition::new(StyleKind::Table, "MatrixGrid", "Matrix Grid");
        def.tc_pr.push(OoxmlProperty::with_attrs(
            "shd",
            [("val", "clear"), ("color", "auto"), ("fill", "FFFFFF")],
        ));
        def.tbl_style_pr.push(TableStyleConditional {
            region: TableStyleRegion::FirstRow,
            p_pr: Vec::new(),
            r_pr: vec![OoxmlProperty::flag("b")],
            tbl_pr: Vec::new(),
            tbl_borders: Vec::new(),
            tr_pr: Vec::new(),
            tc_pr: vec![OoxmlProperty::with_attrs(
                "shd",
                [("val", "clear"), ("color", "auto"), ("fill", "112233")],
            )],
            tc_borders: Vec::new(),
        });
        def.tbl_style_pr.push(TableStyleConditional {
            region: TableStyleRegion::NwCell,
            p_pr: Vec::new(),
            r_pr: vec![OoxmlProperty::flag("i")],
            tbl_pr: Vec::new(),
            tbl_borders: Vec::new(),
            tr_pr: Vec::new(),
            tc_pr: vec![OoxmlProperty::with_attrs(
                "shd",
                [("val", "clear"), ("color", "auto"), ("fill", "AA0000")],
            )],
            tc_borders: Vec::new(),
        });

        let mut defs = BTreeMap::new();
        defs.insert("MatrixGrid".to_owned(), def);
        let mut st = super::TableStyleDialogState {
            table_style_ids: vec!["MatrixGrid".to_owned()],
            style_id: "MatrixGrid".to_owned(),
            style_defs: defs,
            ..Default::default()
        };
        st.load_region_fields();
        st.select_region(Some(TableStyleRegion::Band2Horz));
        st.cell_fill_hex = "EEEEEE".to_owned();
        st.border_style = "dashed".to_owned();

        let spec = build_table_style_preview_spec(&st);
        assert_eq!(spec.cells[0][0].fill_hex.as_deref(), Some("AA0000"));
        assert!(spec.cells[0][0].italic);
        assert_eq!(spec.cells[0][1].fill_hex.as_deref(), Some("112233"));
        assert!(spec.cells[0][1].bold);
        assert_eq!(spec.cells[2][1].fill_hex.as_deref(), Some("EEEEEE"));
        assert_eq!(spec.cells[2][1].border_style, "dashed");

        // Removing FirstRow reverts row 0 header cells to base fill instead of header fill.
        st.select_region(Some(TableStyleRegion::FirstRow));
        st.remove_region = true;
        let removed_spec = build_table_style_preview_spec(&st);
        assert_eq!(removed_spec.cells[0][1].fill_hex.as_deref(), Some("FFFFFF"));
        assert_eq!(removed_spec.cells[2][1].fill_hex.as_deref(), Some("EEEEEE"));
    }

    #[test]
    fn insert_index_columns_stepper_updates_text_clamps_and_recomputes_preview() {
        let sys = MeasurementSystem::Metric;
        let mut host = DialogHost::default();
        host.insert_index.preview_rows.clear();
        host.insert_index.validation_error = Some("stale error".to_owned());

        let kind = StepperValueKind::Integer {
            step: 1,
            min: 1,
            max: 4,
        };

        let (inc_out, inc_paired) =
            apply_step_to_dialog_host(&mut host, "index.columns", None, kind, 1, sys)
                .expect("index.columns step increment");
        assert_eq!(inc_out, "3");
        assert!(inc_paired.is_none());
        assert_eq!(host.insert_index.columns_text, "3");
        assert_eq!(host.insert_index.columns_clamped(), 3);
        assert!(host.insert_index.validation_error.is_none());
        assert!(!host.insert_index.preview_rows.is_empty());

        let (dec_out, _) =
            apply_step_to_dialog_host(&mut host, "index.columns", None, kind, -2, sys)
                .expect("index.columns step decrement");
        assert_eq!(dec_out, "1");
        assert_eq!(host.insert_index.columns_text, "1");
        assert_eq!(host.insert_index.columns_clamped(), 1);

        let (clamped_min, _) =
            apply_step_to_dialog_host(&mut host, "index.columns", None, kind, -1, sys)
                .expect("index.columns clamp min");
        assert_eq!(clamped_min, "1");
        assert_eq!(host.insert_index.columns_text, "1");

        let (clamped_max, _) =
            apply_step_to_dialog_host(&mut host, "index.columns", None, kind, 10, sys)
                .expect("index.columns clamp max");
        assert_eq!(clamped_max, "4");
        assert_eq!(host.insert_index.columns_text, "4");
        assert_eq!(host.insert_index.columns_clamped(), 4);
    }

    #[test]
    fn compress_image_steppers_clamp_quality_and_custom_ppi() {
        let sys = MeasurementSystem::Metric;
        let mut host = DialogHost::default();
        let q_kind = StepperValueKind::Integer {
            step: 5,
            min: 10,
            max: 100,
        };
        let (q_up, _) =
            apply_step_to_dialog_host(&mut host, "compress.quality", None, q_kind, 1, sys)
                .expect("quality inc");
        assert_eq!(q_up, "90");
        assert_eq!(host.compress_image.jpeg_quality_text, "90");

        let (q_min, _) =
            apply_step_to_dialog_host(&mut host, "compress.quality", None, q_kind, -50, sys)
                .expect("quality clamp min");
        assert_eq!(q_min, "10");

        let ppi_kind = StepperValueKind::Integer {
            step: 25,
            min: 1,
            max: 2400,
        };
        let (ppi_up, _) =
            apply_step_to_dialog_host(&mut host, "compress.custom_ppi", None, ppi_kind, 2, sys)
                .expect("ppi inc");
        assert_eq!(ppi_up, "200");
        assert_eq!(host.compress_image.custom_ppi_text, "200");
    }

    #[test]
    fn shape_properties_steppers_step_stroke_width_and_margins() {
        let sys = MeasurementSystem::Metric;
        let mut host = DialogHost::default();
        let stroke_kind = StepperValueKind::LengthInUnit {
            unit: crate::measurement::LengthUnit::Pt,
            step_pt: 0.25,
            min_pt: 0.0,
            max_pt: 72.0,
        };
        let (sw_up, _) =
            apply_step_to_dialog_host(&mut host, "shape.stroke_width", None, stroke_kind, 2, sys)
                .expect("stroke width inc");
        assert_eq!(sw_up, "1.5 pt");
        assert_eq!(host.shape_properties.stroke_width_pt_text, "1.5 pt");

        let margin_kind = StepperValueKind::LengthInUnit {
            unit: crate::measurement::LengthUnit::Pt,
            step_pt: 1.0,
            min_pt: 0.0,
            max_pt: 360.0,
        };
        let (ml_up, _) =
            apply_step_to_dialog_host(&mut host, "shape.margin_l", None, margin_kind, 1, sys)
                .expect("margin left inc");
        assert_eq!(ml_up, "8.2 pt");
        assert_eq!(host.shape_properties.margin_left_pt_text, "8.2 pt");
    }

    #[test]
    fn m19_hyphenation_and_languagetool_steppers_and_blur_normalize() {
        let sys = MeasurementSystem::Imperial;
        let mut host = DialogHost::default();
        let zone_kind = StepperValueKind::LengthInUnit {
            unit: crate::measurement::LengthUnit::Pt,
            step_pt: 2.0,
            min_pt: 0.0,
            max_pt: 720.0,
        };
        let (zone_up, _) =
            apply_step_to_dialog_host(&mut host, "hyph.zone", None, zone_kind, 2, sys)
                .expect("hyph zone step");
        assert_eq!(zone_up, "22 pt");
        assert_eq!(host.hyphenation.zone_pt_text, "22 pt");

        let int_kind = StepperValueKind::Integer {
            step: 1,
            min: 0,
            max: 16,
        };
        let (cons_up, _) =
            apply_step_to_dialog_host(&mut host, "hyph.consecutive", None, int_kind, 3, sys)
                .expect("hyph consecutive step");
        assert_eq!(cons_up, "3");

        let pct_kind = StepperValueKind::Percent {
            step: 5.0,
            min: 25.0,
            max: 400.0,
        };
        let (ws_up, _) =
            apply_step_to_dialog_host(&mut host, "hyph.ws_min", None, pct_kind, 1, sys)
                .expect("hyph ws_min step");
        assert_eq!(ws_up, "85%");

        let lt_kind = StepperValueKind::Integer {
            step: 250,
            min: 100,
            max: 30_000,
        };
        let (lt_up, _) =
            apply_step_to_dialog_host(&mut host, "settings.lt_timeout", None, lt_kind, -20, sys)
                .expect("lt timeout clamped min");
        assert_eq!(lt_up, "100");
        host.settings.languagetool_timeout_ms_text = "99999".to_owned();
        assert!(
            super::super::normalize_host_field_on_blur(&mut host, "settings.lt_timeout").is_none()
        );
        host.settings.languagetool_timeout_ms_text = "2000 + 500".to_owned();
        let (norm_lt, _) =
            super::super::normalize_host_field_on_blur(&mut host, "settings.lt_timeout")
                .expect("blur normalize lt_timeout");
        assert_eq!(norm_lt, "2500");

        host.hyphenation.word_spacing_max_text = "140".to_owned();
        let (norm_ws, _) = super::super::normalize_host_field_on_blur(&mut host, "hyph.ws_max")
            .expect("blur format ws_max");
        assert_eq!(norm_ws, "140%");
    }

    #[test]
    fn font_decoration_geometry_spans_full_width_and_splits_double_strike() {
        let width = 180.0_f32;
        let height = 28.0_f32;

        // Dotted & dashed must extend nearly all the way across wide text, not stop early.
        let dotted = super::compute_font_decorations(width, height, true, "dotted", false, false);
        assert!(dotted.bars.len() >= 45);
        assert!(dotted.bars.last().unwrap().0 + dotted.bars.last().unwrap().2 >= width - 4.0);

        let dashed = super::compute_font_decorations(width, height, true, "dash", false, false);
        assert!(dashed.bars.len() >= 20);
        assert!(dashed.bars.last().unwrap().0 + dashed.bars.last().unwrap().2 >= width - 7.5);

        let wave = super::compute_font_decorations(width, height, true, "wave", false, false);
        assert!(wave.wave_points.len() >= 40);
        assert!((wave.wave_points.last().unwrap().0 - width).abs() < 1e-3);

        // Double strikethrough must produce two distinct parallel bars around the midline.
        let dbl_strike = super::compute_font_decorations(width, height, false, "none", true, true);
        assert_eq!(dbl_strike.bars.len(), 2);
        let y_gap = (dbl_strike.bars[1].1 - dbl_strike.bars[0].1).abs();
        assert!(
            y_gap >= 3.0,
            "double strike lines must stay separated (gap={y_gap})"
        );
    }

    #[test]
    fn mouse_scroll_step_kind_and_modifiers_step_units_accurately() {
        let len_kind = StepperValueKind::LengthPt {
            step_pt: 1.0,
            min_pt: 0.0,
            max_pt: 1584.0,
        };
        let metric = MeasurementSystem::Metric;

        let check =
            |raw: &str, modifier: StepModifier, expected_unit: LengthUnit, expected: &str| {
                let kind = super::mouse_scroll_step_kind(raw, len_kind, metric, modifier);
                match kind {
                    StepperValueKind::LengthInUnit { unit, step_pt, .. } => {
                        assert_eq!(unit, expected_unit);
                        let stepped = super::step_numeric_field(raw, kind, 1, metric)
                            .expect("step_numeric_field");
                        assert_eq!(stepped, expected, "raw={raw} step_pt={step_pt}");
                    }
                    other => panic!("unexpected kind: {other:?}"),
                }
            };

        // Base steps per unit
        check("1 cm", StepModifier::Normal, LengthUnit::Cm, "1.1 cm");
        check("10 mm", StepModifier::Normal, LengthUnit::Mm, "11 mm");
        check("1 in", StepModifier::Normal, LengthUnit::In, "1.1 in");
        check("10 px", StepModifier::Normal, LengthUnit::Px, "11 px");
        check("12 pt", StepModifier::Normal, LengthUnit::Pt, "13 pt");

        // Shift = 10x coarse
        check("1 cm", StepModifier::Coarse, LengthUnit::Cm, "2 cm");
        check("10 mm", StepModifier::Coarse, LengthUnit::Mm, "20 mm");
        check("1 in", StepModifier::Coarse, LengthUnit::In, "2 in");
        check("10 px", StepModifier::Coarse, LengthUnit::Px, "20 px");

        // Ctrl = 0.1x fine (px floored at 1 px, pt = 0.5 pt)
        check("1 cm", StepModifier::Fine, LengthUnit::Cm, "1.01 cm");
        check("10 mm", StepModifier::Fine, LengthUnit::Mm, "10.1 mm");
        check("1 in", StepModifier::Fine, LengthUnit::In, "1.01 in");
        check("10 px", StepModifier::Fine, LengthUnit::Px, "11 px");
        check("12 pt", StepModifier::Fine, LengthUnit::Pt, "12.5 pt");
    }

    #[test]
    fn scroll_delta_direction_and_standalone_numeric_fields() {
        assert_eq!(
            super::scroll_direction_from_delta(gpui_kit::ScrollDelta::Lines(gpui_kit::point(
                0.0, 1.0
            ))),
            1
        );
        assert_eq!(
            super::scroll_direction_from_delta(gpui_kit::ScrollDelta::Lines(gpui_kit::point(
                0.0, -2.0
            ))),
            -1
        );
        assert_eq!(
            super::scroll_direction_from_delta(gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                gpui_kit::px(0.0),
                gpui_kit::px(0.0)
            ))),
            0
        );

        assert_eq!(super::parse_rgb_u24("#f0a"), Some(0xFF00AA));
        assert_eq!(super::parse_rgb_u24("auto"), None);

        let mut host = super::DialogHost::default();
        let sys = MeasurementSystem::Metric;
        let copies_kind = StepperValueKind::Integer {
            step: 1,
            min: 1,
            max: 999,
        };
        let (next, _) =
            apply_step_to_dialog_host(&mut host, "print.copies", Some("2"), copies_kind, 1, sys)
                .expect("step print.copies");
        assert_eq!(next, "3");

        let cols_kind = StepperValueKind::Integer {
            step: 1,
            min: 1,
            max: 63,
        };
        let (next, _) = apply_step_to_dialog_host(
            &mut host,
            "table.convert_cols",
            Some("4"),
            cols_kind,
            -1,
            sys,
        )
        .expect("step convert_cols");
        assert_eq!(next, "3");

        let wm_kind = StepperValueKind::Percent {
            step: 5.0,
            min: 10.0,
            max: 500.0,
        };
        let (next, _) =
            apply_step_to_dialog_host(&mut host, "watermark.pic_scale", None, wm_kind, 1, sys)
                .expect("step watermark auto->105%");
        assert_eq!(next, "105%");

        let pb_state = super::super::formatting_dialogs::PageBordersDialogState {
            top: true,
            bottom: true,
            left: false,
            right: false,
            border_style: "double".to_owned(),
            width_eighths_pt: 12,
            color_hex: "1F4E79".to_owned(),
            ..Default::default()
        };
        let pb_spec = super::build_page_borders_preview_spec(&pb_state);
        assert!(pb_spec.top && pb_spec.bottom && !pb_spec.left && !pb_spec.right);
        assert!(pb_spec.is_double);
        assert_eq!(pb_spec.width_eighths_pt, 12);
        assert_eq!(pb_spec.border_color_rgb, Some(0x1F4E79));
        assert_eq!(pb_spec.shading_fill_rgb, None);
    }
}
