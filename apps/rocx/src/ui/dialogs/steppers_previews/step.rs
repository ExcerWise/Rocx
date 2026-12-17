use super::*;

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

pub(super) fn describe_measurement_error(err: MeasurementError) -> String {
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

pub(super) fn step_float_clamped(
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

pub(super) fn step_length_field(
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

pub(super) fn step_float_field(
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

pub(super) fn step_integer_field(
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

pub(super) fn read_host_numeric_text(host: &DialogHost, key: &str) -> Option<String> {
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

pub(super) fn write_host_numeric_text(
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

pub(super) fn dispatch_stepper_click(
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

pub(crate) fn stepper_button_tooltips(cat: &Catalog) -> (String, String) {
    (
        cat.translate("dialogs.stepper.decrease"),
        cat.translate("dialogs.stepper.increase"),
    )
}
