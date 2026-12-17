use super::{
    Arc, BezPath, EqArrBaseJc, FontFallbackSpec, GlyphPositionSlot, MAX_MATH_DEPTH, MAX_MATH_NODES,
    MathBudget, MathFontMetrics, MathRunStyle, MathScriptKind, MathStretchAxis, MathStretchedGlyph,
    OmmlLayoutContext, OmmlParaAlign, OoxmlElement, OoxmlNode, PositionedRun, PositionedRunExtras,
    PositionedRunKind, Rect, ResolvedRunStyle, RgbColor, Script, ShadingBox, ShadingKind,
    ShapingOptions, SubMathBox, UnderlineStyle, VerticalAlign, eq_arr_row_gap,
    layout_omml_children, layout_omml_node, parse_eq_arr_props, run_has_rpr_aln,
};

pub(super) fn layout_eq_arr_row_segments(
    row_el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> Vec<SubMathBox> {
    if depth >= MAX_MATH_DEPTH || budget.visited_nodes >= MAX_MATH_NODES {
        return vec![leaf_placeholder_box(font_size_for_level(ctx, script_level))];
    }
    let mut segments = Vec::new();
    let mut current = SubMathBox::default();
    let mut pen_x = 0.0_f64;
    for child in &row_el.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.local_name.as_ref() == "aln" {
            current.width = pen_x;
            segments.push(current);
            current = SubMathBox::default();
            pen_x = 0.0;
            continue;
        }
        if is_omml_property_tag(ce.local_name.as_ref()) {
            continue;
        }
        if run_has_rpr_aln(ce) {
            current.width = pen_x;
            segments.push(current);
            current = SubMathBox::default();
            pen_x = 0.0;
        }
        let sub = layout_omml_node(ce, ctx, depth + 1, script_level, budget);
        let w = sub.width;
        current.append_at(sub, pen_x, 0.0);
        pen_x += w;
    }
    current.width = pen_x;
    segments.push(current);
    segments
}

pub(super) fn layout_eq_arr(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let metrics = level_math_metrics(ctx, script_level);
    let em = metrics.size_pt;
    let props = parse_eq_arr_props(el);
    let mut rows: Vec<Vec<SubMathBox>> = Vec::new();
    for ch in &el.children {
        if let OoxmlNode::Element(ce) = ch
            && ce.local_name.as_ref() == "e"
        {
            rows.push(layout_eq_arr_row_segments(
                ce,
                ctx,
                depth,
                script_level,
                budget,
            ));
        }
    }
    if rows.is_empty() {
        return SubMathBox::default();
    }

    let max_cols = rows.iter().map(Vec::len).max().unwrap_or(1);
    let mut col_w = vec![0.0_f64; max_cols];
    let mut row_asc = vec![0.6 * em; rows.len()];
    let mut row_desc = vec![0.2 * em; rows.len()];
    for (r_idx, row) in rows.iter().enumerate() {
        for (c_idx, seg) in row.iter().enumerate() {
            col_w[c_idx] = col_w[c_idx].max(seg.width);
            row_asc[r_idx] = row_asc[r_idx].max(seg.ascent);
            row_desc[r_idx] = row_desc[r_idx].max(seg.descent);
        }
    }

    let col_pair_gap = if props.obj_dist {
        (0.75 * em).max(6.0)
    } else {
        (0.45 * em).max(3.5)
    };
    let mut col_x = vec![0.0_f64; max_cols];
    let mut total_w = 0.0_f64;
    for c in 0..max_cols {
        if c > 0 && c % 2 == 0 {
            total_w += col_pair_gap;
        }
        col_x[c] = total_w;
        total_w += col_w[c];
    }

    let (row_gap, min_stride) = eq_arr_row_gap(&props, em);
    let mut row_baselines = Vec::with_capacity(rows.len());
    let mut y_cursor = 0.0_f64;
    for r_idx in 0..rows.len() {
        let base_y = y_cursor + row_asc[r_idx];
        row_baselines.push(base_y);
        let natural_step = row_asc[r_idx] + row_desc[r_idx] + row_gap;
        let step = if min_stride > 0.0 {
            natural_step.max(min_stride)
        } else {
            natural_step
        };
        y_cursor += step;
    }
    let total_h = row_baselines
        .last()
        .map_or(0.0, |&last_b| last_b + row_desc[rows.len() - 1]);

    let axis_y = -metrics.axis_height_pt;
    let y_shift = match props.base_jc {
        EqArrBaseJc::Center => axis_y - 0.5 * total_h,
        EqArrBaseJc::Top => -row_baselines[0],
        EqArrBaseJc::Bottom => -row_baselines[rows.len() - 1],
    };

    let mut out = SubMathBox {
        width: total_w,
        ascent: (-y_shift).max(0.75 * em),
        descent: (total_h + y_shift).max(0.2 * em),
        ..SubMathBox::default()
    };
    for (r_idx, row) in rows.into_iter().enumerate() {
        let base_y = row_baselines[r_idx] + y_shift;
        for (c_idx, seg) in row.into_iter().enumerate() {
            let dx = if max_cols > 1 && c_idx % 2 == 0 {
                col_x[c_idx] + (col_w[c_idx] - seg.width)
            } else {
                col_x[c_idx]
            };
            out.append_at(seg, dx, base_y);
        }
    }
    out
}

pub(super) fn layout_func(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let em = em_for_level(ctx, script_level);
    let fname = find_omml_child(el, "fName")
        .map(|f| layout_omml_children(f, ctx, depth, script_level, budget))
        .unwrap_or_default();
    let arg = layout_child_e(el, ctx, depth, script_level, budget);
    let gap = if arg.transparent { 0.0 } else { 0.2 * em };
    let mut out = SubMathBox {
        width: fname.width + gap + arg.width,
        ..SubMathBox::default()
    };
    let arg_x = fname.width + gap;
    out.append_at(fname, 0.0, 0.0);
    out.append_at(arg, arg_x, 0.0);
    out
}

pub(super) fn layout_lim(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
    upper: bool,
) -> SubMathBox {
    let em = em_for_level(ctx, script_level);
    let base = layout_child_e(el, ctx, depth, script_level, budget);
    let lim = find_omml_child(el, "lim")
        .map(|l| layout_omml_children(l, ctx, depth, script_level + 1, budget))
        .unwrap_or_default();
    let w = base.width.max(lim.width);
    let base_dx = 0.5 * (w - base.width);
    let lim_dx = 0.5 * (w - lim.width);
    let gap = 0.12 * em;
    let lim_dy = if upper {
        -(base.ascent + gap + lim.descent)
    } else {
        base.descent + gap + lim.ascent
    };
    let mut out = SubMathBox {
        width: w,
        ..SubMathBox::default()
    };
    out.append_at(base, base_dx, 0.0);
    out.append_at(lim, lim_dx, lim_dy);
    out
}

pub(super) fn layout_group_chr(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let em = em_for_level(ctx, script_level);
    let pr = find_omml_child(el, "groupChrPr");
    let is_top = pr
        .and_then(|p| find_omml_child(p, "pos"))
        .and_then(omml_val_attr)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("top"));
    let default_chr = if is_top { "\u{23DE}" } else { "\u{23DF}" };
    let chr = pr
        .and_then(|p| find_omml_child(p, "chr"))
        .and_then(omml_val_attr)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_chr);
    let vert_jc = pr
        .and_then(|p| find_omml_child(p, "vertJc"))
        .and_then(omml_val_attr)
        .map(str::trim);
    let align_delim_to_baseline = if is_top {
        vert_jc.is_some_and(|v| v.eq_ignore_ascii_case("top"))
    } else {
        vert_jc.is_some_and(|v| v.eq_ignore_ascii_case("bot"))
    };

    let base = layout_child_e(el, ctx, depth, script_level, budget);
    let pad = (0.14 * em).max(1.2);
    let span_w = base.width.max(1.0 * em);
    let bar_h = (0.055 * em).max(0.6);
    let bracket_h = (0.28 * em).max(2.5);

    let custom_glyph = match chr {
        "\u{23DE}" | "\u{23DF}" | "\u{FE37}" | "\u{FE38}" | "{" | "}" | "\u{23B4}" | "\u{23B5}"
        | "[" | "]" | "\u{23DC}" | "\u{23DD}" | "(" | ")" | "_" | "\u{203E}" | "-" | "─" | "―" => {
            None
        }
        other => Some(shape_math_text_box(
            other,
            ctx,
            script_level,
            0.9,
            MathRunStyle::upright(),
        )),
    };

    let delim_h = match &custom_glyph {
        Some(g) => (g.ascent + g.descent).max(0.4 * em),
        None if matches!(chr, "_" | "\u{203E}" | "-" | "─" | "―") => bar_h,
        None => bracket_h,
    };

    let (base_dy, delim_top) = if is_top {
        if align_delim_to_baseline {
            let d_top = -0.5 * delim_h;
            let b_dy = 0.5 * delim_h + pad + base.ascent;
            (b_dy, d_top)
        } else {
            let d_top = -(base.ascent + pad + delim_h);
            (0.0, d_top)
        }
    } else if align_delim_to_baseline {
        let d_top = -0.5 * delim_h;
        let b_dy = -(base.descent + pad + 0.5 * delim_h);
        (b_dy, d_top)
    } else {
        let d_top = base.descent + pad;
        (0.0, d_top)
    };
    let delim_bot = delim_top + delim_h;

    let total_w = custom_glyph
        .as_ref()
        .map_or(span_w, |g| span_w.max(g.width));
    let base_dx = 0.5 * (total_w - base.width);
    let mut out = SubMathBox {
        width: total_w,
        ascent: base.ascent,
        descent: base.descent,
        ..SubMathBox::default()
    };
    out.append_at(base, base_dx, base_dy);

    if let Some(glyph_box) = custom_glyph {
        let g_dx = 0.5 * (total_w - glyph_box.width);
        let g_dy = delim_top + glyph_box.ascent;
        out.append_at(glyph_box, g_dx, g_dy);
    } else if matches!(chr, "_" | "\u{203E}" | "-" | "─" | "―") {
        out.rules
            .push(Rect::new(0.0, delim_top, total_w, delim_bot));
        out.ascent = out.ascent.max(-delim_top);
        out.descent = out.descent.max(delim_bot);
    } else {
        let path = build_group_chr_path(chr, is_top, total_w, delim_top, delim_bot, em);
        out.paths.push(path);
        out.ascent = out.ascent.max(-delim_top);
        out.descent = out.descent.max(delim_bot);
    }
    out
}

pub(super) fn build_group_chr_path(
    chr: &str,
    is_top: bool,
    w: f64,
    delim_top: f64,
    delim_bot: f64,
    em: f64,
) -> BezPath {
    let mut path = BezPath::new();
    let mid_x = 0.5 * w;
    let arm_y = 0.5 * (delim_top + delim_bot);
    let tip = (0.16 * em).min(0.22 * w).max(0.5);
    match chr {
        "\u{23B4}" | "\u{23B5}" | "[" | "]" => {
            if is_top {
                path.move_to((0.0, delim_bot));
                path.line_to((0.0, delim_top));
                path.line_to((w, delim_top));
                path.line_to((w, delim_bot));
            } else {
                path.move_to((0.0, delim_top));
                path.line_to((0.0, delim_bot));
                path.line_to((w, delim_bot));
                path.line_to((w, delim_top));
            }
        }
        "\u{23DC}" | "\u{23DD}" | "(" | ")" => {
            if is_top {
                path.move_to((0.0, delim_bot));
                path.quad_to((mid_x, delim_top), (w, delim_bot));
            } else {
                path.move_to((0.0, delim_top));
                path.quad_to((mid_x, delim_bot), (w, delim_top));
            }
        }
        _ => {
            if is_top {
                path.move_to((0.0, delim_bot));
                path.quad_to((0.0, arm_y), (tip, arm_y));
                path.line_to(((mid_x - tip).max(tip), arm_y));
                path.quad_to((mid_x, arm_y), (mid_x, delim_top));
                path.quad_to((mid_x, arm_y), ((mid_x + tip).min(w - tip), arm_y));
                path.line_to(((w - tip).max(mid_x), arm_y));
                path.quad_to((w, arm_y), (w, delim_bot));
            } else {
                path.move_to((0.0, delim_top));
                path.quad_to((0.0, arm_y), (tip, arm_y));
                path.line_to(((mid_x - tip).max(tip), arm_y));
                path.quad_to((mid_x, arm_y), (mid_x, delim_bot));
                path.quad_to((mid_x, arm_y), ((mid_x + tip).min(w - tip), arm_y));
                path.line_to(((w - tip).max(mid_x), arm_y));
                path.quad_to((w, arm_y), (w, delim_top));
            }
        }
    }
    path
}

pub(super) fn layout_border_box(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let em = em_for_level(ctx, script_level);
    let pr = find_omml_child(el, "borderBoxPr");
    let flag = |name: &str| {
        pr.and_then(|p| find_omml_child(p, name))
            .is_some_and(omml_on_off)
    };
    let hide_top = flag("hideTop");
    let hide_bot = flag("hideBot");
    let hide_left = flag("hideLeft");
    let hide_right = flag("hideRight");
    let strike_h = flag("strikeH");
    let strike_v = flag("strikeV");
    let strike_bltr = flag("strikeBLTR");
    let strike_tlbr = flag("strikeTLBR");

    let inner = layout_child_e(el, ctx, depth, script_level, budget);
    let pad = 2.0;
    let t = (0.05 * em).max(0.6);
    let w = inner.width + 2.0 * pad;
    let top = -(inner.ascent + pad);
    let bot = inner.descent + pad;
    let mut out = SubMathBox {
        width: w,
        ascent: -top,
        descent: bot,
        ..SubMathBox::default()
    };
    if !hide_top {
        out.rules.push(Rect::new(0.0, top, w, top + t));
    }
    if !hide_bot {
        out.rules.push(Rect::new(0.0, bot - t, w, bot));
    }
    if !hide_left {
        out.rules.push(Rect::new(0.0, top, t, bot));
    }
    if !hide_right {
        out.rules.push(Rect::new(w - t, top, w, bot));
    }
    if strike_h {
        let mid_y = 0.5 * (top + bot);
        out.rules
            .push(Rect::new(0.0, mid_y - 0.5 * t, w, mid_y + 0.5 * t));
    }
    if strike_v {
        let mid_x = 0.5 * w;
        out.rules
            .push(Rect::new(mid_x - 0.5 * t, top, mid_x + 0.5 * t, bot));
    }
    if strike_bltr {
        let mut p = BezPath::new();
        p.move_to((0.0, bot));
        p.line_to((w, top));
        out.paths.push(p);
    }
    if strike_tlbr {
        let mut p = BezPath::new();
        p.move_to((0.0, top));
        p.line_to((w, bot));
        out.paths.push(p);
    }
    out.append_at(inner, pad, 0.0);
    out
}

pub(super) fn layout_phantom(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    let pr = find_omml_child(el, "phantPr");
    let flag = |name: &str| {
        pr.and_then(|p| find_omml_child(p, name))
            .is_some_and(omml_on_off)
    };
    let show = flag("show");
    let zero_wid = flag("zeroWid");
    let zero_asc = flag("zeroAsc");
    let zero_desc = flag("zeroDesc");
    let transp = flag("transp");

    let mut sub = layout_child_e(el, ctx, depth, script_level, budget);
    if !show {
        sub.runs.clear();
        sub.rules.clear();
        sub.paths.clear();
        sub.shadings.clear();
    }
    if zero_wid {
        sub.width = 0.0;
    }
    if zero_asc {
        sub.ascent = 0.0;
    }
    if zero_desc {
        sub.descent = 0.0;
    }
    sub.transparent = transp;
    sub
}

pub(super) fn layout_child_e(
    el: &OoxmlElement,
    ctx: OmmlLayoutContext<'_>,
    depth: usize,
    script_level: usize,
    budget: &mut MathBudget,
) -> SubMathBox {
    find_omml_child(el, "e")
        .map(|e| layout_omml_children(e, ctx, depth, script_level, budget))
        .unwrap_or_default()
}

pub(super) fn double_struck_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 4);
    for ch in text.chars() {
        let mapped = match ch {
            'C' => 'ℂ',
            'H' => 'ℍ',
            'N' => 'ℕ',
            'P' => 'ℙ',
            'Q' => 'ℚ',
            'R' => 'ℝ',
            'Z' => 'ℤ',
            'A'..='Z' => char::from_u32(0x1D538 + (ch as u32 - 'A' as u32)).unwrap_or(ch),
            'a'..='z' => char::from_u32(0x1D552 + (ch as u32 - 'a' as u32)).unwrap_or(ch),
            '0'..='9' => char::from_u32(0x1D7D8 + (ch as u32 - '0' as u32)).unwrap_or(ch),
            other => other,
        };
        out.push(mapped);
    }
    out
}

pub(super) fn math_font_family_for_script(script: MathScriptKind) -> &'static str {
    match script {
        MathScriptKind::SansSerif => "Carlito",
        MathScriptKind::Monospace => "Liberation Mono",
        MathScriptKind::Default
        | MathScriptKind::DoubleStruck
        | MathScriptKind::Script
        | MathScriptKind::Fraktur => "Cambria Math",
    }
}

pub(super) fn shape_math_text_box(
    text: &str,
    ctx: OmmlLayoutContext<'_>,
    script_level: usize,
    size_scale: f64,
    run_style: MathRunStyle,
) -> SubMathBox {
    shape_math_text_box_with_family(text, ctx, script_level, size_scale, run_style, None)
}

pub(super) fn shape_math_text_box_with_family(
    text: &str,
    ctx: OmmlLayoutContext<'_>,
    script_level: usize,
    size_scale: f64,
    run_style: MathRunStyle,
    family_override: Option<&str>,
) -> SubMathBox {
    if text.is_empty() {
        return SubMathBox::default();
    }
    let base_size = run_style
        .font_size_pt_override
        .unwrap_or_else(|| font_size_for_level(ctx, script_level));
    let size = (base_size * size_scale as f32).max(4.0);
    let primary_family = family_override.unwrap_or_else(|| {
        if run_style.normal_text && run_style.script == MathScriptKind::Default {
            ctx.base_style.font_family.as_deref().unwrap_or("Calibri")
        } else {
            math_font_family_for_script(run_style.script)
        }
    });
    let spec = FontFallbackSpec {
        ascii: Some(primary_family),
        h_ansi: Some(primary_family),
        east_asia: ctx.base_style.font_family_east_asia.as_deref(),
        cs: Some("Calibri"),
        hint: None,
    };
    let opts = ShapingOptions {
        font_size_pt: f64::from(size),
        char_scale_pct: 100.0,
        tracking_pt: 0.0,
        optional_ligatures: false,
        kerning_min_pt: None,
        bold: run_style
            .explicit_wml_bold
            .unwrap_or(run_style.bold || ctx.base_style.is_bold()),
        italic: run_style.italic || (run_style.allow_base_italic && ctx.base_style.is_italic()),
        small_caps: false,
        ..ShapingOptions::default()
    };

    let shaped = if run_style.script == MathScriptKind::DoubleStruck {
        let bb_text = double_struck_text(text);
        match ctx
            .measurer
            .shape_text(&bb_text, &spec, false, Script::Common, &opts)
        {
            Ok(s) if !s.glyphs.is_empty() && s.glyphs.iter().all(|g| g.glyph_id != 0) => s,
            _ => match ctx
                .measurer
                .shape_text(text, &spec, false, Script::Common, &opts)
            {
                Ok(s) => s,
                Err(_) => return leaf_placeholder_box(size),
            },
        }
    } else {
        match ctx
            .measurer
            .shape_text(text, &spec, false, Script::Common, &opts)
        {
            Ok(s) => s,
            Err(_) => return leaf_placeholder_box(size),
        }
    };

    let mut pen_x = 0.0_f64;
    let mut glyphs = Vec::with_capacity(shaped.glyphs.len());
    for g in &shaped.glyphs {
        glyphs.push(GlyphPositionSlot {
            glyph_id: g.glyph_id,
            cluster_utf16: ctx.utf16_offset,
            x_pt: (pen_x + g.x_offset_pt) as f32,
            y_pt: g.y_offset_pt as f32,
            advance_pt: g.x_advance_pt as f32,
            utf16_len: 0,
        });
        pen_x += g.x_advance_pt;
    }
    let width = if glyphs.is_empty() {
        shaped.width_pt
    } else {
        pen_x
    };
    let ascent = shaped.ascent_pt.max(0.7 * f64::from(size));
    let descent = shaped.descent_pt.max(0.18 * f64::from(size));
    let color = run_style
        .color_override
        .or(ctx.base_style.color)
        .unwrap_or(RgbColor::new(0, 0, 0));

    let run = PositionedRun {
        part_id: ctx.part_id.clone(),
        paragraph_id: ctx.paragraph_id,
        utf16_start: ctx.utf16_offset,
        utf16_len: 0,
        is_rtl: false,
        x_pt: 0.0,
        baseline_y_pt: 0.0,
        width_pt: width,
        ascent_pt: ascent,
        descent_pt: descent,
        font_key: shaped.font_key,
        font_size_pt: size,
        synthesis: shaped.synthesis,
        color,
        underline: run_style.underline.unwrap_or(UnderlineStyle::None),
        underline_color: run_style.underline_color,
        strike: run_style.strike,
        double_strike: run_style.double_strike,
        baseline_shift_pt: 0.0,
        vertical_align: VerticalAlign::Baseline,
        kind: PositionedRunKind::Text,
        revision_decoration: None,
        hyperlink_target: None,
        glyphs: Arc::from(glyphs),
        extras: PositionedRunExtras::pack(
            ctx.base_style.variations().map(|v| Arc::new(v.to_vec())),
            None,
            ctx.base_style.text_effects_arc(),
        ),
        vertical_orientation: rocx_fonts::VerticalRunOrientation::Horizontal,
        emphasis_mark: rocx_contracts::EmphasisMark::None,
        legacy_effects: ctx.base_style.legacy_effects(),
    };

    let mut shadings = Vec::new();
    if let Some(hl) = run_style.highlight_color
        && width > 0.0
    {
        shadings.push(ShadingBox {
            rect: Rect::new(0.0, -ascent, width, descent),
            color: hl,
            kind: ShadingKind::Highlight,
            pattern: None,
        });
    }

    SubMathBox {
        width,
        ascent,
        descent,
        runs: vec![run],
        rules: Vec::new(),
        paths: Vec::new(),
        shadings,
        transparent: false,
    }
}

pub(super) fn math_fallback_spec(base_style: &ResolvedRunStyle) -> FontFallbackSpec<'_> {
    FontFallbackSpec {
        ascii: Some("Cambria Math"),
        h_ansi: Some("Cambria Math"),
        east_asia: base_style.font_family_east_asia.as_deref(),
        cs: Some("Calibri"),
        hint: None,
    }
}

pub(super) fn level_math_metrics(
    ctx: OmmlLayoutContext<'_>,
    script_level: usize,
) -> MathFontMetrics {
    let size = f64::from(font_size_for_level(ctx, script_level));
    ctx.measurer
        .math_metrics(&math_fallback_spec(ctx.base_style), size)
}

pub(super) fn font_size_for_level(ctx: OmmlLayoutContext<'_>, script_level: usize) -> f32 {
    let base = ctx.base_style.font_size_pt.max(1.0);
    if script_level == 0 {
        return base.max(4.0);
    }
    let base_metrics = ctx
        .measurer
        .math_metrics(&math_fallback_spec(ctx.base_style), f64::from(base));
    let scale = if script_level == 1 {
        base_metrics.script_percent_scale_down as f32
    } else {
        base_metrics.script_script_percent_scale_down as f32
    };
    (base * scale).max(4.0)
}

pub(super) fn em_for_level(ctx: OmmlLayoutContext<'_>, script_level: usize) -> f64 {
    f64::from(font_size_for_level(ctx, script_level))
}

pub(super) fn try_emit_stretched_vertical(
    ch: char,
    ctx: OmmlLayoutContext<'_>,
    script_level: usize,
    metrics: &MathFontMetrics,
    asc: f64,
    desc: f64,
) -> Option<(SubMathBox, f64)> {
    let font_key = metrics.font_key?;
    let size = font_size_for_level(ctx, script_level);
    let target_extent = (asc + desc).max(f64::from(size));
    let stretched = ctx.measurer.stretch_math_glyph(
        font_key,
        ch,
        MathStretchAxis::Vertical,
        f64::from(size),
        target_extent,
    )?;
    let color = ctx.base_style.color.unwrap_or(RgbColor::new(0, 0, 0));
    let (slots, width_pt, out_asc, out_desc) = match stretched {
        MathStretchedGlyph::Variant {
            glyph_id,
            advance_pt,
            advance_width_pt,
            italics_correction_pt,
            ..
        } => {
            let half = 0.5 * advance_pt;
            let axis = metrics.axis_height_pt;
            let slot = GlyphPositionSlot {
                glyph_id,
                cluster_utf16: ctx.utf16_offset,
                x_pt: 0.0,
                y_pt: 0.0,
                advance_pt: advance_width_pt as f32,
                utf16_len: 0,
            };
            (
                vec![slot],
                advance_width_pt + italics_correction_pt,
                (half + axis).max(asc),
                (half - axis).max(desc),
            )
        }
        MathStretchedGlyph::Assembly(asm) => {
            let bot_y = desc.max(0.5 * asm.total_advance_pt - metrics.axis_height_pt);
            let slots: Vec<GlyphPositionSlot> = asm
                .parts
                .iter()
                .map(|part| GlyphPositionSlot {
                    glyph_id: part.glyph_id,
                    cluster_utf16: ctx.utf16_offset,
                    x_pt: 0.0,
                    y_pt: (bot_y - part.offset_pt) as f32,
                    advance_pt: asm.cross_advance_pt as f32,
                    utf16_len: 0,
                })
                .collect();
            let top_y = bot_y - asm.total_advance_pt;
            (
                slots,
                asm.cross_advance_pt + asm.italics_correction_pt,
                (-top_y).max(asc),
                bot_y.max(desc),
            )
        }
    };
    let w = width_pt.max(0.3 * f64::from(size));
    let run = PositionedRun {
        part_id: ctx.part_id.clone(),
        paragraph_id: ctx.paragraph_id,
        utf16_start: ctx.utf16_offset,
        utf16_len: 0,
        is_rtl: false,
        x_pt: 0.0,
        baseline_y_pt: 0.0,
        width_pt: w,
        ascent_pt: out_asc,
        descent_pt: out_desc,
        font_key,
        font_size_pt: size,
        synthesis: rocx_fonts::GlyphSynthesis::default(),
        color,
        underline: UnderlineStyle::None,
        underline_color: None,
        strike: false,
        double_strike: false,
        baseline_shift_pt: 0.0,
        vertical_align: VerticalAlign::Baseline,
        kind: PositionedRunKind::Text,
        revision_decoration: None,
        hyperlink_target: None,
        glyphs: Arc::from(slots),
        extras: None,
        vertical_orientation: rocx_fonts::VerticalRunOrientation::Horizontal,
        emphasis_mark: rocx_contracts::EmphasisMark::None,
        legacy_effects: ctx.base_style.legacy_effects(),
    };
    let box_out = SubMathBox {
        width: w,
        ascent: out_asc,
        descent: out_desc,
        runs: vec![run],
        ..SubMathBox::default()
    };
    Some((box_out, w))
}

pub(super) fn last_glyph_italic_correction(ctx: OmmlLayoutContext<'_>, base: &SubMathBox) -> f64 {
    let Some(last_run) = base.runs.last() else {
        return 0.0;
    };
    let Some(last_glyph) = last_run.glyphs.last() else {
        return 0.0;
    };
    ctx.measurer.math_glyph_italic_correction(
        last_run.font_key,
        last_glyph.glyph_id,
        f64::from(last_run.font_size_pt),
    )
}

pub(super) fn base_top_accent_x(ctx: OmmlLayoutContext<'_>, base: &SubMathBox) -> Option<f64> {
    if base.runs.len() != 1 {
        return None;
    }
    let run = &base.runs[0];
    if run.glyphs.len() != 1 {
        return None;
    }
    let g = &run.glyphs[0];
    ctx.measurer
        .math_glyph_top_accent_attachment(run.font_key, g.glyph_id, f64::from(run.font_size_pt))
        .map(|x| f64::from(g.x_pt) + x)
}

pub(super) fn leaf_placeholder_box(font_size_pt: f32) -> SubMathBox {
    let em = f64::from(font_size_pt);
    SubMathBox {
        width: 0.5 * em,
        ascent: 0.7 * em,
        descent: 0.2 * em,
        ..SubMathBox::default()
    }
}

pub(super) fn parse_omath_para_align(root: &OoxmlElement) -> OmmlParaAlign {
    let jc = find_omml_child(root, "oMathParaPr")
        .and_then(|pr| find_omml_child(pr, "jc"))
        .and_then(omml_val_attr);
    match jc {
        Some("left") => OmmlParaAlign::Left,
        Some("right") => OmmlParaAlign::Right,
        _ => OmmlParaAlign::Center,
    }
}

pub(super) fn is_omml_property_tag(local: &str) -> bool {
    matches!(
        local,
        "oMathParaPr"
            | "rPr"
            | "fPr"
            | "sSupPr"
            | "sSubPr"
            | "sSubSupPr"
            | "sPrePr"
            | "radPr"
            | "dPr"
            | "naryPr"
            | "mPr"
            | "accPr"
            | "barPr"
            | "eqArrPr"
            | "funcPr"
            | "limLowPr"
            | "limUppPr"
            | "groupChrPr"
            | "borderBoxPr"
            | "boxPr"
            | "phantPr"
            | "ctrlPr"
    )
}

pub(super) fn find_omml_child<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    el.children.iter().find_map(|c| match c {
        OoxmlNode::Element(ce) if ce.local_name.as_ref() == local => Some(ce.as_ref()),
        _ => None,
    })
}

pub(super) fn omml_val_attr(el: &OoxmlElement) -> Option<&str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == "val")
        .map(|a| a.value.as_ref())
}

pub(super) fn omml_on_off(el: &OoxmlElement) -> bool {
    match omml_val_attr(el).map(str::trim) {
        None => true,
        Some(v) => {
            v.eq_ignore_ascii_case("1")
                || v.eq_ignore_ascii_case("true")
                || v.eq_ignore_ascii_case("on")
        }
    }
}

pub(super) fn collect_text_only(el: &OoxmlElement) -> String {
    let mut out = String::new();
    for ch in &el.children {
        if let OoxmlNode::Text(t) = ch {
            out.push_str(&t.value);
        }
    }
    out
}
