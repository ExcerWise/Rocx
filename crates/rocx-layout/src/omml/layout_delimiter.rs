use super::{
    BezPath, DelimiterPlacement, EqArrBaseJc, EqArrProps, MathBudget, MathFontMetrics,
    MathRunStyle, MatrixCellAlign, OmmlLayoutContext, OoxmlElement, OoxmlNode, Rect, SubMathBox,
    base_top_accent_x, em_for_level, find_omml_child, layout_child_e, layout_omml_children,
    level_math_metrics, omml_on_off, omml_val_attr, shape_math_text_box,
    try_emit_stretched_vertical,
};

pub(super) fn layout_radical(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let metrics = level_math_metrics(ctx, script_level);
    let em = metrics.size_pt;
    let deg_hide = find_omml_child(el, "radPr")
        .and_then(|pr| find_omml_child(pr, "degHide"))
        .is_some_and(omml_on_off);
    let deg = if deg_hide {
        None
    } else {
        find_omml_child(el, "deg")
            .map(|d| layout_omml_children(d, ctx, depth, script_level + 1, budget))
            .filter(|d| d.width > 0.0 || !d.runs.is_empty())
    };
    let e = layout_child_e(el, ctx, depth, script_level, budget);

    let bar_h = metrics.radical_rule_thickness_pt.max(0.6);
    let top_pad = metrics.radical_display_style_vertical_gap_pt.max(1.5);
    let extra_asc = if metrics.has_math_table {
        metrics.radical_extra_ascender_pt.max(0.0)
    } else {
        0.0
    };
    let deg_w = deg.as_ref().map_or(0.0, |d| d.width);
    let top_y = -(e.ascent + top_pad);
    let bot_y = e.descent.max(0.1 * em);
    let target_h = (bot_y - top_y + bar_h).max(em);

    let stretched = if metrics.has_math_table {
        try_emit_stretched_vertical('√', ctx, script_level, &metrics, -top_y, bot_y)
    } else {
        None
    };

    if let Some((mut rad_box, rad_w)) = stretched {
        let deg_before = if deg.is_some() {
            metrics.radical_kern_before_degree_pt.max(0.0)
        } else {
            0.0
        };
        let deg_after = if deg.is_some() {
            metrics.radical_kern_after_degree_pt
        } else {
            0.0
        };
        let rad_x = (deg_before + deg_w + deg_after).max(0.0);
        let vinc_x0 = rad_x + rad_w;
        let vinc_x1 = vinc_x0 + e.width + 2.0;
        let mut out = SubMathBox {
            width: vinc_x1 + 0.5,
            ascent: (e.ascent + top_pad + bar_h + extra_asc).max(0.8 * em),
            descent: bot_y,
            ..SubMathBox::default()
        };
        rad_box.shift(rad_x, 0.0);
        out.runs.extend(rad_box.runs);
        out.rules
            .push(Rect::new(vinc_x0, top_y, vinc_x1, top_y + bar_h));
        if let Some(d_box) = deg {
            let deg_dy = -(target_h * metrics.radical_degree_bottom_raise_percent - bot_y);
            out.append_at(d_box, deg_before, deg_dy.min(-0.2 * em));
        }
        out.append_at(e, vinc_x0 + 1.0, 0.0);
        return out;
    }

    let hook_w = (0.45 * em).max(4.0);
    let rad_x = deg_w + hook_w;

    let mut path = BezPath::new();
    let mid_y = 0.45 * (top_y + bot_y);
    path.move_to((deg_w, mid_y));
    path.line_to((deg_w + 0.35 * hook_w, mid_y - 0.1 * em));
    path.line_to((deg_w + 0.65 * hook_w, bot_y));
    path.line_to((rad_x, top_y));
    path.line_to((rad_x + e.width + 2.0, top_y));

    let mut out = SubMathBox {
        width: rad_x + e.width + 2.5,
        ascent: (e.ascent + top_pad + bar_h + extra_asc).max(0.8 * em),
        descent: bot_y,
        ..SubMathBox::default()
    };
    out.paths.push(path);
    out.rules.push(Rect::new(
        rad_x,
        top_y,
        rad_x + e.width + 2.0,
        top_y + bar_h,
    ));
    if let Some(d_box) = deg {
        let deg_dy = -(0.5 * (e.ascent + top_pad)) - d_box.descent * 0.5;
        out.append_at(d_box, 0.0, deg_dy);
    }
    out.append_at(e, rad_x + 1.0, 0.0);
    out
}

pub(super) fn layout_delimiter(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let metrics = level_math_metrics(ctx, script_level);
    let em = metrics.size_pt;
    let pr = find_omml_child(el, "dPr");
    let beg_chr = pr
        .and_then(|p| find_omml_child(p, "begChr"))
        .and_then(omml_val_attr)
        .unwrap_or("(");
    let end_chr = pr
        .and_then(|p| find_omml_child(p, "endChr"))
        .and_then(omml_val_attr)
        .unwrap_or(")");
    let sep_chr = pr
        .and_then(|p| find_omml_child(p, "sepChr"))
        .and_then(omml_val_attr)
        .unwrap_or("|");
    let grow = pr
        .and_then(|p| find_omml_child(p, "grow"))
        .map(omml_on_off)
        .unwrap_or(true);
    let match_bounds = pr
        .and_then(|p| find_omml_child(p, "shp"))
        .and_then(omml_val_attr)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("match"));

    let mut children = Vec::new();
    for ch in &el.children {
        if let OoxmlNode::Element(ce) = ch
            && ce.local_name.as_ref() == "e"
        {
            children.push(layout_omml_children(ce, ctx, depth, script_level, budget));
        }
    }
    let child_asc = children.iter().map(|c| c.ascent).fold(0.75 * em, f64::max);
    let child_desc = children.iter().map(|c| c.descent).fold(0.2 * em, f64::max);

    let (delim_asc, delim_desc) = if !grow {
        (0.75 * em, 0.2 * em)
    } else if match_bounds {
        (child_asc, child_desc)
    } else {
        let axis_y = -metrics.axis_height_pt;
        let top_dist = (child_asc + axis_y).max(0.0);
        let bot_dist = (child_desc - axis_y).max(0.0);
        let half_span = top_dist.max(bot_dist);
        (
            (half_span - axis_y).max(child_asc),
            (half_span + axis_y).max(child_desc),
        )
    };

    let mut inner = SubMathBox::default();
    let mut pen_x = 0.0_f64;
    for (idx, item) in children.into_iter().enumerate() {
        if idx > 0 && !sep_chr.is_empty() {
            let sep_w = emit_delimiter_glyph_or_path(
                sep_chr,
                &mut inner,
                ctx,
                DelimiterPlacement {
                    script_level,
                    x: pen_x,
                    asc: delim_asc,
                    desc: delim_desc,
                    grow,
                },
                &metrics,
            );
            pen_x += sep_w;
        }
        let w = item.width;
        inner.append_at(item, pen_x, 0.0);
        pen_x += w;
    }

    let mut out = SubMathBox::default();
    let left_w = emit_delimiter_glyph_or_path(
        beg_chr,
        &mut out,
        ctx,
        DelimiterPlacement {
            script_level,
            x: 0.0,
            asc: delim_asc,
            desc: delim_desc,
            grow,
        },
        &metrics,
    );
    out.append_at(inner, left_w, 0.0);
    let inner_pad = if grow
        && !beg_chr.is_empty()
        && !end_chr.is_empty()
        && delim_asc + delim_desc > metrics.delimited_sub_formula_min_height_pt
    {
        0.5
    } else {
        0.0
    };
    let right_w = emit_delimiter_glyph_or_path(
        end_chr,
        &mut out,
        ctx,
        DelimiterPlacement {
            script_level,
            x: left_w + pen_x + inner_pad,
            asc: delim_asc,
            desc: delim_desc,
            grow,
        },
        &metrics,
    );
    out.width = left_w + pen_x + inner_pad + right_w;
    out.ascent = out
        .ascent
        .max(child_asc)
        .max(if grow { delim_asc } else { 0.0 });
    out.descent = out
        .descent
        .max(child_desc)
        .max(if grow { delim_desc } else { 0.0 });
    out
}

pub(super) fn emit_delimiter_glyph_or_path(
    delim: &str,
    out: &mut SubMathBox,
    ctx: OmmlLayoutContext<'_>,
    pos: DelimiterPlacement,
    metrics: &MathFontMetrics,
) -> f64 {
    if delim.is_empty() {
        return 0.0;
    }
    let (script_level, x, asc, desc) = (pos.script_level, pos.x, pos.asc, pos.desc);
    let em = metrics.size_pt;
    let total_h = asc + desc;
    if !pos.grow || total_h <= metrics.delimited_sub_formula_min_height_pt {
        let box_d = shape_math_text_box(delim, ctx, script_level, 1.0, MathRunStyle::upright());
        let w = box_d.width;
        out.append_at(box_d, x, 0.0);
        return w;
    }
    if metrics.has_math_table
        && let Some(first_ch) = delim.chars().next()
        && delim.chars().count() == 1
        && let Some((glyph_box, w)) =
            try_emit_stretched_vertical(first_ch, ctx, script_level, metrics, asc, desc)
    {
        out.append_at(glyph_box, x, 0.0);
        return w;
    }
    let delim_w = (0.38 * em).max(4.0);
    let y0 = -asc;
    let y1 = desc;
    let mid_y = 0.5 * (y0 + y1);
    let mut path = BezPath::new();
    match delim {
        "(" => {
            path.move_to((x + delim_w, y0));
            path.quad_to((x + 0.1 * delim_w, mid_y), (x + delim_w, y1));
        }
        ")" => {
            path.move_to((x, y0));
            path.quad_to((x + 0.9 * delim_w, mid_y), (x, y1));
        }
        "[" => {
            path.move_to((x + delim_w, y0));
            path.line_to((x + 0.25 * delim_w, y0));
            path.line_to((x + 0.25 * delim_w, y1));
            path.line_to((x + delim_w, y1));
        }
        "]" => {
            path.move_to((x, y0));
            path.line_to((x + 0.75 * delim_w, y0));
            path.line_to((x + 0.75 * delim_w, y1));
            path.line_to((x, y1));
        }
        "{" => {
            path.move_to((x + delim_w, y0));
            path.line_to((x + 0.55 * delim_w, y0));
            path.line_to((x + 0.55 * delim_w, mid_y - 2.0));
            path.line_to((x + 0.1 * delim_w, mid_y));
            path.line_to((x + 0.55 * delim_w, mid_y + 2.0));
            path.line_to((x + 0.55 * delim_w, y1));
            path.line_to((x + delim_w, y1));
        }
        "}" => {
            path.move_to((x, y0));
            path.line_to((x + 0.45 * delim_w, y0));
            path.line_to((x + 0.45 * delim_w, mid_y - 2.0));
            path.line_to((x + 0.9 * delim_w, mid_y));
            path.line_to((x + 0.45 * delim_w, mid_y + 2.0));
            path.line_to((x + 0.45 * delim_w, y1));
            path.line_to((x, y1));
        }
        "‖" => {
            path.move_to((x + 0.3 * delim_w, y0));
            path.line_to((x + 0.3 * delim_w, y1));
            path.move_to((x + 0.7 * delim_w, y0));
            path.line_to((x + 0.7 * delim_w, y1));
        }
        "⟨" => {
            path.move_to((x + delim_w, y0));
            path.line_to((x + 0.2 * delim_w, mid_y));
            path.line_to((x + delim_w, y1));
        }
        "⟩" => {
            path.move_to((x, y0));
            path.line_to((x + 0.8 * delim_w, mid_y));
            path.line_to((x, y1));
        }
        _ => {
            path.move_to((x + 0.5 * delim_w, y0));
            path.line_to((x + 0.5 * delim_w, y1));
        }
    }
    out.paths.push(path);
    delim_w + 1.0
}

pub(super) fn layout_nary(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let metrics = level_math_metrics(ctx, script_level);
    let em = metrics.size_pt;
    let pr = find_omml_child(el, "naryPr");
    let chr = pr
        .and_then(|p| find_omml_child(p, "chr"))
        .and_then(omml_val_attr)
        .unwrap_or("∫");
    let lim_loc = pr
        .and_then(|p| find_omml_child(p, "limLoc"))
        .and_then(omml_val_attr)
        .unwrap_or("subSup");

    let op = if metrics.has_math_table
        && let Some(first_ch) = chr.chars().next()
        && chr.chars().count() == 1
        && let Some((op_box, _)) = try_emit_stretched_vertical(
            first_ch,
            ctx,
            script_level,
            &metrics,
            0.65 * metrics.display_operator_min_height_pt,
            0.35 * metrics.display_operator_min_height_pt,
        ) {
        op_box
    } else {
        shape_math_text_box(chr, ctx, script_level, 1.45, MathRunStyle::upright())
    };
    let sub = find_omml_child(el, "sub")
        .map(|s| layout_omml_children(s, ctx, depth, script_level + 1, budget))
        .unwrap_or_default();
    let sup = find_omml_child(el, "sup")
        .map(|s| layout_omml_children(s, ctx, depth, script_level + 1, budget))
        .unwrap_or_default();
    let body = layout_child_e(el, ctx, depth, script_level, budget);

    let mut out = SubMathBox::default();
    let op_dy = 0.1 * em;
    let body_x = if lim_loc == "undOvr" {
        let col_w = op.width.max(sub.width).max(sup.width);
        let op_x = 0.5 * (col_w - op.width);
        let sup_x = 0.5 * (col_w - sup.width);
        let sub_x = 0.5 * (col_w - sub.width);
        let sup_dy =
            -(op.ascent - op_dy) - metrics.upper_limit_gap_min_pt.max(0.15 * em) - sup.descent;
        let sub_dy =
            (op.descent + op_dy) + metrics.lower_limit_gap_min_pt.max(0.15 * em) + sub.ascent;
        out.append_at(op, op_x, op_dy);
        out.append_at(sup, sup_x, sup_dy);
        out.append_at(sub, sub_x, sub_dy);
        col_w + 0.2 * em
    } else {
        let op_w = op.width;
        let script_w = sub.width.max(sup.width);
        let sup_dy = -(op.ascent * 0.55);
        let sub_dy = op.descent + 0.2 * em;
        out.append_at(op, 0.0, op_dy);
        out.append_at(sup, op_w, sup_dy);
        out.append_at(sub, op_w, sub_dy);
        op_w + script_w + 0.2 * em
    };
    let body_w = body.width;
    out.append_at(body, body_x, 0.0);
    out.width = body_x + body_w;
    out
}

pub(super) fn parse_matrix_col_aligns(el: &OoxmlElement, num_cols: usize) -> Vec<MatrixCellAlign> {
    let mut aligns = Vec::with_capacity(num_cols);
    let Some(mcs) = find_omml_child(el, "mPr").and_then(|pr| find_omml_child(pr, "mcs")) else {
        aligns.resize(num_cols, MatrixCellAlign::Center);
        return aligns;
    };
    for child in &mcs.children {
        let Some(mc) = child.as_element() else {
            continue;
        };
        if mc.local_name.as_ref() != "mc" {
            continue;
        }
        let mc_pr = find_omml_child(mc, "mcPr");
        let count = mc_pr
            .and_then(|p| find_omml_child(p, "count"))
            .and_then(omml_val_attr)
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or(1)
            .min(num_cols);
        let jc = mc_pr
            .and_then(|p| find_omml_child(p, "mcJc"))
            .and_then(omml_val_attr)
            .map(str::trim);
        let align = match jc {
            Some("left") => MatrixCellAlign::Left,
            Some("right") => MatrixCellAlign::Right,
            _ => MatrixCellAlign::Center,
        };
        for _ in 0..count {
            if aligns.len() >= num_cols {
                break;
            }
            aligns.push(align);
        }
    }
    while aligns.len() < num_cols {
        aligns.push(MatrixCellAlign::Center);
    }
    aligns
}

pub(super) fn layout_matrix(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let em = em_for_level(ctx, script_level);
    let mut rows: Vec<Vec<SubMathBox>> = Vec::new();
    for ch in &el.children {
        if let OoxmlNode::Element(mr) = ch
            && mr.local_name.as_ref() == "mr"
        {
            let mut row = Vec::new();
            for cell in &mr.children {
                if let OoxmlNode::Element(e_el) = cell
                    && e_el.local_name.as_ref() == "e"
                {
                    row.push(layout_omml_children(e_el, ctx, depth, script_level, budget));
                }
            }
            if !row.is_empty() {
                rows.push(row);
            }
        }
    }
    if rows.is_empty() {
        return SubMathBox::default();
    }

    let num_cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let col_aligns = parse_matrix_col_aligns(el, num_cols);
    let mut col_w = vec![0.0_f64; num_cols];
    let mut row_asc = vec![0.6 * em; rows.len()];
    let mut row_desc = vec![0.2 * em; rows.len()];
    for (r_idx, row) in rows.iter().enumerate() {
        for (c_idx, cell) in row.iter().enumerate() {
            col_w[c_idx] = col_w[c_idx].max(cell.width);
            row_asc[r_idx] = row_asc[r_idx].max(cell.ascent);
            row_desc[r_idx] = row_desc[r_idx].max(cell.descent);
        }
    }

    let col_gap = (0.55 * em).max(4.0);
    let row_gap = (0.3 * em).max(2.5);
    let total_w: f64 = col_w.iter().sum::<f64>() + col_gap * num_cols.saturating_sub(1) as f64;
    let total_h: f64 = row_asc.iter().sum::<f64>()
        + row_desc.iter().sum::<f64>()
        + row_gap * rows.len().saturating_sub(1) as f64;

    let axis_y = -0.26 * em;
    let mut cur_y = axis_y - 0.5 * total_h;
    let mut out = SubMathBox {
        width: total_w,
        ascent: (0.5 * total_h - axis_y).max(0.75 * em),
        descent: (0.5 * total_h + axis_y).max(0.2 * em),
        ..SubMathBox::default()
    };
    for (r_idx, row) in rows.into_iter().enumerate() {
        let base_y = cur_y + row_asc[r_idx];
        let mut cur_x = 0.0_f64;
        for (c_idx, cell) in row.into_iter().enumerate() {
            let slack = col_w[c_idx] - cell.width;
            let cell_dx = match col_aligns[c_idx] {
                MatrixCellAlign::Left => cur_x,
                MatrixCellAlign::Center => cur_x + 0.5 * slack,
                MatrixCellAlign::Right => cur_x + slack,
            };
            out.append_at(cell, cell_dx, base_y);
            cur_x += col_w[c_idx] + col_gap;
        }
        cur_y += row_asc[r_idx] + row_desc[r_idx] + row_gap;
    }
    out
}

pub(super) fn display_accent_glyph(chr: &str) -> &str {
    match chr {
        "\u{0302}" => "^",
        "\u{0303}" => "~",
        "\u{0304}" => "¯",
        "\u{20D7}" => "→",
        "\u{0307}" => "˙",
        "\u{0308}" => "¨",
        "\u{0301}" => "´",
        "\u{0300}" => "`",
        "\u{0306}" => "˘",
        "\u{030C}" => "ˇ",
        other => other,
    }
}

pub(super) fn layout_accent(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let metrics = level_math_metrics(ctx, script_level);
    let em = metrics.size_pt;
    let chr = find_omml_child(el, "accPr")
        .and_then(|p| find_omml_child(p, "chr"))
        .and_then(omml_val_attr)
        .unwrap_or("^");
    let base = layout_child_e(el, ctx, depth, script_level, budget);
    let disp = display_accent_glyph(chr);
    if base.width > 1.25 * em && matches!(disp, "^" | "~") {
        let acc_h = (0.22 * em).max(2.0);
        let acc_bot = -(base.ascent + 0.1 * em);
        let acc_top = acc_bot - acc_h;
        let mut path = BezPath::new();
        if disp == "^" {
            path.move_to((0.0, acc_bot));
            path.line_to((0.5 * base.width, acc_top));
            path.line_to((base.width, acc_bot));
        } else {
            let mid_y = 0.5 * (acc_top + acc_bot);
            path.move_to((0.0, mid_y));
            path.quad_to((0.25 * base.width, acc_top), (0.5 * base.width, mid_y));
            path.quad_to((0.75 * base.width, acc_bot), (base.width, mid_y));
        }
        let mut out = SubMathBox {
            width: base.width,
            ascent: (-acc_top + 0.05 * em).max(base.ascent + 0.3 * em),
            descent: base.descent,
            ..SubMathBox::default()
        };
        out.paths.push(path);
        out.append_at(base, 0.0, 0.0);
        return out;
    }

    let acc = shape_math_text_box(disp, ctx, script_level, 0.85, MathRunStyle::upright());
    let w = base.width.max(acc.width);
    let base_dx = 0.5 * (w - base.width);
    let attach_x = base_top_accent_x(ctx, &base).unwrap_or(0.5 * base.width);
    let acc_dx = (base_dx + attach_x - 0.5 * acc.width).clamp(0.0, (w - acc.width).max(0.0));
    let acc_dy = -(base.ascent.max(metrics.accent_base_height_pt) + 0.1 * em);
    let mut out = SubMathBox {
        width: w,
        ascent: base.ascent + 0.3 * em,
        descent: base.descent,
        ..SubMathBox::default()
    };
    out.append_at(base, base_dx, 0.0);
    out.append_at(acc, acc_dx, acc_dy);
    out
}

pub(super) fn layout_bar(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let metrics = level_math_metrics(ctx, script_level);
    let em = metrics.size_pt;
    let is_bot = find_omml_child(el, "barPr")
        .and_then(|p| find_omml_child(p, "pos"))
        .and_then(omml_val_attr)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("bot"));
    let base = layout_child_e(el, ctx, depth, script_level, budget);
    let bar_w = base.width.max(0.4 * em);
    let base_dx = 0.5 * (bar_w - base.width);
    let bar_h = if is_bot {
        metrics.underbar_rule_thickness_pt.max(0.6)
    } else {
        metrics.overbar_rule_thickness_pt.max(0.6)
    };
    let pad = if is_bot {
        metrics.underbar_vertical_gap_pt.max(1.2)
    } else {
        metrics.overbar_vertical_gap_pt.max(1.2)
    };
    let mut out = SubMathBox {
        width: bar_w,
        ascent: base.ascent,
        descent: base.descent,
        ..SubMathBox::default()
    };
    if is_bot {
        let y = base.descent + pad;
        out.rules.push(Rect::new(0.0, y, bar_w, y + bar_h));
        out.descent = (y + bar_h + 0.05 * em).max(base.descent);
    } else {
        let y = -(base.ascent + pad + bar_h);
        out.rules.push(Rect::new(0.0, y, bar_w, y + bar_h));
        out.ascent = (-y + 0.05 * em).max(base.ascent);
    }
    out.append_at(base, base_dx, 0.0);
    out
}

pub(super) fn parse_eq_arr_props(el: &OoxmlElement) -> EqArrProps {
    let pr = find_omml_child(el, "eqArrPr");
    let base_jc = match pr
        .and_then(|p| find_omml_child(p, "baseJc"))
        .and_then(omml_val_attr)
        .map(str::trim)
    {
        Some(v) if v.eq_ignore_ascii_case("top") => EqArrBaseJc::Top,
        Some(v) if v.eq_ignore_ascii_case("bottom") => EqArrBaseJc::Bottom,
        _ => EqArrBaseJc::Center,
    };
    let max_dist = pr
        .and_then(|p| find_omml_child(p, "maxDist"))
        .is_some_and(omml_on_off);
    let obj_dist = pr
        .and_then(|p| find_omml_child(p, "objDist"))
        .is_some_and(omml_on_off);
    let r_sp_rule = pr
        .and_then(|p| find_omml_child(p, "rSpRule"))
        .and_then(omml_val_attr)
        .and_then(|v| v.trim().parse::<u8>().ok())
        .unwrap_or(0)
        .min(4);
    let r_sp = pr
        .and_then(|p| find_omml_child(p, "rSp"))
        .and_then(omml_val_attr)
        .and_then(|v| v.trim().parse::<u32>().ok())
        .unwrap_or(0);
    EqArrProps {
        base_jc,
        max_dist,
        obj_dist,
        r_sp_rule,
        r_sp,
    }
}

pub(super) fn eq_arr_row_gap(props: &EqArrProps, em: f64) -> (f64, f64) {
    let base_gap = (0.28 * em).max(2.0);
    let extra_dist = if props.max_dist { 0.25 * em } else { 0.0 };
    match props.r_sp_rule {
        1 => (base_gap + 0.5 * em + extra_dist, 0.0),
        2 => (base_gap + 1.0 * em + extra_dist, 0.0),
        3 => {
            let exact_pt = (f64::from(props.r_sp) / 20.0).max(0.0);
            (base_gap + extra_dist, exact_pt)
        }
        4 => {
            let mult = if props.r_sp > 0 {
                (f64::from(props.r_sp) * 0.5).clamp(0.5, 6.0)
            } else {
                1.0
            };
            (base_gap * mult + extra_dist, 0.0)
        }
        _ => (base_gap + extra_dist, 0.0),
    }
}

pub(super) fn run_has_rpr_aln(el: &OoxmlElement) -> bool {
    el.local_name.as_ref() == "r"
        && find_omml_child(el, "rPr")
            .and_then(|rpr| find_omml_child(rpr, "aln"))
            .is_some_and(omml_on_off)
}
