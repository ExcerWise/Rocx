use super::{
    Arc, BlockBox, BodyTextVertical, DEFAULT_TBX_LR_INSET_PT, DEFAULT_TBX_TB_INSET_PT,
    DmlParaRunCtx, DmlRunStyle, DmlTextStyleDefaults, DmlTxBodyArgs, DrawingAnchorRelH,
    DrawingAnchorRelV, FontFallbackSpec, GlyphPositionSlot, LegacyTextEffects, LineBox,
    MAX_DRAWING_EXTENT_PT, MAX_SHAPE_TEXTBOX_DEPTH, NodeId, OoxmlElement, OoxmlNode, OoxmlPackage,
    ParagraphBox, PartId, PositionedRun, PositionedRunExtras, PositionedRunKind, Rect, RgbColor,
    Script, ShapeFill, ShapingOptions, TextEffectsSpec, TextFillEffect, TextMeasurer,
    TextboxBodyProps, TextboxLayoutFn, TextboxLayoutParams, TextboxVAlign, ThemeCatalog,
    UnderlineStyle, VerticalAlign, VerticalLayoutMode, attr_bool, attr_opt_i64, attr_str,
    elem_text, emu_i64_to_pt, find_child_local, find_descendant_named, parse_grad_fill,
    parse_pct_100k, parse_w14_text_outline, resolve_color_rgba_ex,
};

pub(crate) fn parse_textbox_body_layout_props(wsp: &OoxmlElement) -> TextboxBodyProps {
    parse_body_pr_props(find_child_local(wsp, "bodyPr"))
}

pub(super) fn parse_body_pr_props(body_pr: Option<&OoxmlElement>) -> TextboxBodyProps {
    let l_ins = body_pr
        .and_then(|bp| attr_opt_i64(Some(bp), "lIns"))
        .map_or(DEFAULT_TBX_LR_INSET_PT, emu_i64_to_pt)
        .max(0.0);
    let t_ins = body_pr
        .and_then(|bp| attr_opt_i64(Some(bp), "tIns"))
        .map_or(DEFAULT_TBX_TB_INSET_PT, emu_i64_to_pt)
        .max(0.0);
    let r_ins = body_pr
        .and_then(|bp| attr_opt_i64(Some(bp), "rIns"))
        .map_or(DEFAULT_TBX_LR_INSET_PT, emu_i64_to_pt)
        .max(0.0);
    let b_ins = body_pr
        .and_then(|bp| attr_opt_i64(Some(bp), "bIns"))
        .map_or(DEFAULT_TBX_TB_INSET_PT, emu_i64_to_pt)
        .max(0.0);
    let valign = body_pr
        .and_then(|bp| attr_str(bp, "anchor"))
        .map_or(TextboxVAlign::Top, |s| match s {
            "ctr" => TextboxVAlign::Center,
            "b" => TextboxVAlign::Bottom,
            _ => TextboxVAlign::Top,
        });
    let vert = body_pr
        .and_then(|bp| attr_str(bp, "vert"))
        .and_then(BodyTextVertical::parse_dml)
        .unwrap_or(BodyTextVertical::Horz);
    let num_cols = body_pr
        .and_then(|bp| attr_opt_i64(Some(bp), "numCol"))
        .unwrap_or(1)
        .clamp(1, 16) as usize;
    let col_space_pt = body_pr
        .and_then(|bp| attr_opt_i64(Some(bp), "spcCol"))
        .map_or(0.0, emu_i64_to_pt)
        .clamp(0.0, 144.0);
    let sp_autofit = body_pr.is_some_and(|bp| find_child_local(bp, "spAutoFit").is_some());
    let (font_scale, ln_spc_reduction) = body_pr
        .and_then(|bp| find_child_local(bp, "normAutofit"))
        .map_or((1.0_f32, 0.0_f32), |na| {
            let fs = attr_str(na, "fontScale")
                .and_then(parse_pct_100k)
                .map_or(1.0_f32, |v| {
                    (f64::from(v) / 100_000.0).clamp(0.05, 2.0) as f32
                });
            let lsr = attr_str(na, "lnSpcReduction")
                .and_then(parse_pct_100k)
                .map_or(0.0_f32, |v| {
                    (f64::from(v) / 100_000.0).clamp(0.0, 0.95) as f32
                });
            (fs, lsr)
        });
    TextboxBodyProps {
        l_ins,
        t_ins,
        r_ins,
        b_ins,
        valign,
        vert,
        num_cols,
        col_space_pt,
        sp_autofit,
        font_scale,
        ln_spc_reduction,
    }
}

pub(super) fn has_linked_txbx_followers(
    pkg: Option<&OoxmlPackage>,
    part_id: &PartId,
    chain_id: u32,
) -> bool {
    let Some(part) = pkg.and_then(|p| p.part(part_id)) else {
        return false;
    };
    let mut stack = vec![&part.root];
    while let Some(el) = stack.pop() {
        if el.local_name.as_ref() == "linkedTxbx"
            && attr_str(el, "id").and_then(|s| s.trim().parse::<u32>().ok()) == Some(chain_id)
        {
            return true;
        }
        for ch in &el.children {
            if let OoxmlNode::Element(cel) = ch {
                stack.push(cel);
            }
        }
    }
    false
}

pub(super) fn resolve_linked_textbox_meta(
    container: &OoxmlElement,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
) -> (Option<u32>, Option<u32>) {
    let Some(wsp) = find_descendant_named(container, "wsp") else {
        return (None, None);
    };
    if let Some(linked) = find_child_local(wsp, "linkedTxbx")
        && let Some(chain_id) = attr_str(linked, "id").and_then(|s| s.trim().parse::<u32>().ok())
    {
        let seq = attr_str(linked, "seq")
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(1);
        return (Some(chain_id), Some(seq));
    }
    if let Some(txbx) = find_child_local(wsp, "txbx")
        && let Some(chain_id) = attr_str(txbx, "id").and_then(|s| s.trim().parse::<u32>().ok())
        && has_linked_txbx_followers(pkg, part_id, chain_id)
    {
        return (Some(chain_id), Some(0));
    }
    (None, None)
}

pub(crate) fn vertical_textbox_h_shift(
    inner_w: f64,
    content_w: f64,
    vert_mode: rocx_fonts::VerticalLayoutMode,
    valign: TextboxVAlign,
) -> f64 {
    if vert_mode.stacks_right_to_left() {
        match valign {
            TextboxVAlign::Top => (inner_w - content_w).max(0.0),
            TextboxVAlign::Center => ((inner_w - content_w) * 0.5).max(0.0),
            TextboxVAlign::Bottom => 0.0,
        }
    } else {
        match valign {
            TextboxVAlign::Top => 0.0,
            TextboxVAlign::Center => ((inner_w - content_w) * 0.5).max(0.0),
            TextboxVAlign::Bottom => (inner_w - content_w).max(0.0),
        }
    }
}

pub(super) fn resolve_textbox_blocks_expanded<'b>(
    container: &OoxmlElement,
    shape_w: f64,
    shape_h: f64,
    textbox_depth: usize,
    layout_tbx: &mut Option<TextboxLayoutFn<'b>>,
) -> (Arc<[BlockBox]>, bool, f64, f64) {
    let Some(wsp) = find_descendant_named(container, "wsp")
        .or_else(|| find_descendant_named(container, "cxnSp"))
    else {
        return (Arc::from([]), false, shape_w, shape_h);
    };
    resolve_textbox_blocks_for_wsp(wsp, shape_w, shape_h, textbox_depth, layout_tbx)
}

pub(super) fn resolve_textbox_blocks_for_wsp<'b>(
    wsp: &OoxmlElement,
    shape_w: f64,
    shape_h: f64,
    textbox_depth: usize,
    layout_tbx: &mut Option<TextboxLayoutFn<'b>>,
) -> (Arc<[BlockBox]>, bool, f64, f64) {
    if textbox_depth >= MAX_SHAPE_TEXTBOX_DEPTH {
        return (Arc::from([]), false, shape_w, shape_h);
    }
    let Some(layout_fn) = layout_tbx.as_deref_mut() else {
        return (Arc::from([]), false, shape_w, shape_h);
    };
    let Some(txbx_content) =
        find_child_local(wsp, "txbx").and_then(|tx| find_child_local(tx, "txbxContent"))
    else {
        return (Arc::from([]), false, shape_w, shape_h);
    };

    let props = parse_textbox_body_layout_props(wsp);
    let inner_w = (shape_w - props.l_ins - props.r_ins).max(1.0);
    let inner_h = (shape_h - props.t_ins - props.b_ins).max(0.0);
    let vert_mode = props.vert.to_layout_mode();
    let col_w = if props.num_cols > 1 && !vert_mode.is_vertical_flow() {
        ((inner_w - props.col_space_pt * (props.num_cols - 1) as f64) / props.num_cols as f64)
            .max(1.0)
    } else {
        inner_w
    };
    let inline_budget = if vert_mode.is_vertical_flow() {
        inner_h.max(1.0)
    } else {
        col_w
    };
    let mut blocks = layout_fn(
        txbx_content,
        TextboxLayoutParams {
            inner_w: inline_budget,
            next_depth: textbox_depth + 1,
            vert_mode,
            font_scale: props.font_scale,
            ln_spc_reduction: props.ln_spc_reduction,
        },
    );
    if blocks.is_empty() {
        return (Arc::from([]), false, shape_w, shape_h);
    }

    if vert_mode.is_vertical_flow() {
        let min_x = blocks
            .iter()
            .map(|b| b.rect().x0)
            .fold(f64::INFINITY, f64::min);
        let max_x = blocks
            .iter()
            .map(|b| b.rect().x1)
            .fold(f64::NEG_INFINITY, f64::max);
        let content_w = if min_x.is_finite() && max_x.is_finite() {
            (max_x - min_x).max(0.0)
        } else {
            0.0
        };
        let (eff_w, has_overflow) = if props.sp_autofit && content_w > inner_w + 0.01 {
            (
                (content_w + props.l_ins + props.r_ins).clamp(shape_w, MAX_DRAWING_EXTENT_PT),
                false,
            )
        } else {
            (shape_w, content_w > inner_w + 0.01)
        };
        let eff_inner_w = (eff_w - props.l_ins - props.r_ins).max(1.0);
        let h_shift = vertical_textbox_h_shift(eff_inner_w, content_w, vert_mode, props.valign);
        let norm_dx = if min_x.is_finite() { -min_x } else { 0.0 };
        crate::section::shift_blocks_xy(&mut blocks, props.l_ins + norm_dx + h_shift, props.t_ins);
        return (Arc::from(blocks), has_overflow, eff_w, shape_h);
    }

    if props.num_cols > 1 {
        blocks = flow_blocks_into_columns(blocks, col_w, inner_h, props);
    }
    let content_h = compute_blocks_content_h(&blocks, props.num_cols);
    let (eff_h, has_overflow) = if props.sp_autofit && content_h > inner_h + 0.01 {
        (
            (content_h + props.t_ins + props.b_ins).clamp(shape_h, MAX_DRAWING_EXTENT_PT),
            false,
        )
    } else {
        (shape_h, content_h > inner_h + 0.01)
    };
    let eff_inner_h = (eff_h - props.t_ins - props.b_ins).max(0.0);
    let v_shift = match props.valign {
        TextboxVAlign::Top => 0.0,
        TextboxVAlign::Center => ((eff_inner_h - content_h) * 0.5).max(0.0),
        TextboxVAlign::Bottom => (eff_inner_h - content_h).max(0.0),
    };
    crate::section::shift_blocks_xy(&mut blocks, props.l_ins, props.t_ins + v_shift);
    (Arc::from(blocks), has_overflow, shape_w, eff_h)
}

pub(super) fn compute_blocks_content_h(blocks: &[BlockBox], num_cols: usize) -> f64 {
    if num_cols > 1 {
        let min_y = blocks
            .iter()
            .map(|b| b.rect().y0)
            .fold(f64::INFINITY, f64::min);
        let max_y = blocks
            .iter()
            .map(|b| b.rect().y1)
            .fold(f64::NEG_INFINITY, f64::max);
        if min_y.is_finite() && max_y.is_finite() {
            (max_y - min_y).max(0.0)
        } else {
            0.0
        }
    } else {
        blocks
            .iter()
            .map(|b| b.rect().y1)
            .fold(0.0_f64, f64::max)
            .max(blocks.iter().map(|b| b.rect().height()).sum())
    }
}

pub(super) fn flow_blocks_into_columns(
    blocks: Vec<BlockBox>,
    col_w: f64,
    inner_h: f64,
    props: TextboxBodyProps,
) -> Vec<BlockBox> {
    if props.num_cols <= 1 || blocks.is_empty() {
        return blocks;
    }
    let expanded = if blocks.len() == 1
        && let BlockBox::Paragraph(p) = &blocks[0]
        && p.lines.len() >= props.num_cols
    {
        split_single_para_into_line_blocks(p)
    } else {
        blocks
    };
    let total_h: f64 = expanded.iter().map(|b| b.rect().height()).sum();
    let target_col_h = if !props.sp_autofit && inner_h > 1.0 {
        inner_h
    } else {
        (total_h / props.num_cols as f64).max(1.0)
    };
    let mut out = Vec::with_capacity(expanded.len());
    let mut col_idx = 0usize;
    let mut cur_y = 0.0_f64;
    for mut blk in expanded {
        let r = blk.rect();
        let bh = r.height().max(0.0);
        if cur_y > 0.0 && cur_y + bh > target_col_h + 0.5 && col_idx + 1 < props.num_cols {
            col_idx += 1;
            cur_y = 0.0;
        }
        let target_x = col_idx as f64 * (col_w + props.col_space_pt);
        let dx = target_x - r.x0;
        let dy = cur_y - r.y0;
        crate::section::shift_blocks_xy(std::slice::from_mut(&mut blk), dx, dy);
        cur_y += bh;
        out.push(blk);
    }
    out
}

pub(super) fn split_single_para_into_line_blocks(p: &ParagraphBox) -> Vec<BlockBox> {
    let mut out = Vec::with_capacity(p.lines.len());
    for line in p.lines.iter() {
        let mut sub = p.clone();
        let l_rect = line.rect;
        sub.rect = l_rect;
        sub.content_rect = l_rect;
        sub.lines = Arc::from([line.clone()]);
        out.push(BlockBox::Paragraph(Arc::new(sub)));
    }
    out
}

pub(super) fn parse_dml_rpr_effects_with_defaults(
    rpr: Option<&OoxmlElement>,
    theme: &ThemeCatalog,
    defaults: &DmlTextStyleDefaults,
) -> DmlRunStyle {
    let default_color = defaults.color.unwrap_or_else(|| RgbColor::new(0, 0, 0));
    let Some(el) = rpr else {
        return DmlRunStyle {
            size_pt: 18.0,
            bold: false,
            italic: false,
            font_family: defaults.font_family.clone(),
            color: default_color,
            effects: None,
        };
    };
    let size_pt = attr_opt_i64(Some(el), "sz")
        .filter(|&v| v > 0)
        .map_or(18.0_f32, |v| ((v as f32) / 100.0).clamp(4.0, 200.0));
    let bold = attr_bool(el, "b");
    let italic = attr_bool(el, "i");
    let font_family = find_child_local(el, "latin")
        .and_then(|l| attr_str(l, "typeface"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|tf| {
            theme
                .resolve_font(tf)
                .map_or_else(|| tf.to_owned(), str::to_owned)
        })
        .or_else(|| defaults.font_family.clone());
    let mut color = default_color;
    let mut effects = TextEffectsSpec::default();
    let mut has_fx = false;
    if find_child_local(el, "noFill").is_some() {
        effects.text_fill = Some(TextFillEffect::NoFill);
        has_fx = true;
    } else if let Some(sf) = find_child_local(el, "solidFill")
        && let Some((c, alpha)) = resolve_color_rgba_ex(sf, theme, None)
    {
        color = c;
        if alpha < 0.999 {
            effects.text_fill = Some(TextFillEffect::Solid { color: c, alpha });
            has_fx = true;
        }
    } else if let Some(gf) = find_child_local(el, "gradFill")
        && let Some(fill) = parse_grad_fill(gf, theme, None)
    {
        match fill {
            ShapeFill::LinearGradient { angle_deg, stops } => {
                if let Some(first) = stops.first() {
                    color = first.color;
                }
                effects.text_fill = Some(TextFillEffect::LinearGradient { angle_deg, stops });
                has_fx = true;
            }
            ShapeFill::RadialGradient {
                center_x,
                center_y,
                stops,
            } => {
                if let Some(first) = stops.first() {
                    color = first.color;
                }
                effects.text_fill = Some(TextFillEffect::RadialGradient {
                    center_x,
                    center_y,
                    stops,
                });
                has_fx = true;
            }
            _ => {}
        }
    }
    if let Some(ln) = find_child_local(el, "ln")
        && find_child_local(ln, "noFill").is_none()
        && (find_child_local(ln, "solidFill").is_some()
            || find_child_local(ln, "gradFill").is_some())
    {
        effects.text_outline = Some(parse_w14_text_outline(ln, theme));
        has_fx = true;
    }
    DmlRunStyle {
        size_pt,
        bold,
        italic,
        font_family,
        color,
        effects: has_fx.then(|| Arc::new(effects)),
    }
}

pub(super) fn collect_dml_para_runs(
    para: &OoxmlElement,
    ctx: &DmlParaRunCtx<'_>,
) -> (Vec<PositionedRun>, f64, f64, f64) {
    let part_id = ctx.part_id;
    let drawing_id = ctx.drawing_id;
    let theme = ctx.theme;
    let measurer = ctx.measurer;
    let font_scale = ctx.font_scale;
    let def_rpr = find_child_local(para, "pPr").and_then(|pp| find_child_local(pp, "defRPr"));
    let mut runs = Vec::new();
    let mut cur_x = 0.0_f64;
    let mut max_asc = 0.0_f64;
    let mut max_desc = 0.0_f64;
    for ch in &para.children {
        let Some(r_el) = ch.as_element() else {
            continue;
        };
        if r_el.local_name.as_ref() != "r" {
            continue;
        }
        let text = find_child_local(r_el, "t")
            .map(elem_text)
            .unwrap_or_default();
        if text.is_empty() {
            continue;
        }
        let rpr = find_child_local(r_el, "rPr").or(def_rpr);
        let mut style = parse_dml_rpr_effects_with_defaults(rpr, theme, ctx.defaults);
        style.size_pt = (style.size_pt * font_scale).clamp(1.0, 200.0);
        let family = style.font_family.as_deref().unwrap_or("Calibri");
        let spec = FontFallbackSpec {
            ascii: Some(family),
            h_ansi: Some(family),
            east_asia: None,
            cs: Some(family),
            hint: None,
        };
        let opts = ShapingOptions {
            font_size_pt: f64::from(style.size_pt),
            char_scale_pct: 100.0,
            tracking_pt: 0.0,
            optional_ligatures: false,
            kerning_min_pt: None,
            bold: style.bold,
            italic: style.italic,
            small_caps: false,
            ..ShapingOptions::default()
        };
        let Ok(shaped) = measurer.shape_text(&text, &spec, false, Script::Common, &opts) else {
            continue;
        };
        let mut pen_x = cur_x;
        let mut glyphs = Vec::with_capacity(shaped.glyphs.len());
        for g in &shaped.glyphs {
            glyphs.push(GlyphPositionSlot {
                glyph_id: g.glyph_id,
                cluster_utf16: 0,
                x_pt: (pen_x + g.x_offset_pt) as f32,
                y_pt: g.y_offset_pt as f32,
                advance_pt: g.x_advance_pt as f32,
                utf16_len: 0,
            });
            pen_x += g.x_advance_pt;
        }
        let w = if glyphs.is_empty() {
            shaped.width_pt
        } else {
            pen_x - cur_x
        };
        let asc = shaped.ascent_pt.max(0.7 * f64::from(style.size_pt));
        let desc = shaped.descent_pt.max(0.18 * f64::from(style.size_pt));
        max_asc = max_asc.max(asc);
        max_desc = max_desc.max(desc);
        runs.push(PositionedRun {
            part_id: part_id.clone(),
            paragraph_id: drawing_id,
            utf16_start: 0,
            utf16_len: 0,
            is_rtl: false,
            x_pt: cur_x,
            baseline_y_pt: 0.0,
            width_pt: w,
            ascent_pt: asc,
            descent_pt: desc,
            font_key: shaped.font_key,
            font_size_pt: style.size_pt,
            synthesis: shaped.synthesis,
            color: style.color,
            underline: UnderlineStyle::None,
            underline_color: None,
            strike: false,
            double_strike: false,
            baseline_shift_pt: 0.0,
            vertical_align: VerticalAlign::Baseline,
            kind: PositionedRunKind::Text,
            revision_decoration: None,
            hyperlink_target: None,
            glyphs: Arc::from(glyphs),
            extras: PositionedRunExtras::pack(None, Some(Arc::new(text)), style.effects),
            vertical_orientation: rocx_fonts::VerticalRunOrientation::Horizontal,
            emphasis_mark: rocx_contracts::EmphasisMark::None,
            legacy_effects: LegacyTextEffects::default(),
        });
        cur_x += w;
    }
    (runs, cur_x, max_asc, max_desc)
}

pub(super) fn resolve_dml_txbody_blocks_expanded(
    container: &OoxmlElement,
    part_id: &PartId,
    drawing_id: NodeId,
    shape_w: f64,
    shape_h: f64,
    theme: &ThemeCatalog,
    measurer: Option<&dyn TextMeasurer>,
) -> (Arc<[BlockBox]>, bool, f64, f64) {
    let Some(tx_body) = find_descendant_named(container, "txBody") else {
        return (Arc::from([]), false, shape_w, shape_h);
    };
    resolve_dml_txbody_blocks_with_defaults(DmlTxBodyArgs {
        tx_body,
        part_id,
        drawing_id,
        shape_w,
        shape_h,
        theme,
        measurer,
        defaults: DmlTextStyleDefaults::default(),
    })
}

pub(super) fn resolve_dml_txbody_blocks_with_defaults(
    args: DmlTxBodyArgs<'_>,
) -> (Arc<[BlockBox]>, bool, f64, f64) {
    let tx_body = args.tx_body;
    let part_id = args.part_id;
    let drawing_id = args.drawing_id;
    let shape_w = args.shape_w;
    let shape_h = args.shape_h;
    let theme = args.theme;
    let Some(measurer) = args.measurer else {
        return (Arc::from([]), false, shape_w, shape_h);
    };
    let body_pr = find_child_local(tx_body, "bodyPr");
    let props = parse_body_pr_props(body_pr);
    let inner_w = (shape_w - props.l_ins - props.r_ins).max(1.0);
    let inner_h = (shape_h - props.t_ins - props.b_ins).max(0.0);
    let col_w = if props.num_cols > 1 {
        ((inner_w - props.col_space_pt * (props.num_cols - 1) as f64) / props.num_cols as f64)
            .max(1.0)
    } else {
        inner_w
    };
    let sp_mult = (1.0 - f64::from(props.ln_spc_reduction)).clamp(0.05, 1.0);
    let run_ctx = DmlParaRunCtx {
        part_id,
        drawing_id,
        theme,
        measurer,
        font_scale: props.font_scale,
        defaults: &args.defaults,
    };

    let mut lines = Vec::new();
    let mut cur_y = 0.0_f64;
    for ch in &tx_body.children {
        let Some(p_el) = ch.as_element() else {
            continue;
        };
        if p_el.local_name.as_ref() != "p" {
            continue;
        }
        let (mut runs, line_w, asc, desc) = collect_dml_para_runs(p_el, &run_ctx);
        if runs.is_empty() {
            continue;
        }
        let align = find_child_local(p_el, "pPr")
            .and_then(|pp| attr_str(pp, "algn"))
            .unwrap_or("l");
        let dx = match align {
            "ctr" => ((col_w - line_w) * 0.5).max(0.0),
            "r" => (col_w - line_w).max(0.0),
            _ => 0.0,
        };
        let baseline_y = cur_y + asc;
        for run in &mut runs {
            run.x_pt += dx;
            run.baseline_y_pt = baseline_y;
            let mut gs: Vec<GlyphPositionSlot> = run.glyphs.to_vec();
            for g in &mut gs {
                g.x_pt += dx as f32;
                g.y_pt += baseline_y as f32;
            }
            run.glyphs = Arc::from(gs);
        }
        let line_h = ((asc + desc) * sp_mult).max(1.0);
        let line_rect = Rect::new(0.0, cur_y, col_w, cur_y + line_h);
        let idx = lines.len();
        lines.push(LineBox {
            line_index: idx,
            rect: line_rect,
            baseline_y_pt: baseline_y,
            ascent_pt: asc,
            descent_pt: desc,
            is_rtl: false,
            is_last_line_of_paragraph: true,
            ended_by_manual_break: false,
            ended_by_page_break: false,
            ended_with_hyphen: false,
            utf16_start: 0,
            utf16_end: 0,
            runs: Arc::from(runs),
            spacers: Arc::from([]),
            list_bullet_image: None,
            tab_leaders: Arc::from([]),
            shadings: Arc::from([]),
            inline_borders: Arc::from([]),
            formatting_marks: Arc::from([]),
            proof_squiggles: Arc::from([]),
            language_spans: Arc::from([]),
            has_change_bar: false,
            change_bar_author_color: None,
            vertical_mode: VerticalLayoutMode::Horizontal,
        });
        cur_y += line_h;
    }
    if lines.is_empty() {
        return (Arc::from([]), false, shape_w, shape_h);
    }
    let para_rect = Rect::new(0.0, 0.0, col_w, cur_y);
    let mut blocks = vec![BlockBox::Paragraph(Arc::new(ParagraphBox {
        part_id: part_id.clone(),
        paragraph_id: drawing_id,
        style_id: None,
        rect: para_rect,
        content_rect: para_rect,
        utf16_len: 0,
        is_rtl: false,
        empty_line_height_pt: 12.0,
        empty_baseline_y_pt: 10.0,
        empty_caret_x_pt: 0.0,
        lines: Arc::from(lines),
        borders: Arc::from([]),
        shadings: Arc::from([]),
        proof_spans: Arc::from([]),
        proof_squiggles: Arc::from([]),
        space_before_collapsed_pt: 0.0,
        space_after_collapsed_pt: 0.0,
        contextual_spacing_applied: false,
        keep_next: false,
        keep_lines: false,
        page_break_before: false,
        redacted: false,
        vertical_mode: VerticalLayoutMode::Horizontal,
        sdt_controls: Arc::from([]),
    }))];
    if props.num_cols > 1 {
        blocks = flow_blocks_into_columns(blocks, col_w, inner_h, props);
    }
    let content_h = compute_blocks_content_h(&blocks, props.num_cols);
    let (eff_h, has_overflow) = if props.sp_autofit && content_h > inner_h + 0.01 {
        (
            (content_h + props.t_ins + props.b_ins).clamp(shape_h, MAX_DRAWING_EXTENT_PT),
            false,
        )
    } else {
        (shape_h, content_h > inner_h + 0.01)
    };
    let eff_inner_h = (eff_h - props.t_ins - props.b_ins).max(0.0);
    let v_shift = match props.valign {
        TextboxVAlign::Top => 0.0,
        TextboxVAlign::Center => ((eff_inner_h - content_h) * 0.5).max(0.0),
        TextboxVAlign::Bottom => (eff_inner_h - content_h).max(0.0),
    };
    crate::section::shift_blocks_xy(&mut blocks, props.l_ins, props.t_ins + v_shift);
    (Arc::from(blocks), has_overflow, shape_w, eff_h)
}

pub(super) fn parse_rel_h_token(tok: &str) -> DrawingAnchorRelH {
    match tok {
        "character" => DrawingAnchorRelH::Character,
        "margin" => DrawingAnchorRelH::Margin,
        "page" => DrawingAnchorRelH::Page,
        "leftMargin" => DrawingAnchorRelH::LeftMargin,
        "rightMargin" => DrawingAnchorRelH::RightMargin,
        "insideMargin" => DrawingAnchorRelH::InsideMargin,
        "outsideMargin" => DrawingAnchorRelH::OutsideMargin,
        _ => DrawingAnchorRelH::Column,
    }
}

pub(super) fn parse_rel_v_token(tok: &str) -> DrawingAnchorRelV {
    match tok {
        "line" => DrawingAnchorRelV::Line,
        "margin" => DrawingAnchorRelV::Margin,
        "page" => DrawingAnchorRelV::Page,
        "topMargin" => DrawingAnchorRelV::TopMargin,
        "bottomMargin" => DrawingAnchorRelV::BottomMargin,
        "insideMargin" => DrawingAnchorRelV::InsideMargin,
        "outsideMargin" => DrawingAnchorRelV::OutsideMargin,
        _ => DrawingAnchorRelV::Paragraph,
    }
}
