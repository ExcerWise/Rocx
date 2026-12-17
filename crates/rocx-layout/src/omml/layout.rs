use super::{
    Affine, Arc, HighlightColor, MAX_MATH_DEPTH, MAX_MATH_NODES, MathBudget, MathFontMetrics,
    MathLayoutBox, MathRunStyle, MathScriptKind, NodeId, OmmlLayoutContext, OmmlParaAlign,
    OmmlParaResult, OoxmlElement, OoxmlNode, PartId, Rect, ResolvedRunStyle, RgbColor, SubMathBox,
    TextMeasurer, UnderlineStyle, XmlNamespace, collect_text_only, find_omml_child,
    font_size_for_level, is_omml_property_tag, last_glyph_italic_correction, layout_accent,
    layout_bar, layout_border_box, layout_child_e, layout_delimiter, layout_eq_arr, layout_func,
    layout_group_chr, layout_lim, layout_matrix, layout_nary, layout_phantom, layout_radical,
    leaf_placeholder_box, level_math_metrics, omml_on_off, omml_val_attr, parse_omath_para_align,
    shape_math_text_box, shape_math_text_box_with_family,
};

/// Checks if an element is an OMML math paragraph or inline math root.
pub(crate) fn is_omml_root(el: &OoxmlElement) -> bool {
    el.namespace == XmlNamespace::Omml && matches!(el.local_name.as_ref(), "oMath" | "oMathPara")
}

/// Layouts `<m:oMathPara>` or `<m:oMath>` into a localized [`MathLayoutBox`].
pub(crate) fn layout_omml_root(root: &OoxmlElement, ctx: OmmlLayoutContext<'_>) -> OmmlParaResult {
    let mut budget = MathBudget { visited_nodes: 0 };
    let default_color = ctx.base_style.color.unwrap_or(RgbColor::new(0, 0, 0));
    if root.local_name.as_ref() == "oMathPara" {
        let align = parse_omath_para_align(root);
        let mut combined = SubMathBox::default();
        let mut pen_x = 0.0_f64;
        for child in &root.children {
            if let OoxmlNode::Element(ce) = child
                && ce.local_name.as_ref() == "oMath"
            {
                let sub = layout_omml_children(ce, ctx, 0, 0, &mut budget);
                let w = sub.width;
                combined.append_at(sub, pen_x, 0.0);
                pen_x += w;
            }
        }
        combined.width = pen_x;
        OmmlParaResult {
            align,
            math: combined.into_math_layout_box(default_color),
        }
    } else {
        let sub = layout_omml_children(root, ctx, 0, 0, &mut budget);
        OmmlParaResult {
            align: OmmlParaAlign::Left,
            math: sub.into_math_layout_box(default_color),
        }
    }
}

/// Layouts `<m:oMathPara>` or `<m:oMath>` into an isolated [`MathLayoutBox`] for live UI previews.
#[must_use]
pub fn layout_omml_preview(
    root: &OoxmlElement,
    part_id: &PartId,
    base_style: &ResolvedRunStyle,
    measurer: &dyn TextMeasurer,
) -> MathLayoutBox {
    let ctx = OmmlLayoutContext {
        part_id,
        paragraph_id: NodeId(1),
        utf16_offset: 0,
        base_style,
        measurer,
    };
    layout_omml_root(root, ctx).math
}

/// Shifts all coordinates inside [`MathLayoutBox`] by `(dx, dy)` in page points.
pub(crate) fn shift_math_layout_box(math: &mut MathLayoutBox, dx: f64, dy: f64) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    math.rect = Rect::new(
        math.rect.x0 + dx,
        math.rect.y0 + dy,
        math.rect.x1 + dx,
        math.rect.y1 + dy,
    );
    math.baseline_y_pt += dy;
    for r in Arc::make_mut(&mut math.runs) {
        r.x_pt += dx;
        r.baseline_y_pt += dy;
        for g in Arc::make_mut(&mut r.glyphs) {
            g.x_pt += dx as f32;
            g.y_pt += dy as f32;
        }
    }
    for rule in Arc::make_mut(&mut math.rules) {
        *rule = Rect::new(rule.x0 + dx, rule.y0 + dy, rule.x1 + dx, rule.y1 + dy);
    }
    for path in Arc::make_mut(&mut math.paths) {
        path.apply_affine(Affine::translate((dx, dy)));
    }
    for sh in Arc::make_mut(&mut math.shadings) {
        sh.rect = Rect::new(
            sh.rect.x0 + dx,
            sh.rect.y0 + dy,
            sh.rect.x1 + dx,
            sh.rect.y1 + dy,
        );
    }
}

pub(super) fn layout_omml_children(
    container: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    if depth >= MAX_MATH_DEPTH || budget.visited_nodes >= MAX_MATH_NODES {
        return leaf_placeholder_box(font_size_for_level(ctx, script_level));
    }
    let mut seq = SubMathBox::default();
    let mut pen_x = 0.0_f64;
    for child in &container.children {
        if let OoxmlNode::Element(ce) = child {
            if is_omml_property_tag(ce.local_name.as_ref()) {
                continue;
            }
            let sub = layout_omml_node(ce, ctx, depth + 1, script_level, budget);
            let w = sub.width;
            seq.append_at(sub, pen_x, 0.0);
            pen_x += w;
        }
    }
    seq.width = pen_x;
    seq
}

pub(super) fn layout_omml_node(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    budget.visited_nodes += 1;
    if depth >= MAX_MATH_DEPTH || budget.visited_nodes >= MAX_MATH_NODES {
        return leaf_placeholder_box(font_size_for_level(ctx, script_level));
    }
    match el.local_name.as_ref() {
        "r" => layout_math_run(el, ctx, script_level),
        "t" => {
            let txt = collect_text_only(el);
            shape_math_text_box(&txt, ctx, script_level, 1.0, MathRunStyle::upright())
        }
        "f" => layout_fraction(el, ctx, depth, script_level, budget),
        "sSup" => layout_sup(el, ctx, depth, script_level, budget),
        "sSub" => layout_sub(el, ctx, depth, script_level, budget),
        "sSubSup" => layout_subsup(el, ctx, depth, script_level, budget),
        "sPre" => layout_prescript(el, ctx, depth, script_level, budget),
        "rad" => layout_radical(el, ctx, depth, script_level, budget),
        "d" => layout_delimiter(el, ctx, depth, script_level, budget),
        "nary" => layout_nary(el, ctx, depth, script_level, budget),
        "m" => layout_matrix(el, ctx, depth, script_level, budget),
        "acc" => layout_accent(el, ctx, depth, script_level, budget),
        "bar" => layout_bar(el, ctx, depth, script_level, budget),
        "eqArr" => layout_eq_arr(el, ctx, depth, script_level, budget),
        "func" => layout_func(el, ctx, depth, script_level, budget),
        "limLow" => layout_lim(el, ctx, depth, script_level, budget, false),
        "limUpp" => layout_lim(el, ctx, depth, script_level, budget, true),
        "groupChr" => layout_group_chr(el, ctx, depth, script_level, budget),
        "borderBox" => layout_border_box(el, ctx, depth, script_level, budget),
        "phant" => layout_phantom(el, ctx, depth, script_level, budget),
        "box" | "e" | "num" | "den" | "sup" | "sub" | "deg" | "fName" | "lim" | "oMath" => {
            layout_omml_children(el, ctx, depth, script_level, budget)
        }
        _ => layout_omml_children(el, ctx, depth, script_level, budget),
    }
}

pub(super) fn parse_math_rpr_style(rpr: &OoxmlElement, style: &mut MathRunStyle) {
    if find_omml_child(rpr, "nor").is_some_and(omml_on_off) {
        style.italic = false;
        style.allow_base_italic = false;
        style.normal_text = true;
    }
    if find_omml_child(rpr, "lit").is_some_and(omml_on_off) {
        style.italic = false;
        style.allow_base_italic = false;
    }
    if let Some(scr) = find_omml_child(rpr, "scr").and_then(omml_val_attr) {
        match scr.trim() {
            "double-struck" => {
                style.script = MathScriptKind::DoubleStruck;
                style.bold = true;
                style.italic = false;
                style.allow_base_italic = false;
            }
            "script" => {
                style.script = MathScriptKind::Script;
                style.italic = true;
            }
            "sans-serif" => {
                style.script = MathScriptKind::SansSerif;
                style.italic = false;
                style.allow_base_italic = false;
            }
            "monospace" => {
                style.script = MathScriptKind::Monospace;
                style.italic = false;
                style.allow_base_italic = false;
            }
            "fraktur" => {
                style.script = MathScriptKind::Fraktur;
                style.italic = false;
                style.allow_base_italic = false;
            }
            _ => {}
        }
    }
    if let Some(sty) = find_omml_child(rpr, "sty").and_then(omml_val_attr) {
        match sty.trim() {
            "p" => {
                style.italic = false;
                style.allow_base_italic = false;
            }
            "b" => {
                style.bold = true;
                style.italic = false;
                style.allow_base_italic = false;
            }
            "i" => {
                style.italic = true;
            }
            "bi" => {
                style.bold = true;
                style.italic = true;
            }
            _ => {}
        }
    }
}

pub(super) fn wml_attr<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

pub(super) fn wml_on_off(el: &OoxmlElement) -> bool {
    match wml_attr(el, "val").map(str::trim) {
        None => true,
        Some(v) => {
            v.eq_ignore_ascii_case("1")
                || v.eq_ignore_ascii_case("true")
                || v.eq_ignore_ascii_case("on")
        }
    }
}

pub(super) fn parse_wml_rpr_overrides(
    rpr: &OoxmlElement,
    style: &mut MathRunStyle,
    font_family_buf: &mut Option<String>,
) {
    for child in &rpr.children {
        let Some(prop) = child.as_element() else {
            continue;
        };
        match prop.local_name.as_ref() {
            "color" => {
                if let Some(val) = wml_attr(prop, "val").map(str::trim) {
                    if val.eq_ignore_ascii_case("auto") {
                        style.color_override = Some(RgbColor::new(0, 0, 0));
                    } else if let Some(rgb) = RgbColor::from_hex(val) {
                        style.color_override = Some(rgb);
                    }
                }
            }
            "sz" | "szCs" => {
                if let Some(hp) = wml_attr(prop, "val").and_then(|v| v.trim().parse::<u32>().ok())
                    && hp > 0
                {
                    style.font_size_pt_override = Some((f64::from(hp) * 0.5) as f32);
                }
            }
            "highlight" => {
                if let Some(val) = wml_attr(prop, "val") {
                    style.highlight_color = HighlightColor::from_wml(val.trim()).to_rgb();
                }
            }
            "shd" => {
                if style.highlight_color.is_none()
                    && let Some(fill) = wml_attr(prop, "fill").map(str::trim)
                    && !fill.eq_ignore_ascii_case("auto")
                {
                    style.highlight_color = RgbColor::from_hex(fill);
                }
            }
            "b" | "bCs" => {
                style.explicit_wml_bold = Some(wml_on_off(prop));
            }
            "i" | "iCs" => {
                style.explicit_wml_italic = Some(wml_on_off(prop));
            }
            "u" => {
                let variant = wml_attr(prop, "val")
                    .map(|v| UnderlineStyle::from_wml(v.trim()))
                    .unwrap_or(UnderlineStyle::Single);
                if variant == UnderlineStyle::None {
                    style.underline = Some(UnderlineStyle::None);
                    style.underline_color = None;
                } else {
                    style.underline = Some(variant);
                    style.underline_color = wml_attr(prop, "color").and_then(RgbColor::from_hex);
                }
            }
            "strike" => style.strike = wml_on_off(prop),
            "dstrike" => style.double_strike = wml_on_off(prop),
            "rFonts" => {
                if let Some(fam) = wml_attr(prop, "ascii")
                    .or_else(|| wml_attr(prop, "hAnsi"))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    *font_family_buf = Some(fam.to_owned());
                }
            }
            _ => {}
        }
    }
}

pub(super) fn layout_math_run(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    script_level: usize,
) -> SubMathBox {
    let mut txt = String::new();
    let mut style = MathRunStyle::default_math();
    let mut has_m_rpr = false;
    let mut font_family_override: Option<String> = None;
    for child in &el.children {
        let OoxmlNode::Element(ce) = child else {
            continue;
        };
        if ce.namespace == XmlNamespace::Wml && ce.local_name.as_ref() == "rPr" {
            parse_wml_rpr_overrides(ce, &mut style, &mut font_family_override);
            continue;
        }
        match ce.local_name.as_ref() {
            "t" => txt.push_str(&collect_text_only(ce)),
            "rPr" => {
                has_m_rpr = true;
                parse_math_rpr_style(ce, &mut style);
            }
            _ => {}
        }
    }
    if let Some(w_bold) = style.explicit_wml_bold {
        style.bold = w_bold;
    }
    if let Some(w_italic) = style.explicit_wml_italic
        && (!has_m_rpr || (!style.normal_text && style.script == MathScriptKind::Default))
    {
        style.italic = w_italic;
        style.allow_base_italic = w_italic;
    }
    shape_math_text_box_with_family(
        &txt,
        ctx,
        script_level,
        1.0,
        style,
        font_family_override.as_deref(),
    )
}

pub(super) fn layout_fraction(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let metrics = level_math_metrics(ctx, script_level);
    let em = metrics.size_pt;
    let f_type = find_omml_child(el, "fPr")
        .and_then(|pr| find_omml_child(pr, "type"))
        .and_then(omml_val_attr)
        .unwrap_or("bar");

    let num = find_omml_child(el, "num")
        .map(|c| layout_omml_children(c, ctx, depth, script_level, budget))
        .unwrap_or_default();
    let den = find_omml_child(el, "den")
        .map(|c| layout_omml_children(c, ctx, depth, script_level, budget))
        .unwrap_or_default();

    if matches!(f_type, "lin" | "skw") {
        let slash = shape_math_text_box("/", ctx, script_level, 1.0, MathRunStyle::upright());
        let mut out = SubMathBox::default();
        let y_num = if f_type == "skw" {
            -(metrics.skewed_fraction_vertical_gap_pt.max(0.18 * em))
        } else {
            0.0
        };
        let y_den = if f_type == "skw" {
            metrics.skewed_fraction_vertical_gap_pt.max(0.15 * em)
        } else {
            0.0
        };
        let h_gap = if f_type == "skw" && metrics.has_math_table {
            metrics.skewed_fraction_horizontal_gap_pt * 0.25
        } else {
            0.0
        };
        let w_num = num.width;
        let w_slash = slash.width;
        let w_den = den.width;
        out.append_at(num, 0.0, y_num);
        out.append_at(slash, w_num + h_gap, 0.0);
        out.append_at(den, w_num + w_slash + 2.0 * h_gap, y_den);
        out.width = w_num + w_slash + w_den + 2.0 * h_gap;
        return out;
    }

    let is_no_bar = f_type == "noBar";
    let axis_y = -metrics.axis_height_pt;
    let bar_h = if is_no_bar {
        0.0
    } else {
        metrics.fraction_rule_thickness_pt.max(0.6)
    };
    let num_gap = if is_no_bar {
        (0.12 * em).max(1.0)
    } else {
        metrics.fraction_num_display_style_gap_min_pt.max(1.2)
    };
    let den_gap = if is_no_bar {
        (0.12 * em).max(1.0)
    } else {
        metrics.fraction_denom_display_style_gap_min_pt.max(1.2)
    };
    let inner_w = num.width.max(den.width) + 2.0;

    let num_dx = 0.5 * (inner_w - num.width);
    let mut num_dy = axis_y - 0.5 * bar_h - num_gap - num.descent;
    if metrics.has_math_table && !is_no_bar {
        num_dy = num_dy.min(-metrics.fraction_numerator_display_style_shift_up_pt);
    }
    let den_dx = 0.5 * (inner_w - den.width);
    let mut den_dy = axis_y + 0.5 * bar_h + den_gap + den.ascent;
    if metrics.has_math_table && !is_no_bar {
        den_dy = den_dy.max(metrics.fraction_denominator_display_style_shift_down_pt);
    }

    let mut out = SubMathBox {
        width: inner_w + 2.0,
        ascent: (0.8 * em).max(-(num_dy - num.ascent)),
        descent: (0.2 * em).max(den_dy + den.descent),
        ..SubMathBox::default()
    };
    out.append_at(num, 1.0 + num_dx, num_dy);
    out.append_at(den, 1.0 + den_dx, den_dy);
    if !is_no_bar {
        out.rules.push(Rect::new(
            1.0,
            axis_y - 0.5 * bar_h,
            1.0 + inner_w,
            axis_y + 0.5 * bar_h,
        ));
    }
    out
}

pub(super) fn layout_sup(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let metrics = level_math_metrics(ctx, script_level);
    let em = metrics.size_pt;
    let base = layout_child_e(el, ctx, depth, script_level, budget);
    let sup = find_omml_child(el, "sup")
        .map(|s| layout_omml_children(s, ctx, depth, script_level + 1, budget))
        .unwrap_or_default();

    let ic = last_glyph_italic_correction(ctx, &base);
    let after = if metrics.has_math_table {
        metrics.space_after_script_pt.max(0.4)
    } else {
        0.6
    };
    let shift_up = metrics
        .superscript_shift_up_pt
        .max(base.ascent - 0.45 * em)
        .max(0.3 * em);
    let sup_x = base.width + ic;
    let mut out = SubMathBox {
        width: sup_x + sup.width + after,
        ascent: base.ascent,
        descent: base.descent,
        ..SubMathBox::default()
    };
    out.append_at(base, 0.0, 0.0);
    out.append_at(sup, sup_x, -shift_up);
    out
}

pub(super) fn layout_sub(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let metrics = level_math_metrics(ctx, script_level);
    let base = layout_child_e(el, ctx, depth, script_level, budget);
    let sub = find_omml_child(el, "sub")
        .map(|s| layout_omml_children(s, ctx, depth, script_level + 1, budget))
        .unwrap_or_default();

    let after = if metrics.has_math_table {
        metrics.space_after_script_pt.max(0.4)
    } else {
        0.6
    };
    let shift_dn = metrics.subscript_shift_down_pt.max(sub.ascent * 0.45);
    let mut out = SubMathBox {
        width: base.width + sub.width + after,
        ascent: base.ascent,
        descent: base.descent,
        ..SubMathBox::default()
    };
    let sub_x = base.width;
    out.append_at(base, 0.0, 0.0);
    out.append_at(sub, sub_x, shift_dn);
    out
}

pub(super) fn layout_subsup(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let metrics = level_math_metrics(ctx, script_level);
    let base = layout_child_e(el, ctx, depth, script_level, budget);
    let sub = find_omml_child(el, "sub")
        .map(|s| layout_omml_children(s, ctx, depth, script_level + 1, budget))
        .unwrap_or_default();
    let sup = find_omml_child(el, "sup")
        .map(|s| layout_omml_children(s, ctx, depth, script_level + 1, budget))
        .unwrap_or_default();

    let ic = last_glyph_italic_correction(ctx, &base);
    let (shift_up, shift_dn) = solve_subsup_offsets(&metrics, base.ascent, &sub, &sup);
    let script_w = sub.width.max(ic + sup.width);
    let after = if metrics.has_math_table {
        metrics.space_after_script_pt.max(0.4)
    } else {
        0.6
    };
    let mut out = SubMathBox {
        width: base.width + script_w + after,
        ascent: base.ascent,
        descent: base.descent,
        ..SubMathBox::default()
    };
    let sx = base.width;
    out.append_at(base, 0.0, 0.0);
    out.append_at(sup, sx + ic, -shift_up);
    out.append_at(sub, sx, shift_dn);
    out
}

pub(super) fn layout_prescript(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let metrics = level_math_metrics(ctx, script_level);
    let base = layout_child_e(el, ctx, depth, script_level, budget);
    let sub = find_omml_child(el, "sub")
        .map(|s| layout_omml_children(s, ctx, depth, script_level + 1, budget))
        .unwrap_or_default();
    let sup = find_omml_child(el, "sup")
        .map(|s| layout_omml_children(s, ctx, depth, script_level + 1, budget))
        .unwrap_or_default();

    let (shift_up, shift_dn) = solve_subsup_offsets(&metrics, base.ascent, &sub, &sup);
    let script_w = sub.width.max(sup.width);
    let mut out = SubMathBox {
        width: script_w + base.width + 0.6,
        ascent: base.ascent,
        descent: base.descent,
        ..SubMathBox::default()
    };
    let sup_dx = script_w - sup.width;
    let sub_dx = script_w - sub.width;
    out.append_at(sup, sup_dx, -shift_up);
    out.append_at(sub, sub_dx, shift_dn);
    out.append_at(base, script_w, 0.0);
    out
}

pub(super) fn solve_subsup_offsets(
    metrics: &MathFontMetrics,
    base_asc: f64,
    sub: &SubMathBox,
    sup: &SubMathBox,
) -> (f64, f64) {
    let em = metrics.size_pt;
    let mut shift_up = metrics.superscript_shift_up_pt.max(base_asc - 0.45 * em);
    let mut shift_dn = metrics.subscript_shift_down_pt.max(sub.ascent * 0.45);
    let sup_bot = -shift_up + sup.descent;
    let sub_top = shift_dn - sub.ascent;
    let min_gap = metrics.sub_superscript_gap_min_pt;
    if sup_bot + min_gap > sub_top {
        let extra = 0.5 * (sup_bot + min_gap - sub_top);
        shift_up += extra;
        shift_dn += extra;
    }
    (shift_up, shift_dn)
}
