use super::{
    DropCapSpec, GraphicSetFlags, ImportWarning, ODF_DRAW_NS, ODF_FO_NS, ODF_LOEXT_NS,
    ODF_STYLE_NS, ODF_TEXT_NS, OdtDropCap, OdtDropCapMode, OdtGraphicProps, OdtGraphicWrap,
    OdtHyphenationProps, OdtParaProps, OdtStrike, OdtTabStop, OdtTableCellProps, OdtTableColProps,
    OdtTableProps, OdtTableRowProps, OdtTextProps, OdtUnderline, RawXmlAttr, RawXmlElement,
    apply_border_attr, apply_hyphenation_attr, build_bcp47_tag, clean_font_family,
    element_children, odf_align_to_ooxml, odf_attr, odf_color_to_ooxml,
    odf_opacity_to_ooxml_alpha_mod, odf_underline_to_ooxml, parse_nonneg_emu, parse_odf_font_style,
    parse_odf_font_weight, parse_odf_keep, parse_odf_length, parse_odf_length_half_points,
    parse_odf_length_twips, parse_odf_page_break, parse_odf_shading_hex, parse_odf_text_bg,
    parse_odf_text_position, parse_odf_widow_orphan, parse_odf_writing_mode_rtl,
    push_style_warning, resolve_odf_line_spacing,
};

pub(super) fn parse_text_props<F>(elem: &RawXmlElement, resolve_font: F) -> OdtTextProps
where
    F: Fn(&str) -> String,
{
    let mut unused_warnings = Vec::new();
    parse_text_props_with_hyph(elem, resolve_font, &mut unused_warnings).0
}

pub(super) fn parse_text_props_with_hyph<F>(
    elem: &RawXmlElement,
    resolve_font: F,
    warnings: &mut Vec<ImportWarning>,
) -> (OdtTextProps, OdtHyphenationProps)
where
    F: Fn(&str) -> String,
{
    let mut tp = OdtTextProps::default();
    let mut hyph = OdtHyphenationProps::default();
    let mut lang_w = None;
    let mut country_w = None;
    let mut lang_ea = None;
    let mut country_ea = None;
    let mut lang_cs = None;
    let mut country_cs = None;
    let mut ul_style = None;
    let mut ul_type = None;
    let mut ul_width = None;
    let mut ul_mode = None;
    let mut ul_color = None;
    let mut lt_style = None;
    let mut lt_type = None;

    for attr in &elem.attributes {
        let ns = attr.namespace.as_str();
        let local = attr.local_name.as_ref();
        let val = attr.value.as_ref();
        match (ns, local) {
            (ODF_STYLE_NS, "font-name") => {
                tp.font_name = Some(val.to_owned());
                tp.font_family = Some(resolve_font(val));
            }
            (ODF_FO_NS, "font-family") if tp.font_family.is_none() => {
                let cleaned = clean_font_family(val);
                if !cleaned.is_empty() {
                    tp.font_family = Some(cleaned);
                }
            }
            (ODF_STYLE_NS, "font-name-asian") => tp.font_family_ea = Some(resolve_font(val)),
            (ODF_STYLE_NS, "font-family-asian") if tp.font_family_ea.is_none() => {
                let cleaned = clean_font_family(val);
                if !cleaned.is_empty() {
                    tp.font_family_ea = Some(cleaned);
                }
            }
            (ODF_STYLE_NS, "font-name-complex") => tp.font_family_cs = Some(resolve_font(val)),
            (ODF_STYLE_NS, "font-family-complex") if tp.font_family_cs.is_none() => {
                let cleaned = clean_font_family(val);
                if !cleaned.is_empty() {
                    tp.font_family_cs = Some(cleaned);
                }
            }
            (ODF_FO_NS, "font-size") => {
                tp.font_size_raw = Some(val.to_owned());
                tp.font_size_hp = parse_odf_length_half_points(val).map(|hp| hp.clamp(2, 1440));
            }
            (ODF_STYLE_NS, "font-size-complex") => {
                tp.font_size_cs_raw = Some(val.to_owned());
                tp.font_size_cs_hp = parse_odf_length_half_points(val).map(|hp| hp.clamp(2, 1440));
            }
            (ODF_FO_NS, "font-weight") => tp.bold = parse_odf_font_weight(val),
            (ODF_STYLE_NS, "font-weight-complex") => tp.bold_cs = parse_odf_font_weight(val),
            (ODF_FO_NS, "font-style") => tp.italic = parse_odf_font_style(val),
            (ODF_STYLE_NS, "font-style-complex") => tp.italic_cs = parse_odf_font_style(val),
            (ODF_STYLE_NS, "text-underline-style") => ul_style = Some(val),
            (ODF_STYLE_NS, "text-underline-type") => ul_type = Some(val),
            (ODF_STYLE_NS, "text-underline-width") => ul_width = Some(val),
            (ODF_STYLE_NS, "text-underline-mode") => ul_mode = Some(val),
            (ODF_STYLE_NS, "text-underline-color") => ul_color = Some(val),
            (ODF_STYLE_NS, "text-line-through-style") => lt_style = Some(val),
            (ODF_STYLE_NS, "text-line-through-type") => lt_type = Some(val),
            (ODF_STYLE_NS, "text-position") => tp.vert_align = parse_odf_text_position(val),
            (ODF_FO_NS, "color") => tp.color = odf_color_to_ooxml(val),
            (ODF_FO_NS, "background-color") => tp.highlight_or_bg = parse_odf_text_bg(val),
            (ODF_FO_NS, "text-transform") => {
                tp.all_caps = match val.trim() {
                    "uppercase" => Some(true),
                    "none" => Some(false),
                    _ => None,
                };
            }
            (ODF_FO_NS, "font-variant") => {
                tp.small_caps = match val.trim() {
                    "small-caps" => Some(true),
                    "normal" => Some(false),
                    _ => None,
                };
            }
            (ODF_FO_NS, "letter-spacing") => {
                tp.letter_spacing_twips = if val.trim().eq_ignore_ascii_case("normal") {
                    Some(0)
                } else {
                    parse_odf_length_twips(val)
                };
            }
            (ODF_FO_NS, "language") => lang_w = Some(val),
            (ODF_FO_NS, "country") => country_w = Some(val),
            (ODF_STYLE_NS, "language-asian") => lang_ea = Some(val),
            (ODF_STYLE_NS, "country-asian") => country_ea = Some(val),
            (ODF_STYLE_NS, "language-complex") => lang_cs = Some(val),
            (ODF_STYLE_NS, "country-complex") => country_cs = Some(val),
            (ODF_TEXT_NS, "display") => {
                tp.vanish = match val.trim() {
                    "none" => Some(true),
                    "true" | "condition" => Some(false),
                    _ => None,
                };
            }
            _ => {
                let _ = apply_hyphenation_attr(&mut hyph, ns, local, val, warnings);
            }
        }
    }

    if let Some(style) = ul_style {
        let color_hex = ul_color
            .filter(|c| !c.trim().eq_ignore_ascii_case("font-color"))
            .and_then(odf_color_to_ooxml)
            .filter(|c| c != "auto");
        let wml = odf_underline_to_ooxml(Some(style), ul_type, ul_width, ul_mode);
        tp.underline = Some(OdtUnderline {
            spec: crate::odt::units::ooxml_underline_to_odf(wml),
            color_hex,
        });
    }
    if let Some(style) = lt_style {
        tp.strike = if style.trim().eq_ignore_ascii_case("none") {
            Some(OdtStrike::None)
        } else if lt_type.is_some_and(|t| t.trim().eq_ignore_ascii_case("double")) {
            Some(OdtStrike::Double)
        } else {
            Some(OdtStrike::Single)
        };
    }

    tp.language = build_bcp47_tag(lang_w, country_w);
    tp.language_ea = build_bcp47_tag(lang_ea, country_ea);
    tp.language_cs = build_bcp47_tag(lang_cs, country_cs);
    (tp, hyph)
}

pub(super) fn parse_para_props(
    elem: &RawXmlElement,
    warnings: &mut Vec<ImportWarning>,
) -> OdtParaProps {
    let mut pp = OdtParaProps::default();
    let mut hyph = OdtHyphenationProps::default();
    let mut margin_all = None;
    let mut raw_line_height = None;
    let mut raw_line_at_least = None;
    let mut raw_line_spacing = None;

    for attr in &elem.attributes {
        let ns = attr.namespace.as_str();
        let local = attr.local_name.as_ref();
        let val = attr.value.as_ref();
        if apply_hyphenation_attr(&mut hyph, ns, local, val, warnings) {
            continue;
        }
        apply_para_attr(
            &mut pp,
            attr,
            &mut margin_all,
            &mut raw_line_height,
            &mut raw_line_at_least,
            &mut raw_line_spacing,
            warnings,
        );
    }
    pp.apply_hyphenation(&hyph);

    if let Some(all_twips) = margin_all {
        pp.space_before_twips.get_or_insert(all_twips);
        pp.space_after_twips.get_or_insert(all_twips);
        pp.indent_left_twips.get_or_insert(all_twips);
        pp.indent_right_twips.get_or_insert(all_twips);
    }
    pp.line_spacing = resolve_odf_line_spacing(
        raw_line_height.as_deref(),
        raw_line_at_least.as_deref(),
        raw_line_spacing.as_deref(),
    );

    for child in element_children(elem) {
        if child.namespace.as_str() != ODF_STYLE_NS {
            continue;
        }
        match child.local_name.as_ref() {
            "tab-stops" => pp.tab_stops = Some(parse_tab_stops(child)),
            "drop-cap" => pp.drop_cap = parse_drop_cap(child, warnings),
            _ => {}
        }
    }
    pp
}

pub(super) fn parse_drop_cap(
    elem: &RawXmlElement,
    warnings: &mut Vec<ImportWarning>,
) -> Option<OdtDropCap> {
    let lines = parse_drop_cap_lines(odf_attr(elem, ODF_STYLE_NS, "lines"), warnings);
    let (char_count, whole_word) =
        parse_drop_cap_length(odf_attr(elem, ODF_STYLE_NS, "length"), warnings);
    let distance_twips =
        parse_drop_cap_distance(odf_attr(elem, ODF_STYLE_NS, "distance"), warnings);
    let style_name = odf_attr(elem, ODF_STYLE_NS, "style-name")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Some(OdtDropCap {
        mode: OdtDropCapMode::Dropped,
        lines,
        char_count,
        whole_word,
        distance_twips,
        style_name,
        font_family: None,
    })
}

pub(super) fn parse_drop_cap_lines(raw: Option<&str>, warnings: &mut Vec<ImportWarning>) -> u8 {
    let Some(val) = raw else {
        return DropCapSpec::DEFAULT_LINES;
    };
    let min_v = i32::from(DropCapSpec::MIN_LINES);
    let max_v = i32::from(DropCapSpec::MAX_LINES);
    match val.trim().parse::<i32>() {
        Ok(v) if (min_v..=max_v).contains(&v) => v as u8,
        Ok(v) => {
            let clamped = v.clamp(min_v, max_v) as u8;
            push_style_warning(
                warnings,
                None,
                format!("clamped out-of-range ODT style:lines `{v}` to `{clamped}`"),
            );
            clamped
        }
        Err(_) => {
            push_style_warning(
                warnings,
                None,
                format!("ignored non-numeric ODT style:lines `{val}`"),
            );
            DropCapSpec::DEFAULT_LINES
        }
    }
}

pub(super) fn parse_drop_cap_length(
    raw: Option<&str>,
    warnings: &mut Vec<ImportWarning>,
) -> (u8, bool) {
    let Some(val) = raw else {
        return (DropCapSpec::MIN_CHARS, false);
    };
    let trimmed = val.trim();
    if trimmed.eq_ignore_ascii_case("word") {
        return (DropCapSpec::MIN_CHARS, true);
    }
    let min_v = i32::from(DropCapSpec::MIN_CHARS);
    let max_v = i32::from(DropCapSpec::MAX_CHARS);
    match trimmed.parse::<i32>() {
        Ok(v) if (min_v..=max_v).contains(&v) => (v as u8, false),
        Ok(v) => {
            let clamped = v.clamp(min_v, max_v) as u8;
            push_style_warning(
                warnings,
                None,
                format!("clamped out-of-range ODT style:length `{v}` to `{clamped}`"),
            );
            (clamped, false)
        }
        Err(_) => {
            push_style_warning(
                warnings,
                None,
                format!("ignored malformed ODT style:length `{val}`"),
            );
            (DropCapSpec::MIN_CHARS, false)
        }
    }
}

pub(super) fn parse_drop_cap_distance(raw: Option<&str>, warnings: &mut Vec<ImportWarning>) -> i32 {
    let Some(val) = raw else {
        return 0;
    };
    match parse_odf_length_twips(val) {
        Some(tw) if (0..=DropCapSpec::MAX_DISTANCE_TWIPS).contains(&tw) => tw,
        Some(tw) => {
            let clamped = tw.clamp(0, DropCapSpec::MAX_DISTANCE_TWIPS);
            push_style_warning(
                warnings,
                None,
                format!("clamped out-of-range ODT style:distance `{val}` to `{clamped}` twips"),
            );
            clamped
        }
        None => {
            push_style_warning(
                warnings,
                None,
                format!("ignored malformed ODT style:distance `{val}`"),
            );
            0
        }
    }
}

pub(super) fn apply_para_attr(
    pp: &mut OdtParaProps,
    attr: &RawXmlAttr,
    margin_all: &mut Option<i32>,
    raw_line_height: &mut Option<String>,
    raw_line_at_least: &mut Option<String>,
    raw_line_spacing: &mut Option<String>,
    warnings: &mut Vec<ImportWarning>,
) {
    let ns = attr.namespace.as_str();
    let local = attr.local_name.as_ref();
    let val = attr.value.as_ref();
    match (ns, local) {
        (ODF_FO_NS, "text-align") => pp.align = odf_align_to_ooxml(val),
        (ODF_FO_NS, "line-height") => *raw_line_height = Some(val.to_owned()),
        (ODF_STYLE_NS, "line-height-at-least") => *raw_line_at_least = Some(val.to_owned()),
        (ODF_STYLE_NS, "line-spacing") => *raw_line_spacing = Some(val.to_owned()),
        (ODF_FO_NS, "margin") => *margin_all = parse_odf_length_twips(val),
        (ODF_FO_NS, "margin-top") => pp.space_before_twips = parse_odf_length_twips(val),
        (ODF_FO_NS, "margin-bottom") => pp.space_after_twips = parse_odf_length_twips(val),
        (ODF_FO_NS, "margin-left") => pp.indent_left_twips = parse_odf_length_twips(val),
        (ODF_FO_NS, "margin-right") => pp.indent_right_twips = parse_odf_length_twips(val),
        (ODF_FO_NS, "text-indent") => pp.first_line_twips = parse_odf_length_twips(val),
        (ODF_FO_NS, "background-color") => pp.shading_hex = parse_odf_shading_hex(val),
        (ODF_FO_NS, "keep-with-next") => pp.keep_next = parse_odf_keep(val),
        (ODF_FO_NS, "keep-together") => pp.keep_lines = parse_odf_keep(val),
        (ODF_FO_NS, "break-before") => pp.break_before_page = parse_odf_page_break(val),
        (ODF_FO_NS, "break-after") => pp.break_after_page = parse_odf_page_break(val),
        (ODF_FO_NS, "widows") => pp.widows = parse_odf_widow_orphan(val),
        (ODF_FO_NS, "orphans") => pp.orphans = parse_odf_widow_orphan(val),
        (ODF_STYLE_NS, "writing-mode") => pp.bidi_rtl = parse_odf_writing_mode_rtl(val),
        (ODF_STYLE_NS, "page-number") => {
            pp.page_number_start = val.trim().parse::<u32>().ok().filter(|n| *n >= 1);
        }
        (ODF_STYLE_NS, "tab-stop-distance") => {
            pp.default_tab_stop_twips = parse_odf_length_twips(val);
        }
        (ODF_TEXT_NS, "number-lines") => match val.trim() {
            "false" => pp.suppress_line_numbers = Some(true),
            "true" => pp.suppress_line_numbers = Some(false),
            other => push_style_warning(
                warnings,
                None,
                format!("ignored invalid ODT text:number-lines `{other}`"),
            ),
        },
        _ => apply_border_attr(&mut pp.borders, ns, local, val),
    }
}

pub(super) fn parse_tab_stops(container: &RawXmlElement) -> Vec<OdtTabStop> {
    let mut tabs = Vec::new();
    for child in element_children(container) {
        if child.namespace.as_str() != ODF_STYLE_NS || child.local_name.as_ref() != "tab-stop" {
            continue;
        }
        let Some(pos) = odf_attr(child, ODF_STYLE_NS, "position").and_then(parse_odf_length_twips)
        else {
            continue;
        };
        let align = match odf_attr(child, ODF_STYLE_NS, "type").map(str::trim) {
            Some("center") => "center",
            Some("right") => "right",
            Some("char") => "decimal",
            _ => "left",
        };
        let leader = match odf_attr(child, ODF_STYLE_NS, "leader-style").map(str::trim) {
            Some("dotted") => Some("dot"),
            Some("dash") => Some("hyphen"),
            Some("solid") => Some("underscore"),
            Some("none") => Some("none"),
            _ => None,
        };
        tabs.push(OdtTabStop {
            pos_twips: pos,
            align,
            leader,
        });
    }
    tabs
}

pub(super) fn parse_table_props(elem: &RawXmlElement) -> OdtTableProps {
    let mut tp = OdtTableProps::default();
    for attr in &elem.attributes {
        let ns = attr.namespace.as_str();
        let local = attr.local_name.as_ref();
        let val = attr.value.as_ref();
        match (ns, local) {
            (ODF_STYLE_NS, "width") => tp.width_twips = parse_odf_length_twips(val),
            (ODF_STYLE_NS, "rel-width") => {
                if let Some(crate::odt::units::OdfLength::Percent(pct)) = parse_odf_length(val)
                    && pct > 0.0
                    && pct <= 500.0
                {
                    tp.rel_width_pct_50 = Some((pct * 50.0).round() as u32);
                }
            }
            ("urn:oasis:names:tc:opendocument:xmlns:table:1.0", "align") => {
                tp.align = match val.trim() {
                    "center" => Some("center"),
                    "right" => Some("right"),
                    "left" | "margins" => Some("left"),
                    _ => None,
                };
            }
            (ODF_FO_NS, "margin-left") => tp.margin_left_twips = parse_odf_length_twips(val),
            (ODF_FO_NS, "background-color") => tp.shading_hex = parse_odf_shading_hex(val),
            (ODF_FO_NS, "break-before") => tp.break_before_page = parse_odf_page_break(val),
            (ODF_FO_NS, "break-after") => tp.break_after_page = parse_odf_page_break(val),
            _ => apply_border_attr(&mut tp.borders, ns, local, val),
        }
    }
    tp
}

pub(super) fn parse_table_col_props(elem: &RawXmlElement) -> OdtTableColProps {
    let mut cp = OdtTableColProps::default();
    for attr in &elem.attributes {
        if attr.namespace.as_str() != ODF_STYLE_NS {
            continue;
        }
        match attr.local_name.as_ref() {
            "column-width" => cp.width_twips = parse_odf_length_twips(attr.value.as_ref()),
            "rel-column-width" => {
                let raw = attr.value.trim().trim_end_matches('*').trim();
                if let Ok(weight) = raw.parse::<f64>()
                    && weight.is_finite()
                    && weight > 0.0
                {
                    cp.rel_width = Some(weight);
                }
            }
            _ => {}
        }
    }
    cp
}

pub(super) fn parse_table_row_props(elem: &RawXmlElement) -> OdtTableRowProps {
    let mut rp = OdtTableRowProps::default();
    for attr in &elem.attributes {
        let ns = attr.namespace.as_str();
        let local = attr.local_name.as_ref();
        let val = attr.value.as_ref();
        match (ns, local) {
            (ODF_STYLE_NS, "row-height") => {
                if let Some(tw) = parse_odf_length_twips(val) {
                    rp.height_twips = Some(tw.max(0));
                    rp.height_is_exact = true;
                }
            }
            (ODF_STYLE_NS, "min-row-height") if rp.height_twips.is_none() => {
                if let Some(tw) = parse_odf_length_twips(val) {
                    rp.height_twips = Some(tw.max(0));
                    rp.height_is_exact = false;
                }
            }
            (ODF_FO_NS, "keep-together") => rp.cant_split = parse_odf_keep(val),
            (ODF_FO_NS, "background-color") => rp.shading_hex = parse_odf_shading_hex(val),
            _ => {}
        }
    }
    rp
}

pub(super) fn parse_table_cell_props(elem: &RawXmlElement) -> OdtTableCellProps {
    let mut cp = OdtTableCellProps::default();
    let mut pad_all = None;
    for attr in &elem.attributes {
        let ns = attr.namespace.as_str();
        let local = attr.local_name.as_ref();
        let val = attr.value.as_ref();
        match (ns, local) {
            (ODF_FO_NS, "padding") => pad_all = parse_odf_length_twips(val),
            (ODF_FO_NS, "padding-top") => cp.pad_top_twips = parse_odf_length_twips(val),
            (ODF_FO_NS, "padding-right") => cp.pad_right_twips = parse_odf_length_twips(val),
            (ODF_FO_NS, "padding-bottom") => cp.pad_bottom_twips = parse_odf_length_twips(val),
            (ODF_FO_NS, "padding-left") => cp.pad_left_twips = parse_odf_length_twips(val),
            (ODF_FO_NS, "background-color") => cp.shading_hex = parse_odf_shading_hex(val),
            (ODF_STYLE_NS, "vertical-align") => {
                cp.v_align = match val.trim() {
                    "top" => Some("top"),
                    "middle" => Some("center"),
                    "bottom" => Some("bottom"),
                    _ => None,
                };
            }
            (ODF_STYLE_NS, "writing-mode") => {
                if matches!(val.trim(), "tb-rl" | "tb") {
                    cp.text_direction = Some("tbRl");
                }
            }
            (ODF_LOEXT_NS, "writing-mode") => {
                if val.trim() == "bt-lr" {
                    cp.text_direction = Some("btLr");
                }
            }
            _ => apply_border_attr(&mut cp.borders, ns, local, val),
        }
    }
    if let Some(all) = pad_all {
        cp.pad_top_twips.get_or_insert(all);
        cp.pad_right_twips.get_or_insert(all);
        cp.pad_bottom_twips.get_or_insert(all);
        cp.pad_left_twips.get_or_insert(all);
    }
    cp
}

pub(super) fn parse_graphic_props(elem: &RawXmlElement) -> (OdtGraphicProps, GraphicSetFlags) {
    let mut gp = OdtGraphicProps::default();
    let mut flags = GraphicSetFlags::default();
    for attr in &elem.attributes {
        let ns = attr.namespace.as_str();
        let local = attr.local_name.as_ref();
        let val = attr.value.as_ref();
        match (ns, local) {
            (ODF_STYLE_NS, "wrap") => {
                flags.wrap = true;
                gp.wrap = match val.trim() {
                    "none" => OdtGraphicWrap::TopAndBottom,
                    "run-through" => OdtGraphicWrap::None,
                    "left" => OdtGraphicWrap::SquareLeft,
                    "right" => OdtGraphicWrap::SquareRight,
                    "biggest" => OdtGraphicWrap::SquareLargest,
                    _ => OdtGraphicWrap::SquareBothSides,
                };
            }
            (ODF_STYLE_NS, "run-through") => {
                flags.behind_doc = true;
                gp.behind_doc = val.trim() == "background";
            }
            (ODF_STYLE_NS, "horizontal-pos") => {
                gp.horiz_pos = match val.trim() {
                    "left" => Some("left"),
                    "center" => Some("center"),
                    "right" => Some("right"),
                    "inside" => Some("inside"),
                    "outside" => Some("outside"),
                    _ => None,
                };
            }
            (ODF_STYLE_NS, "horizontal-rel") => {
                flags.horiz_rel = true;
                gp.horiz_rel = match val.trim() {
                    "page" => "page",
                    "page-content" => "margin",
                    "page-start-margin" => "leftMargin",
                    "page-end-margin" => "rightMargin",
                    "char" => "character",
                    _ => "column",
                };
            }
            (ODF_STYLE_NS, "vertical-pos") => {
                gp.vert_pos = match val.trim() {
                    "top" => Some("top"),
                    "middle" => Some("center"),
                    "bottom" => Some("bottom"),
                    _ => None,
                };
            }
            (ODF_STYLE_NS, "vertical-rel") => {
                flags.vert_rel = true;
                gp.vert_rel = match val.trim() {
                    "page" => "page",
                    "page-content" => "margin",
                    "line" | "char" => "line",
                    _ => "paragraph",
                };
            }
            (ODF_FO_NS, "margin-top") => {
                if let Some(emu) = parse_nonneg_emu(val) {
                    flags.dist_top = true;
                    gp.dist_top_emu = emu;
                }
            }
            (ODF_FO_NS, "margin-bottom") => {
                if let Some(emu) = parse_nonneg_emu(val) {
                    flags.dist_bottom = true;
                    gp.dist_bottom_emu = emu;
                }
            }
            (ODF_FO_NS, "margin-left") => {
                if let Some(emu) = parse_nonneg_emu(val) {
                    flags.dist_left = true;
                    gp.dist_left_emu = emu;
                }
            }
            (ODF_FO_NS, "margin-right") => {
                if let Some(emu) = parse_nonneg_emu(val) {
                    flags.dist_right = true;
                    gp.dist_right_emu = emu;
                }
            }
            (ODF_FO_NS, "clip") => gp.clip = Some(val.to_owned()),
            (ODF_DRAW_NS, "image-opacity") => {
                gp.opacity_amt = odf_opacity_to_ooxml_alpha_mod(val);
            }
            _ => {}
        }
    }
    (gp, flags)
}

pub(super) fn parse_list_level_props(
    elem: &RawXmlElement,
    indent_left: &mut i32,
    hanging: &mut i32,
    suff: &mut &'static str,
) {
    if let Some(sb) = odf_attr(elem, ODF_TEXT_NS, "space-before").and_then(parse_odf_length_twips) {
        let label_w = odf_attr(elem, ODF_TEXT_NS, "min-label-width")
            .and_then(parse_odf_length_twips)
            .unwrap_or(360)
            .max(0);
        *indent_left = sb.saturating_add(label_w);
        *hanging = label_w;
    }
    for child in element_children(elem) {
        if child.namespace.as_str() == ODF_STYLE_NS
            && child.local_name.as_ref() == "list-level-label-alignment"
        {
            if let Some(ml) =
                odf_attr(child, ODF_FO_NS, "margin-left").and_then(parse_odf_length_twips)
            {
                *indent_left = ml;
            }
            if let Some(ti) =
                odf_attr(child, ODF_FO_NS, "text-indent").and_then(parse_odf_length_twips)
                && ti < 0
            {
                *hanging = ti.saturating_neg();
            }
            if let Some(followed) = odf_attr(child, ODF_TEXT_NS, "label-followed-by") {
                *suff = match followed.trim() {
                    "space" => "space",
                    "nothing" => "nothing",
                    _ => "tab",
                };
            }
        }
    }
}
