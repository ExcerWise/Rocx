use super::{
    AnchorPlacement, BTreeSet, BlockBox, DisplayCommand, FontFallbackSpec, FontRegistry, LineBox,
    MAX_BLOCK_DEPTH, OoxmlElement, OoxmlPackage, PageDisplayList, PageLayout, PaintCtx, PaintError,
    ParagraphBox, PositionedGlyph, PositionedRun, PositionedRunKind, Rgba8, ShadingBox,
    ShadingKind, ShapingOptions, StrokeDash, WatermarkBox, adapt_color_for_dark_canvas,
    fill_positive_rect, find_element_in_part, finite_rect_x_span, normalize_bcp47_tag,
    pack_synthesis_flags, paint_drawing_box, paint_paragraph, paint_shading_box, paint_subdocument,
    paint_table, positioned_run_page_rect, push_glyph_run, resolve_line_rule_span, rgb_to_rgba8,
    segment_paragraph_runs, shape_run,
};

pub(super) fn collect_foreign_langs_from_blocks(
    blocks: &[BlockBox],
    depth: usize,
    main_language: &str,
    out: &mut BTreeSet<String>,
) {
    if depth >= MAX_BLOCK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                for line in para.lines.iter() {
                    for span in line.language_spans.iter() {
                        let norm = normalize_bcp47_tag(span.lang.as_ref());
                        if norm != main_language {
                            out.insert(norm);
                        }
                    }
                }
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_foreign_langs_from_blocks(
                            &cell.blocks,
                            depth + 1,
                            main_language,
                            out,
                        );
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn run_non_main_language(
    line: &LineBox,
    run: &PositionedRun,
    main_language: &str,
) -> Option<String> {
    if matches!(
        run.kind,
        PositionedRunKind::Hidden
            | PositionedRunKind::ListMarker
            | PositionedRunKind::SyntheticHyphen
    ) || run.width_pt <= 0.0
        || run.utf16_len == 0
    {
        return None;
    }
    let r_start = run.utf16_start;
    let r_end = r_start.saturating_add(run.utf16_len);
    for span in line.language_spans.iter() {
        let s_start = span.utf16_start;
        let s_end = s_start.saturating_add(span.utf16_len);
        if r_start < s_end && s_start < r_end {
            let norm = normalize_bcp47_tag(span.lang.as_ref());
            if norm != main_language {
                return Some(norm);
            }
            return None;
        }
    }
    None
}

pub(super) fn flush_lang_bg_rect(
    rect: kurbo::Rect,
    base: Rgba8,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let adapted = adapt_color_for_dark_canvas(base, dark_canvas);
    let alpha = if dark_canvas { 58 } else { 38 };
    fill_positive_rect(
        rect,
        Rgba8::rgba(adapted.r, adapted.g, adapted.b, alpha),
        list,
    );
}

pub(super) fn paint_line_language_backgrounds(
    ctx: &PaintCtx<'_>,
    line: &LineBox,
    list: &mut PageDisplayList,
) {
    if ctx.language_tag.colors.is_empty() {
        return;
    }
    let mut active: Option<(String, kurbo::Rect, Rgba8)> = None;
    for run in line.runs.iter() {
        let Some(lang) = run_non_main_language(line, run, &ctx.language_tag.main_language) else {
            if let Some((_, rect, color)) = active.take() {
                flush_lang_bg_rect(rect, color, ctx.options.dark_canvas, list);
            }
            continue;
        };
        let Some(&color) = ctx.language_tag.colors.get(&lang) else {
            continue;
        };
        let Some(r) = positioned_run_page_rect(run, line.vertical_mode.is_vertical_flow()) else {
            continue;
        };
        let asc = run.ascent_pt.max(f64::from(run.font_size_pt) * 0.75);
        let r = kurbo::Rect::new(r.x0, r.y0 - 0.5, r.x1.max(r.x0 + asc * 0.1), r.y1 + 0.5);
        match &mut active {
            Some((cur_lang, cur_rect, _))
                if *cur_lang == lang && r.x0 <= cur_rect.x1 + 1.5 && cur_rect.x0 <= r.x1 + 1.5 =>
            {
                cur_rect.x0 = cur_rect.x0.min(r.x0);
                cur_rect.x1 = cur_rect.x1.max(r.x1);
                cur_rect.y0 = cur_rect.y0.min(r.y0);
                cur_rect.y1 = cur_rect.y1.max(r.y1);
            }
            _ => {
                if let Some((_, prev_rect, prev_color)) = active.take() {
                    flush_lang_bg_rect(prev_rect, prev_color, ctx.options.dark_canvas, list);
                }
                active = Some((lang, r, color));
            }
        }
    }
    if let Some((_, rect, color)) = active {
        flush_lang_bg_rect(rect, color, ctx.options.dark_canvas, list);
    }
}

pub(super) fn paint_page_language_tags(
    ctx: &PaintCtx<'_>,
    page: &PageLayout,
    list: &mut PageDisplayList,
) {
    if ctx.language_tag.colors.is_empty() {
        return;
    }
    let mut occupied_pills: Vec<(f64, f64)> = Vec::new();
    for col in page.columns.iter() {
        paint_language_tag_blocks(ctx, page, &col.blocks, 0, &mut occupied_pills, list);
    }
    paint_language_tag_blocks(ctx, page, &page.footnotes, 0, &mut occupied_pills, list);
    paint_language_tag_blocks(ctx, page, &page.endnotes, 0, &mut occupied_pills, list);
}

pub(super) fn paint_language_tag_blocks(
    ctx: &PaintCtx<'_>,
    page: &PageLayout,
    blocks: &[BlockBox],
    depth: usize,
    occupied_pills: &mut Vec<(f64, f64)>,
    list: &mut PageDisplayList,
) {
    if depth >= MAX_BLOCK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                paint_paragraph_language_tags(ctx, page, para, occupied_pills, list);
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        paint_language_tag_blocks(
                            ctx,
                            page,
                            &cell.blocks,
                            depth + 1,
                            occupied_pills,
                            list,
                        );
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn line_non_main_languages(ctx: &PaintCtx<'_>, line: &LineBox) -> Vec<String> {
    let mut langs = Vec::new();
    for run in line.runs.iter() {
        if let Some(norm) = run_non_main_language(line, run, &ctx.language_tag.main_language)
            && !langs.contains(&norm)
        {
            langs.push(norm);
        }
    }
    langs
}

pub(super) fn collect_paragraph_lang_spans(
    ctx: &PaintCtx<'_>,
    para: &ParagraphBox,
    page_height_pt: f64,
) -> Vec<(f64, f64, String)> {
    let mut finished: Vec<(f64, f64, String)> = Vec::new();
    let mut open: Vec<(f64, f64, String)> = Vec::new();

    for line in para.lines.iter() {
        if !line.rect.y0.is_finite() || !line.rect.y1.is_finite() || !page_height_pt.is_finite() {
            continue;
        }
        let ly0 = line
            .rect
            .y0
            .min(line.rect.y1)
            .clamp(1.0, (page_height_pt - 2.0).max(1.0));
        let ly1 = line
            .rect
            .y0
            .max(line.rect.y1)
            .clamp(ly0 + 2.0, page_height_pt.max(ly0 + 2.0));
        let langs = line_non_main_languages(ctx, line);

        let mut next_open = Vec::new();
        for (oy0, oy1, olang) in open {
            if langs.contains(&olang) {
                next_open.push((oy0.min(ly0), oy1.max(ly1), olang));
            } else {
                finished.push((oy0, oy1, olang));
            }
        }
        for lang in langs {
            if !next_open.iter().any(|(_, _, l)| *l == lang) {
                next_open.push((ly0, ly1, lang));
            }
        }
        open = next_open;
    }
    finished.extend(open);
    finished
}

pub(super) fn paint_paragraph_language_tags(
    ctx: &PaintCtx<'_>,
    page: &PageLayout,
    para: &ParagraphBox,
    occupied_pills: &mut Vec<(f64, f64)>,
    list: &mut PageDisplayList,
) {
    let spans = collect_paragraph_lang_spans(ctx, para, page.height_pt);
    if spans.is_empty() {
        return;
    }
    let place_right = ctx.options.visual_aids.show_style_spotlight;
    let bar_w = 2.5_f64;
    let bar_x0 = if place_right {
        let right_x = if page.content_rect.x1.is_finite() {
            page.content_rect.x1
        } else if para.content_rect.x1.is_finite() {
            para.content_rect.x1
        } else {
            (page.width_pt - 72.0).max(72.0)
        };
        (right_x + 3.5).min((page.width_pt - bar_w - 1.0).max(2.0))
    } else {
        let left_x = if page.content_rect.x0.is_finite() {
            page.content_rect.x0
        } else if para.content_rect.x0.is_finite() {
            para.content_rect.x0
        } else {
            72.0
        };
        (left_x - 6.0)
            .max(2.0)
            .min((page.width_pt - bar_w - 1.0).max(2.0))
    };

    for (y0, y1, lang) in spans {
        let Some(&base_color) = ctx.language_tag.colors.get(&lang) else {
            continue;
        };
        let accent = adapt_color_for_dark_canvas(base_color, ctx.options.dark_canvas);
        fill_positive_rect(
            kurbo::Rect::new(bar_x0, y0, bar_x0 + bar_w, y1),
            accent,
            list,
        );
        let badge = ctx
            .language_tag
            .badges
            .get(&lang)
            .map_or(lang.as_str(), String::as_str);
        emit_language_tag_badge(
            ctx,
            page.width_pt,
            page.height_pt,
            badge,
            (bar_x0, bar_w, y0),
            place_right,
            accent,
            occupied_pills,
            list,
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_language_tag_badge(
    ctx: &PaintCtx<'_>,
    page_width_pt: f64,
    page_height_pt: f64,
    tag: &str,
    bar_geom: (f64, f64, f64),
    place_right: bool,
    accent: Rgba8,
    occupied_pills: &mut Vec<(f64, f64)>,
    list: &mut PageDisplayList,
) {
    let (bar_x0, bar_w, bar_y0) = bar_geom;
    let font_size_pt = 6.5_f32;
    let fallback = FontFallbackSpec::default();
    let script_runs = segment_paragraph_runs(tag, false, &fallback);
    let mut shaped_runs = Vec::new();
    let mut text_w = 0.0_f64;
    let mut max_asc = 4.8_f64;
    let mut max_desc = 1.2_f64;
    for sr in script_runs {
        let slice = &tag[sr.byte_range];
        let opts = ShapingOptions {
            font_size_pt: f64::from(font_size_pt),
            ..ShapingOptions::default()
        };
        if let Ok(shaped) = shape_run(ctx.fonts, slice, &fallback, false, sr.script, &opts) {
            text_w += shaped.width_pt;
            max_asc = max_asc.max(shaped.ascent_pt);
            max_desc = max_desc.max(shaped.descent_pt);
            shaped_runs.push(shaped);
        }
    }

    let pill_w = (text_w + 6.0).clamp(14.0, 38.0);
    let pill_h = (max_asc + max_desc + 2.5).clamp(9.0, 13.0);
    let pill_x0 = if place_right {
        (bar_x0 + bar_w + 4.0).min((page_width_pt - pill_w - 1.5).max(1.5))
    } else {
        (bar_x0 - pill_w - 6.0).max(1.5)
    };
    let mut pill_y0 = bar_y0.max(1.0);
    for &(oy0, oy1) in occupied_pills.iter() {
        if pill_y0 < oy1 + 1.0 && pill_y0 + pill_h > oy0 - 1.0 {
            pill_y0 = (oy1 + 1.5).min((page_height_pt - pill_h - 1.0).max(1.0));
        }
    }
    occupied_pills.push((pill_y0, pill_y0 + pill_h));

    let pill_rect = kurbo::Rect::new(pill_x0, pill_y0, pill_x0 + pill_w, pill_y0 + pill_h);
    let pill_bg = if ctx.options.dark_canvas {
        Rgba8::rgba(accent.r / 4, accent.g / 4, accent.b / 4, 235)
    } else {
        Rgba8::rgba(255, 255, 255, 238)
    };
    list.push(DisplayCommand::FillRect {
        rect: pill_rect,
        color: pill_bg,
    });
    list.push(DisplayCommand::StrokeRect {
        rect: pill_rect,
        color: accent,
        width_pt: 0.6,
    });
    let mut pen_x = pill_x0 + ((pill_w - text_w) * 0.5).max(2.0);
    let baseline_y = pill_y0 + (pill_h + max_asc - max_desc) * 0.5;
    for shaped in shaped_runs {
        emit_shaped_watermark_run(&shaped, pen_x, baseline_y, font_size_pt, accent, list);
        pen_x += shaped.width_pt;
    }
}

pub(super) fn emit_direct_override_indicators(
    para: &ParagraphBox,
    page_height_pt: f64,
    accent: Rgba8,
    tag_rect: kurbo::Rect,
    list: &mut PageDisplayList,
) {
    let badge = kurbo::Rect::new(
        (tag_rect.x1 - 2.5).max(tag_rect.x0),
        tag_rect.y0,
        tag_rect.x1,
        (tag_rect.y0 + 2.5).min(tag_rect.y1),
    );
    fill_positive_rect(badge, accent, list);

    let mut emitted_line = false;
    for line in para.lines.iter() {
        let Some((x0, x1)) = resolve_line_rule_span(line, para) else {
            continue;
        };
        if !line.baseline_y_pt.is_finite() || x1 <= x0 + 1.0 {
            continue;
        }
        let y =
            (line.baseline_y_pt + line.descent_pt.max(1.5)).min((page_height_pt - 1.0).max(1.0));
        let mut path = kurbo::BezPath::new();
        path.move_to((x0, y));
        path.line_to((x1, y));
        list.push(DisplayCommand::StrokePathStyled {
            path,
            color: accent,
            width_pt: 0.75,
            dash: StrokeDash::Dotted,
        });
        emitted_line = true;
    }
    if !emitted_line
        && let Some((x0, x1)) = finite_rect_x_span(para.content_rect)
        && para.empty_baseline_y_pt.is_finite()
    {
        let y = (para.empty_baseline_y_pt + 2.0).min((page_height_pt - 1.0).max(1.0));
        let mut path = kurbo::BezPath::new();
        path.move_to((x0, y));
        path.line_to((x1, y));
        list.push(DisplayCommand::StrokePathStyled {
            path,
            color: accent,
            width_pt: 0.75,
            dash: StrokeDash::Dotted,
        });
    }
}

pub(super) fn paragraph_has_direct_formatting(pkg: &OoxmlPackage, para: &ParagraphBox) -> bool {
    let Some(part) = pkg.part(&para.part_id) else {
        return false;
    };
    let Some(p_elem) = find_element_in_part(part, para.paragraph_id) else {
        return false;
    };
    element_has_direct_ppr_override(p_elem) || element_has_direct_rpr_override(p_elem, 0)
}

pub(super) fn is_ignored_ppr_child(local: &str) -> bool {
    matches!(local, "pStyle" | "rPr" | "sectPr" | "pPrChange")
}

pub(super) fn is_ignored_rpr_child(local: &str) -> bool {
    matches!(local, "rStyle" | "rPrChange" | "noProof" | "lang")
}

pub(super) fn element_has_direct_ppr_override(p_elem: &OoxmlElement) -> bool {
    for child in &p_elem.children {
        let Some(ppr) = child.as_element() else {
            continue;
        };
        if !ppr.is_wml("pPr") {
            continue;
        }
        for prop in &ppr.children {
            let Some(el) = prop.as_element() else {
                continue;
            };
            if el.is_wml("rPr") {
                if el
                    .children
                    .iter()
                    .filter_map(|c| c.as_element())
                    .any(|r| !is_ignored_rpr_child(&r.local_name))
                {
                    return true;
                }
            } else if !is_ignored_ppr_child(&el.local_name) {
                return true;
            }
        }
    }
    false
}

pub(super) fn element_has_direct_rpr_override(elem: &OoxmlElement, depth: usize) -> bool {
    if depth >= MAX_BLOCK_DEPTH {
        return false;
    }
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("r") {
            for r_child in &ce.children {
                if let Some(rpr) = r_child.as_element()
                    && rpr.is_wml("rPr")
                    && rpr
                        .children
                        .iter()
                        .filter_map(|c| c.as_element())
                        .any(|prop| !is_ignored_rpr_child(&prop.local_name))
                {
                    return true;
                }
            }
        } else if !ce.is_wml("pPr") && element_has_direct_rpr_override(ce, depth + 1) {
            return true;
        }
    }
    false
}

pub(super) fn paint_floating_anchors(
    ctx: &mut PaintCtx<'_>,
    anchors: &[AnchorPlacement],
    behind_doc: bool,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    for anchor in anchors {
        if anchor.behind_doc == behind_doc
            && let Some(drawing) = &anchor.drawing
        {
            paint_drawing_box(ctx, drawing, 0, list)?;
        }
    }
    Ok(())
}

pub(super) fn paint_watermark(
    wm: &WatermarkBox,
    fonts: &FontRegistry,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    if wm.text.is_empty() || wm.font_size_pt <= 0.0 || !wm.font_size_pt.is_finite() {
        return Ok(());
    }
    let fallback = FontFallbackSpec {
        ascii: Some(wm.font_family.as_ref()),
        h_ansi: Some(wm.font_family.as_ref()),
        ..FontFallbackSpec::default()
    };
    let script_runs = segment_paragraph_runs(&wm.text, false, &fallback);
    if script_runs.is_empty() {
        return Ok(());
    }

    let mut shaped_runs = Vec::with_capacity(script_runs.len());
    let mut total_w = 0.0_f64;
    let mut max_asc = 0.0_f64;
    let mut max_desc = 0.0_f64;
    for sr in script_runs {
        let slice = &wm.text[sr.byte_range];
        let is_rtl = (sr.bidi_level % 2) == 1;
        let opts = ShapingOptions {
            font_size_pt: f64::from(wm.font_size_pt),
            ..ShapingOptions::default()
        };
        let shaped = shape_run(fonts, slice, &fallback, is_rtl, sr.script, &opts)
            .map_err(|err| PaintError::FontShaping(err.to_string()))?;
        total_w += shaped.width_pt;
        max_asc = max_asc.max(shaped.ascent_pt);
        max_desc = max_desc.max(shaped.descent_pt);
        shaped_runs.push(shaped);
    }

    let center = wm.rect.center();
    let start_x = center.x - total_w * 0.5;
    let baseline_y = center.y + (max_asc - max_desc) * 0.5;
    let color = adapt_color_for_dark_canvas(rgb_to_rgba8(wm.color), dark_canvas);
    let has_rotation = wm.rotation_deg.abs() > 1e-6;
    let opacity = wm.opacity.clamp(0.0, 1.0);
    let has_opacity = opacity < 1.0 - f32::EPSILON;

    if has_rotation {
        let rot = kurbo::Affine::translate((center.x, center.y))
            * kurbo::Affine::rotate(wm.rotation_deg.to_radians())
            * kurbo::Affine::translate((-center.x, -center.y));
        list.push(DisplayCommand::PushTransform(rot));
    }
    if has_opacity {
        list.push(DisplayCommand::PushOpacity(opacity));
    }

    let mut pen_x = start_x;
    for shaped in shaped_runs {
        emit_shaped_watermark_run(&shaped, pen_x, baseline_y, wm.font_size_pt, color, list);
        pen_x += shaped.width_pt;
    }

    if has_opacity {
        list.push(DisplayCommand::PopOpacity);
    }
    if has_rotation {
        list.push(DisplayCommand::PopTransform);
    }
    Ok(())
}

pub(super) fn emit_shaped_watermark_run(
    shaped: &rocx_fonts::ShapedRun,
    start_x: f64,
    baseline_y: f64,
    size_pt: f32,
    color: Rgba8,
    list: &mut PageDisplayList,
) {
    if shaped.font_spans.is_empty() {
        let mut glyph_x = start_x;
        let mut glyphs = Vec::with_capacity(shaped.glyphs.len());
        for g in &shaped.glyphs {
            glyphs.push(PositionedGlyph {
                glyph_id: g.glyph_id,
                x: (glyph_x + g.x_offset_pt) as f32,
                y: (baseline_y - g.y_offset_pt) as f32,
            });
            glyph_x += g.x_advance_pt;
        }
        push_glyph_run(
            shaped.font_key.0,
            size_pt,
            color,
            pack_synthesis_flags(shaped.synthesis),
            &[],
            glyphs,
            list,
        );
        return;
    }
    let mut span_cursor = start_x;
    for span in &shaped.font_spans {
        let slice = shaped
            .glyphs
            .get(span.glyph_start..span.glyph_end)
            .unwrap_or(&[]);
        if slice.is_empty() {
            continue;
        }
        let mut glyphs = Vec::with_capacity(slice.len());
        for g in slice {
            glyphs.push(PositionedGlyph {
                glyph_id: g.glyph_id,
                x: (span_cursor + g.x_offset_pt) as f32,
                y: (baseline_y - g.y_offset_pt) as f32,
            });
            span_cursor += g.x_advance_pt;
        }
        push_glyph_run(
            span.font_key.0,
            size_pt,
            color,
            pack_synthesis_flags(span.synthesis),
            &[],
            glyphs,
            list,
        );
    }
}

pub(super) fn find_para_shading(para: &ParagraphBox) -> Option<&ShadingBox> {
    para.shadings
        .iter()
        .find(|s| s.kind == ShadingKind::Paragraph && s.rect.width() > 0.0 && s.rect.height() > 0.0)
}

pub(super) fn paint_blocks(
    ctx: &mut PaintCtx<'_>,
    blocks: &[BlockBox],
    depth: usize,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    if depth >= MAX_BLOCK_DEPTH {
        return Ok(());
    }
    let mut idx = 0usize;
    while idx < blocks.len() {
        if let BlockBox::Paragraph(first_para) = &blocks[idx]
            && let Some(first_sh) = find_para_shading(first_para)
        {
            let mut cur_y0 = first_sh.rect.y0;
            let mut cur_y1 = first_sh.rect.y1;
            let mut end = idx + 1;
            while end < blocks.len() {
                let BlockBox::Paragraph(next_para) = &blocks[end] else {
                    break;
                };
                let Some(next_sh) = find_para_shading(next_para) else {
                    break;
                };
                if next_sh.color != first_sh.color
                    || next_sh.pattern != first_sh.pattern
                    || (next_sh.rect.x0 - first_sh.rect.x0).abs() > 0.05
                    || (next_sh.rect.x1 - first_sh.rect.x1).abs() > 0.05
                    || next_sh.rect.y0 < cur_y0 - 0.05
                    || next_sh.rect.y0 > cur_y1 + 0.05
                {
                    break;
                }
                cur_y0 = cur_y0.min(next_sh.rect.y0);
                cur_y1 = cur_y1.max(next_sh.rect.y1);
                end += 1;
            }
            if end - idx >= 2 {
                let merged_rect =
                    kurbo::Rect::new(first_sh.rect.x0, cur_y0, first_sh.rect.x1, cur_y1);
                paint_shading_box(
                    merged_rect,
                    first_sh.color,
                    first_sh.pattern,
                    ctx.options.dark_canvas,
                    ctx.diagnostics.as_mut(),
                    list,
                );
                for blk in &blocks[idx..end] {
                    if let BlockBox::Paragraph(para) = blk {
                        paint_paragraph(ctx, para, depth, true, list)?;
                    }
                }
                idx = end;
                continue;
            }
        }
        match &blocks[idx] {
            BlockBox::Paragraph(para) => paint_paragraph(ctx, para, depth, false, list)?,
            BlockBox::Table(table) => paint_table(ctx, table, depth, list)?,
            BlockBox::SubDocument(subdoc) => paint_subdocument(ctx, subdoc, list),
        }
        idx += 1;
    }
    Ok(())
}
