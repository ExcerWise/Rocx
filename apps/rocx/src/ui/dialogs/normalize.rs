use super::*;

pub(super) fn normalize_length_str(text: &mut String, default_unit: LengthUnit) -> Option<String> {
    let pt = eval_length_pt(text, default_unit).ok()?;
    let formatted = format_length(pt, default_unit);
    *text = formatted.clone();
    Some(formatted)
}

pub(super) fn normalize_angle_str(text: &mut String) -> Option<String> {
    let deg = eval_angle_deg(text).ok()?;
    let formatted = format_angle_deg(deg);
    *text = formatted.clone();
    Some(formatted)
}

pub(super) fn normalize_percent_str(text: &mut String) -> Option<String> {
    let pct = eval_percent(text).ok()?;
    let formatted = format_percent(pct);
    *text = formatted.clone();
    Some(formatted)
}

pub(super) fn normalize_usize_str(text: &mut String, min: usize, max: usize) -> Option<String> {
    let val = eval_integer_usize(text)
        .ok()
        .filter(|v| (min..=max).contains(v))?;
    let formatted = val.to_string();
    *text = formatted.clone();
    Some(formatted)
}

pub(super) fn normalize_col_widths_str(
    text: &mut String,
    default_unit: LengthUnit,
) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut normalized = Vec::new();
    for part in split_measurement_list(trimmed) {
        let pt = eval_length_pt(part, default_unit).ok()?;
        normalized.push(format_length(pt, default_unit));
    }
    let joined = normalized.join(", ");
    *text = joined.clone();
    Some(joined)
}

pub(super) fn normalize_para_line_str(
    para: &mut formatting_dialogs::ParagraphDialogState,
) -> Option<String> {
    if para.line_rule == "auto" {
        let mult = eval_scalar(&para.line_value_text).ok()?;
        let formatted = format_num_trim(mult);
        para.line_value_text = formatted.clone();
        Some(formatted)
    } else {
        normalize_length_str(&mut para.line_value_text, LengthUnit::Pt)
    }
}

pub(super) fn normalize_image_dimension(
    img: &mut formatting_dialogs::ImageDialogState,
    width_changed: bool,
) -> Option<BlurSyncOutcome> {
    let unit = img.unit.to_length_unit();
    let ratio_active =
        img.lock_aspect_ratio && img.aspect_ratio.is_finite() && img.aspect_ratio > 0.0;
    if width_changed {
        let pt = eval_length_pt(&img.width_pt_text, unit)
            .ok()
            .filter(|v| *v > 0.0)?;
        let normalized = format_length(pt, unit);
        img.width_pt_text = normalized.clone();
        let paired = ratio_active.then(|| {
            let h_norm = format_length(pt / img.aspect_ratio, unit);
            img.height_pt_text = h_norm.clone();
            ("image.height", h_norm)
        });
        Some(BlurSyncOutcome { normalized, paired })
    } else {
        let pt = eval_length_pt(&img.height_pt_text, unit)
            .ok()
            .filter(|v| *v > 0.0)?;
        let normalized = format_length(pt, unit);
        img.height_pt_text = normalized.clone();
        let paired = ratio_active.then(|| {
            let w_norm = format_length(pt * img.aspect_ratio, unit);
            img.width_pt_text = w_norm.clone();
            ("image.width", w_norm)
        });
        Some(BlurSyncOutcome { normalized, paired })
    }
}

pub(crate) fn normalize_host_field_on_blur(
    h: &mut DialogHost,
    key: &str,
) -> Option<(String, Option<(&'static str, String)>)> {
    let para_u = h.paragraph.indent_unit();
    let page_u = h.page_setup.unit();
    let tbl_u = h.table_props.unit();
    let tab_u = h.tabs.unit();
    let single = match key {
        "font.size" => normalize_length_str(&mut h.font.size_pt_text, LengthUnit::Pt),
        "font.letter_spacing" => {
            normalize_length_str(&mut h.font.letter_spacing_text, LengthUnit::Pt)
        }
        "font.position" => normalize_length_str(&mut h.font.position_text, LengthUnit::Pt),
        "font.char_scale" => normalize_percent_str(&mut h.font.char_scale_pct_text),
        "font.kerning_min" => normalize_length_str(&mut h.font.kerning_min_pt_text, LengthUnit::Pt),
        "para.left" => normalize_length_str(&mut h.paragraph.left_indent_pt_text, para_u),
        "para.right" => normalize_length_str(&mut h.paragraph.right_indent_pt_text, para_u),
        "para.special" => normalize_length_str(&mut h.paragraph.special_by_pt_text, para_u),
        "para.before" => {
            normalize_length_str(&mut h.paragraph.space_before_pt_text, LengthUnit::Pt)
        }
        "para.after" => normalize_length_str(&mut h.paragraph.space_after_pt_text, LengthUnit::Pt),
        "para.line" => normalize_para_line_str(&mut h.paragraph),
        "para.font_size" => {
            normalize_length_str(&mut h.paragraph.font.size_pt_text, LengthUnit::Pt)
        }
        "para.font_ls" => {
            normalize_length_str(&mut h.paragraph.font.letter_spacing_text, LengthUnit::Pt)
        }
        "para.font_pos" => {
            normalize_length_str(&mut h.paragraph.font.position_text, LengthUnit::Pt)
        }
        "para.bdr_width" => Some(format_length(
            f64::from(h.paragraph.borders.width_eighths_pt) / 8.0,
            LengthUnit::Pt,
        )),
        "para.tab_pos" => normalize_length_str(&mut h.paragraph.tabs.position_pt_text, para_u),
        "para.tab_default" => normalize_length_str(&mut h.paragraph.default_tab_stop_text, para_u),
        "para.pad_top" => normalize_length_str(&mut h.paragraph.pad_top_pt_text, LengthUnit::Pt),
        "para.pad_bottom" => {
            normalize_length_str(&mut h.paragraph.pad_bottom_pt_text, LengthUnit::Pt)
        }
        "para.pad_left" => normalize_length_str(&mut h.paragraph.pad_left_pt_text, LengthUnit::Pt),
        "para.pad_right" => {
            normalize_length_str(&mut h.paragraph.pad_right_pt_text, LengthUnit::Pt)
        }
        "tabs.pos" => normalize_length_str(&mut h.tabs.position_pt_text, tab_u),
        "borders.width" => Some(format_length(
            f64::from(h.borders.width_eighths_pt) / 8.0,
            LengthUnit::Pt,
        )),
        "page_borders.width" => Some(format_length(
            f64::from(h.page_borders.width_eighths_pt) / 8.0,
            LengthUnit::Pt,
        )),
        "page.width" => normalize_length_str(&mut h.page_setup.width_in_text, page_u),
        "page.height" => normalize_length_str(&mut h.page_setup.height_in_text, page_u),
        "page.m_top" => normalize_length_str(&mut h.page_setup.margin_top_in_text, page_u),
        "page.m_bottom" => normalize_length_str(&mut h.page_setup.margin_bottom_in_text, page_u),
        "page.m_left" => normalize_length_str(&mut h.page_setup.margin_left_in_text, page_u),
        "page.m_right" => normalize_length_str(&mut h.page_setup.margin_right_in_text, page_u),
        "page.gutter" => normalize_length_str(&mut h.page_setup.gutter_text, page_u),
        "page.cols_space" => normalize_length_str(&mut h.page_setup.columns_space_text, page_u),
        "page_borders.space" => {
            normalize_length_str(&mut h.page_borders.space_pt_text, LengthUnit::Pt)
        }
        "watermark.pic_scale" => {
            if h.watermark
                .picture_scale_pct
                .trim()
                .eq_ignore_ascii_case("auto")
            {
                None
            } else {
                normalize_percent_str(&mut h.watermark.picture_scale_pct)
            }
        }
        "table.width" => normalize_length_str(&mut h.table_props.table_width_pt_text, tbl_u),
        "table.insert_width" => normalize_length_str(
            &mut h.insert_table.width_pt_text,
            h.insert_table.measurement_system.default_length_unit(),
        ),
        "table.col_widths" => {
            normalize_col_widths_str(&mut h.table_props.column_widths_pt_text, tbl_u)
        }
        "image.width" => {
            let out = normalize_image_dimension(&mut h.image, true)?;
            return Some((out.normalized, out.paired));
        }
        "image.height" => {
            let out = normalize_image_dimension(&mut h.image, false)?;
            return Some((out.normalized, out.paired));
        }
        "image.rot" => normalize_angle_str(&mut h.image.rotation_deg_text),
        "image.crop_l" => normalize_percent_str(&mut h.image.crop_left_pct_text),
        "image.crop_t" => normalize_percent_str(&mut h.image.crop_top_pct_text),
        "image.crop_r" => normalize_percent_str(&mut h.image.crop_right_pct_text),
        "image.crop_b" => normalize_percent_str(&mut h.image.crop_bottom_pct_text),
        "compress.quality" => normalize_usize_str(&mut h.compress_image.jpeg_quality_text, 10, 100),
        "compress.custom_ppi" => {
            normalize_usize_str(&mut h.compress_image.custom_ppi_text, 1, 2400)
        }
        "shape.stroke_width" => {
            normalize_length_str(&mut h.shape_properties.stroke_width_pt_text, LengthUnit::Pt)
        }
        "shape.margin_l" => {
            normalize_length_str(&mut h.shape_properties.margin_left_pt_text, LengthUnit::Pt)
        }
        "shape.margin_t" => {
            normalize_length_str(&mut h.shape_properties.margin_top_pt_text, LengthUnit::Pt)
        }
        "shape.margin_r" => {
            normalize_length_str(&mut h.shape_properties.margin_right_pt_text, LengthUnit::Pt)
        }
        "shape.margin_b" => normalize_length_str(
            &mut h.shape_properties.margin_bottom_pt_text,
            LengthUnit::Pt,
        ),
        "style.new_size" => normalize_length_str(&mut h.new_style.font_size_pt, LengthUnit::Pt),
        "style.new_before" => {
            normalize_length_str(&mut h.new_style.space_before_pt, LengthUnit::Pt)
        }
        "style.new_after" => normalize_length_str(&mut h.new_style.space_after_pt, LengthUnit::Pt),
        "style.mod_size" => normalize_length_str(&mut h.modify_style.font_size_pt, LengthUnit::Pt),
        "style.mod_before" => {
            normalize_length_str(&mut h.modify_style.space_before_pt, LengthUnit::Pt)
        }
        "style.mod_after" => {
            normalize_length_str(&mut h.modify_style.space_after_pt, LengthUnit::Pt)
        }
        "dropcap.distance" => {
            normalize_length_str(&mut h.drop_cap.distance_pt_text, LengthUnit::Pt)
        }
        "ln.distance" => {
            normalize_length_str(&mut h.line_numbers.from_text_pt_text, LengthUnit::Pt)
        }
        "find.fmt_size" => {
            if h.find_replace.find_font_size_text.trim().is_empty() {
                None
            } else {
                let norm =
                    normalize_length_str(&mut h.find_replace.find_font_size_text, LengthUnit::Pt)?;
                h.find_replace.set_find_font_size_text(norm.clone());
                Some(norm)
            }
        }
        "find.rep_size" => {
            if h.find_replace.replace_font_size_text.trim().is_empty() {
                None
            } else {
                let norm = normalize_length_str(
                    &mut h.find_replace.replace_font_size_text,
                    LengthUnit::Pt,
                )?;
                h.find_replace.set_replace_font_size_text(norm.clone());
                Some(norm)
            }
        }
        "settings.lt_timeout" => normalize_usize_str(
            &mut h.settings.languagetool_timeout_ms_text,
            usize::try_from(rocx_contracts::LanguageToolConfig::MIN_TIMEOUT_MS).unwrap_or(100),
            usize::try_from(rocx_contracts::LanguageToolConfig::MAX_TIMEOUT_MS).unwrap_or(30_000),
        ),
        "hyph.zone" => normalize_length_str(&mut h.hyphenation.zone_pt_text, LengthUnit::Pt),
        "hyph.consecutive" => normalize_usize_str(
            &mut h.hyphenation.consecutive_limit_text,
            0,
            usize::from(rocx_contracts::HyphenationSettings::MAX_CONSECUTIVE_LIMIT),
        ),
        "hyph.min_word" => normalize_usize_str(
            &mut h.hyphenation.min_word_length_text,
            usize::from(rocx_contracts::HyphenationSettings::MIN_WORD_LENGTH),
            usize::from(rocx_contracts::HyphenationSettings::MAX_WORD_LENGTH),
        ),
        "hyph.min_leading" => normalize_usize_str(
            &mut h.hyphenation.min_leading_chars_text,
            usize::from(rocx_contracts::HyphenationSettings::MIN_EDGE_CHARS),
            usize::from(rocx_contracts::HyphenationSettings::MAX_EDGE_CHARS),
        ),
        "hyph.min_trailing" => normalize_usize_str(
            &mut h.hyphenation.min_trailing_chars_text,
            usize::from(rocx_contracts::HyphenationSettings::MIN_EDGE_CHARS),
            usize::from(rocx_contracts::HyphenationSettings::MAX_EDGE_CHARS),
        ),
        "hyph.ws_min" => normalize_percent_str(&mut h.hyphenation.word_spacing_min_text),
        "hyph.ws_desired" => normalize_percent_str(&mut h.hyphenation.word_spacing_desired_text),
        "hyph.ws_max" => normalize_percent_str(&mut h.hyphenation.word_spacing_max_text),
        _ => None,
    }?;
    Some((single, None))
}

pub(super) fn normalize_dialog_input_on_blur(
    view: &mut AppWorkspaceView,
    key: &'static str,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    if key.starts_with("cp.") {
        color_picker::sync_color_picker_inputs(view, window, cx);
        cx.notify();
        return;
    }
    let Some((normalized, paired)) = normalize_host_field_on_blur(&mut view.dialog_host, key)
    else {
        return;
    };
    let is_image_dim = matches!(key, "image.width" | "image.height");
    if is_image_dim {
        view.dialog_host.syncing_image_dimensions = true;
    }
    view.dialog_host
        .set_input_text(key, &normalized, window, cx);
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
    cx.notify();
}

pub(in super::super) fn cmd_req(command: &'static str, params: Value) -> CommandRequest {
    let id = CommandId::new(command).expect("static valid command id");
    CommandRequest::new(id, params)
}

pub(in super::super) fn fmt_key(cat: &Catalog, key: &str, params: &[(&str, &str)]) -> String {
    cat.format(key, params)
        .unwrap_or_else(|_| cat.translate(key))
}

pub(in super::super) fn parse_bounded_length_pt(
    raw: &str,
    default_unit: LengthUnit,
    min_pt: f64,
    max_pt: f64,
    cat: &Catalog,
) -> Result<f64, String> {
    const BOUND_EPS_PT: f64 = 1e-2;
    let val = eval_length_pt(raw, default_unit)
        .map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    if !val.is_finite() {
        return Err(cat.translate("dialogs.validation.invalidNumber"));
    }
    if val < min_pt - BOUND_EPS_PT || val > max_pt + BOUND_EPS_PT {
        return Err(fmt_key(
            cat,
            "dialogs.validation.outOfRange",
            &[
                ("min", &format_length(min_pt, default_unit)),
                ("max", &format_length(max_pt, default_unit)),
            ],
        ));
    }
    Ok(val.clamp(min_pt, max_pt))
}

pub(in super::super) fn parse_bounded_angle_deg(
    raw: &str,
    min_deg: f64,
    max_deg: f64,
    cat: &Catalog,
) -> Result<f64, String> {
    const BOUND_EPS: f64 = 1e-4;
    let val = eval_angle_deg(raw).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    if !val.is_finite() {
        return Err(cat.translate("dialogs.validation.invalidNumber"));
    }
    if val < min_deg - BOUND_EPS || val > max_deg + BOUND_EPS {
        return Err(fmt_key(
            cat,
            "dialogs.validation.outOfRange",
            &[
                ("min", &format_angle_deg(min_deg)),
                ("max", &format_angle_deg(max_deg)),
            ],
        ));
    }
    Ok(val.clamp(min_deg, max_deg))
}

pub(in super::super) fn parse_bounded_percent(
    raw: &str,
    min_pct: f64,
    max_pct: f64,
    cat: &Catalog,
) -> Result<f64, String> {
    const BOUND_EPS: f64 = 1e-4;
    let val = eval_percent(raw).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    if !val.is_finite() {
        return Err(cat.translate("dialogs.validation.invalidNumber"));
    }
    if val < min_pct - BOUND_EPS || val > max_pct + BOUND_EPS {
        return Err(fmt_key(
            cat,
            "dialogs.validation.outOfRange",
            &[
                ("min", &format_percent(min_pct)),
                ("max", &format_percent(max_pct)),
            ],
        ));
    }
    Ok(val.clamp(min_pct, max_pct))
}

pub(in super::super) fn parse_bounded_f64(
    raw: &str,
    min: f64,
    max: f64,
    cat: &Catalog,
) -> Result<f64, String> {
    let val = eval_scalar(raw).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    if !val.is_finite() {
        return Err(cat.translate("dialogs.validation.invalidNumber"));
    }
    if val < min || val > max {
        return Err(fmt_key(
            cat,
            "dialogs.validation.outOfRange",
            &[
                ("min", &format_num_trim(min)),
                ("max", &format_num_trim(max)),
            ],
        ));
    }
    Ok(val)
}

pub(in super::super) fn parse_bounded_usize(
    raw: &str,
    min: usize,
    max: usize,
    cat: &Catalog,
) -> Result<usize, String> {
    let val =
        eval_integer_usize(raw).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    if val < min || val > max {
        return Err(fmt_key(
            cat,
            "dialogs.validation.outOfRange",
            &[("min", &min.to_string()), ("max", &max.to_string())],
        ));
    }
    Ok(val)
}

pub(in super::super) fn normalize_hex_or_auto(
    raw: &str,
    allow_auto_clear: bool,
    cat: &Catalog,
) -> Result<Option<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || (allow_auto_clear
            && (trimmed.eq_ignore_ascii_case("auto") || trimmed.eq_ignore_ascii_case("clear")))
    {
        return Ok(None);
    }
    if let Some((r, g, b)) = color_picker::parse_hex_rgb(trimmed) {
        Ok(Some(color_picker::rgb_to_hex(r, g, b)))
    } else {
        Err(cat.translate("colorPicker.invalidHex"))
    }
}
