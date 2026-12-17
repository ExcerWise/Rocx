use super::{
    BTreeMap, BTreeSet, BlockBox, BorderBox, BorderEdgeKind, BreakLabelCandidate, DisplayCommand,
    DocumentLayout, FontFallbackSpec, FontRegistry, FormattingMarkKind, GridConfig,
    LanguageTagPaintState, MAX_BLOCK_DEPTH, MAX_BREAK_LABELS_PER_PAGE,
    MAX_VISUAL_AID_LINES_PER_AXIS, OoxmlPackage, PageDisplayList, PageLayout, PaintCtx,
    ParagraphBox, Rgba8, ShapingOptions, StrokeDash, TableBox, adapt_color_for_dark_canvas,
    build_language_short_badges, collect_foreign_langs_from_blocks, column_ends_with_section_break,
    emit_direct_override_indicators, emit_shaped_watermark_run, fill_positive_rect,
    finite_rect_x_span, language_tag_color_map, paragraph_has_direct_formatting,
    resolve_document_main_language, resolve_line_rule_span, sanitize_spacing_pt,
    segment_paragraph_runs, shape_run, style_spotlight_color,
};

pub(super) fn is_finite_positive_rect(rect: kurbo::Rect) -> bool {
    rect.x0.is_finite()
        && rect.y0.is_finite()
        && rect.x1.is_finite()
        && rect.y1.is_finite()
        && rect.x1 > rect.x0 + 0.5
        && rect.y1 > rect.y0 + 0.5
}

pub(super) fn clamped_visual_aid_area(page: &PageLayout) -> Option<kurbo::Rect> {
    if !page.width_pt.is_finite()
        || !page.height_pt.is_finite()
        || page.width_pt <= 1.0
        || page.height_pt <= 1.0
    {
        return None;
    }
    let page_rect = kurbo::Rect::new(0.0, 0.0, page.width_pt, page.height_pt);
    let candidate = if is_finite_positive_rect(page.content_rect) {
        kurbo::Rect::new(
            page.content_rect.x0.clamp(0.0, page.width_pt),
            page.content_rect.y0.clamp(0.0, page.height_pt),
            page.content_rect.x1.clamp(0.0, page.width_pt),
            page.content_rect.y1.clamp(0.0, page.height_pt),
        )
    } else {
        page_rect
    };
    is_finite_positive_rect(candidate).then_some(candidate)
}

pub(super) fn paint_page_visual_aids_behind_text(
    ctx: &PaintCtx<'_>,
    page: &PageLayout,
    suppress_chrome: bool,
    list: &mut PageDisplayList,
) {
    let aids = ctx.options.visual_aids;
    let dark = ctx.options.dark_canvas;
    if let Some(area) = clamped_visual_aid_area(page) {
        if aids.show_gridlines {
            paint_layout_gridlines(area, aids.grid_spacing_pt, dark, list);
        }
        if aids.show_baseline_grid {
            paint_baseline_grid(area, aids.baseline_step_pt, dark, list);
        }
        if aids.show_text_boundaries {
            paint_text_boundaries(page, area, suppress_chrome, dark, list);
        }
    }
    if aids.show_table_boundaries {
        paint_table_boundaries(page, suppress_chrome, dark, list);
    }
}

pub(super) fn paint_layout_gridlines(
    area: kurbo::Rect,
    spacing_pt: f32,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let step = sanitize_spacing_pt(spacing_pt, GridConfig::DEFAULT_GRID_SPACING_PT);
    let mut path = kurbo::BezPath::new();
    for k in 0..MAX_VISUAL_AID_LINES_PER_AXIS {
        let x = area.x0 + (k as f64) * step;
        if x > area.x1 + 0.01 {
            break;
        }
        path.move_to((x, area.y0));
        path.line_to((x, area.y1));
    }
    for k in 0..MAX_VISUAL_AID_LINES_PER_AXIS {
        let y = area.y0 + (k as f64) * step;
        if y > area.y1 + 0.01 {
            break;
        }
        path.move_to((area.x0, y));
        path.line_to((area.x1, y));
    }
    if !path.is_empty() {
        let color = if dark_canvas {
            Rgba8::rgba(148, 163, 184, 72)
        } else {
            Rgba8::rgba(148, 163, 184, 96)
        };
        list.push(DisplayCommand::StrokePath {
            path,
            color,
            width_pt: 0.5,
        });
    }
}

pub(super) fn paint_baseline_grid(
    area: kurbo::Rect,
    step_pt: f32,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let step = sanitize_spacing_pt(step_pt, GridConfig::DEFAULT_BASELINE_STEP_PT);
    let mut path = kurbo::BezPath::new();
    for k in 1..=MAX_VISUAL_AID_LINES_PER_AXIS {
        let y = area.y0 + (k as f64) * step;
        if y > area.y1 + 0.01 {
            break;
        }
        path.move_to((area.x0, y));
        path.line_to((area.x1, y));
    }
    if !path.is_empty() {
        let color = if dark_canvas {
            Rgba8::rgba(96, 165, 250, 88)
        } else {
            Rgba8::rgba(59, 130, 246, 84)
        };
        list.push(DisplayCommand::StrokePath {
            path,
            color,
            width_pt: 0.5,
        });
    }
}

pub(super) fn append_rect_outline_to_path(rect: kurbo::Rect, path: &mut kurbo::BezPath) {
    if !is_finite_positive_rect(rect) {
        return;
    }
    path.move_to((rect.x0, rect.y0));
    path.line_to((rect.x1, rect.y0));
    path.line_to((rect.x1, rect.y1));
    path.line_to((rect.x0, rect.y1));
    path.close_path();
}

pub(super) fn paint_text_boundaries(
    page: &PageLayout,
    area: kurbo::Rect,
    suppress_chrome: bool,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let color = if dark_canvas {
        Rgba8::rgba(156, 163, 175, 130)
    } else {
        Rgba8::rgba(140, 146, 156, 150)
    };
    let tick = 10.0_f64;
    let mut ticks = kurbo::BezPath::new();
    let corners = [
        (area.x0, area.y0, -1.0, -1.0),
        (area.x1, area.y0, 1.0, -1.0),
        (area.x0, area.y1, -1.0, 1.0),
        (area.x1, area.y1, 1.0, 1.0),
    ];
    for (cx, cy, sx, sy) in corners {
        let hx = (cx + sx * tick).clamp(0.0, page.width_pt);
        if (hx - cx).abs() > 1.0 {
            ticks.move_to((cx, cy));
            ticks.line_to((hx, cy));
        }
        let vy = (cy + sy * tick).clamp(0.0, page.height_pt);
        if (vy - cy).abs() > 1.0 {
            ticks.move_to((cx, cy));
            ticks.line_to((cx, vy));
        }
    }
    if !ticks.is_empty() {
        list.push(DisplayCommand::StrokePath {
            path: ticks,
            color,
            width_pt: 0.65,
        });
    }

    let mut rules = kurbo::BezPath::new();
    for col in page.columns.iter() {
        append_rect_outline_to_path(col.rect, &mut rules);
    }
    if !suppress_chrome {
        for hf in page.headers.iter().chain(page.footers.iter()) {
            append_rect_outline_to_path(hf.rect, &mut rules);
        }
    }
    if !rules.is_empty() {
        list.push(DisplayCommand::StrokePathStyled {
            path: rules,
            color,
            width_pt: 0.6,
            dash: StrokeDash::Dashed,
        });
    }
}

pub(super) fn paint_table_boundaries(
    page: &PageLayout,
    suppress_chrome: bool,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let mut path = kurbo::BezPath::new();
    let mut seen_edges = BTreeSet::new();
    if !suppress_chrome {
        for hf in page.headers.iter().chain(page.footers.iter()) {
            collect_table_boundaries_in_blocks(&hf.blocks, 0, &mut seen_edges, &mut path);
        }
    }
    for col in page.columns.iter() {
        collect_table_boundaries_in_blocks(&col.blocks, 0, &mut seen_edges, &mut path);
    }
    collect_table_boundaries_in_blocks(&page.note_separator_blocks, 0, &mut seen_edges, &mut path);
    collect_table_boundaries_in_blocks(&page.footnotes, 0, &mut seen_edges, &mut path);
    collect_table_boundaries_in_blocks(&page.endnotes, 0, &mut seen_edges, &mut path);
    for anchor in page.floating_anchors.iter() {
        if let Some(drawing) = &anchor.drawing {
            collect_table_boundaries_in_blocks(
                &drawing.textbox_blocks,
                0,
                &mut seen_edges,
                &mut path,
            );
        }
    }
    if !path.is_empty() {
        let color = if dark_canvas {
            Rgba8::rgba(148, 163, 184, 120)
        } else {
            Rgba8::rgba(148, 163, 184, 150)
        };
        list.push(DisplayCommand::StrokePathStyled {
            path,
            color,
            width_pt: 0.55,
            dash: StrokeDash::Dotted,
        });
    }
}

pub(super) fn collect_table_boundaries_in_blocks(
    blocks: &[BlockBox],
    depth: usize,
    seen_edges: &mut BTreeSet<(i64, i64, i64, i64)>,
    path: &mut kurbo::BezPath,
) {
    if depth >= MAX_BLOCK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                collect_table_boundaries_in_para(para, depth, seen_edges, path);
            }
            BlockBox::Table(table) => {
                collect_borderless_table_edges(table, seen_edges, path);
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_table_boundaries_in_blocks(
                            &cell.blocks,
                            depth + 1,
                            seen_edges,
                            path,
                        );
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn collect_table_boundaries_in_para(
    para: &ParagraphBox,
    depth: usize,
    seen_edges: &mut BTreeSet<(i64, i64, i64, i64)>,
    path: &mut kurbo::BezPath,
) {
    for line in para.lines.iter() {
        for sp in line.spacers.iter() {
            if let rocx_layout::InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                collect_table_boundaries_in_blocks(&db.textbox_blocks, depth + 1, seen_edges, path);
            }
        }
    }
}

pub(super) fn is_visible_border(border: &BorderBox) -> bool {
    if !border.width_pt.is_finite() || border.width_pt <= 0.0 {
        return false;
    }
    let val = border.style_val.as_ref();
    !val.eq_ignore_ascii_case("none") && !val.eq_ignore_ascii_case("nil")
}

pub(super) fn border_covers_horizontal_edge(border: &BorderBox, y: f64, x0: f64, x1: f64) -> bool {
    let r = border.rect;
    let mid_y = (r.y0 + r.y1) * 0.5;
    (mid_y - y).abs() <= 2.0 && r.x1.min(x1) - r.x0.max(x0) > 1.0
}

pub(super) fn border_covers_vertical_edge(border: &BorderBox, x: f64, y0: f64, y1: f64) -> bool {
    let r = border.rect;
    let mid_x = (r.x0 + r.x1) * 0.5;
    (mid_x - x).abs() <= 2.0 && r.y1.min(y1) - r.y0.max(y0) > 1.0
}

pub(super) fn push_unique_segment(
    seen_edges: &mut BTreeSet<(i64, i64, i64, i64)>,
    path: &mut kurbo::BezPath,
    a: (f64, f64),
    b: (f64, f64),
) {
    let ka = ((a.0 * 10.0).round() as i64, (a.1 * 10.0).round() as i64);
    let kb = ((b.0 * 10.0).round() as i64, (b.1 * 10.0).round() as i64);
    let key = if ka <= kb {
        (ka.0, ka.1, kb.0, kb.1)
    } else {
        (kb.0, kb.1, ka.0, ka.1)
    };
    if seen_edges.insert(key) {
        path.move_to(a);
        path.line_to(b);
    }
}

pub(super) fn collect_borderless_table_edges(
    table: &TableBox,
    seen_edges: &mut BTreeSet<(i64, i64, i64, i64)>,
    path: &mut kurbo::BezPath,
) {
    let visible: Vec<&BorderBox> = table
        .borders
        .iter()
        .filter(|b| b.edge == BorderEdgeKind::TableCell && is_visible_border(b))
        .collect();
    for row in table.rows.iter() {
        for cell in row.cells.iter() {
            let r = cell.rect;
            if !is_finite_positive_rect(r) {
                continue;
            }
            if !visible
                .iter()
                .any(|b| border_covers_horizontal_edge(b, r.y0, r.x0, r.x1))
            {
                push_unique_segment(seen_edges, path, (r.x0, r.y0), (r.x1, r.y0));
            }
            if !visible
                .iter()
                .any(|b| border_covers_horizontal_edge(b, r.y1, r.x0, r.x1))
            {
                push_unique_segment(seen_edges, path, (r.x0, r.y1), (r.x1, r.y1));
            }
            if !visible
                .iter()
                .any(|b| border_covers_vertical_edge(b, r.x0, r.y0, r.y1))
            {
                push_unique_segment(seen_edges, path, (r.x0, r.y0), (r.x0, r.y1));
            }
            if !visible
                .iter()
                .any(|b| border_covers_vertical_edge(b, r.x1, r.y0, r.y1))
            {
                push_unique_segment(seen_edges, path, (r.x1, r.y0), (r.x1, r.y1));
            }
        }
    }
}

pub(super) fn paint_page_break_labels(
    ctx: &PaintCtx<'_>,
    page: &PageLayout,
    list: &mut PageDisplayList,
) {
    let mut items = Vec::new();
    for col in page.columns.iter() {
        collect_break_labels_in_blocks(&col.blocks, 0, &mut items);
        if items.len() >= MAX_BREAK_LABELS_PER_PAGE {
            break;
        }
    }
    for pair in page.columns.windows(2) {
        if items.len() >= MAX_BREAK_LABELS_PER_PAGE {
            break;
        }
        let is_new_band = pair[1].column_index == 0
            && pair[1].rect.y0.is_finite()
            && pair[0].rect.y1.is_finite()
            && pair[1].rect.y0 >= pair[0].rect.y1 - 0.5;
        if is_new_band
            && !column_ends_with_section_break(&pair[0])
            && let Some(span) = finite_rect_x_span(pair[0].rect)
        {
            items.push(BreakLabelCandidate {
                label: "Section Break",
                x0: span.0,
                x1: span.1,
                y_pt: pair[0].rect.y1,
            });
        }
    }
    for item in items.into_iter().take(MAX_BREAK_LABELS_PER_PAGE) {
        emit_break_label_pill(ctx.fonts, item, ctx.options.dark_canvas, list);
    }
}

pub(super) fn collect_break_labels_in_blocks(
    blocks: &[BlockBox],
    depth: usize,
    out: &mut Vec<BreakLabelCandidate>,
) {
    if depth >= MAX_BLOCK_DEPTH || out.len() >= MAX_BREAK_LABELS_PER_PAGE {
        return;
    }
    for block in blocks {
        if out.len() >= MAX_BREAK_LABELS_PER_PAGE {
            break;
        }
        match block {
            BlockBox::Paragraph(para) => collect_break_labels_in_para(para, depth, out),
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_break_labels_in_blocks(&cell.blocks, depth + 1, out);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn collect_break_labels_in_para(
    para: &ParagraphBox,
    depth: usize,
    out: &mut Vec<BreakLabelCandidate>,
) {
    let para_span = finite_rect_x_span(para.content_rect).unwrap_or((72.0, 216.0));
    if para.lines.is_empty() {
        if (para.utf16_len > 0 || para.page_break_before) && para.empty_baseline_y_pt.is_finite() {
            out.push(BreakLabelCandidate {
                label: "Page Break",
                x0: para_span.0,
                x1: para_span.1,
                y_pt: para.empty_baseline_y_pt - 3.0,
            });
        }
        return;
    }
    if para.page_break_before
        && !para.lines[0]
            .formatting_marks
            .iter()
            .any(|m| m.kind == FormattingMarkKind::PageBreak)
        && para.content_rect.y0.is_finite()
    {
        out.push(BreakLabelCandidate {
            label: "Page Break",
            x0: para_span.0,
            x1: para_span.1,
            y_pt: para.content_rect.y0 + 3.0,
        });
    }
    for line in para.lines.iter() {
        let (x0, x1) = resolve_line_rule_span(line, para).unwrap_or(para_span);
        for mark in line.formatting_marks.iter() {
            let label = match mark.kind {
                FormattingMarkKind::PageBreak => Some("Page Break"),
                FormattingMarkKind::SectionBreak => Some("Section Break"),
                _ => None,
            };
            if let Some(lbl) = label
                && mark.baseline_y_pt.is_finite()
            {
                out.push(BreakLabelCandidate {
                    label: lbl,
                    x0,
                    x1,
                    y_pt: mark.baseline_y_pt - mark.font_size_pt.clamp(6.0, 24.0) * 0.25,
                });
            }
        }
        for sp in line.spacers.iter() {
            if sp.kind == rocx_layout::InlineSpacerKind::ColumnBreak && sp.y_pt.is_finite() {
                out.push(BreakLabelCandidate {
                    label: "Column Break",
                    x0,
                    x1,
                    y_pt: sp.y_pt + sp.height_pt * 0.5,
                });
            } else if let rocx_layout::InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                collect_break_labels_in_blocks(&db.textbox_blocks, depth + 1, out);
            }
        }
    }
}

pub(super) fn shape_ui_label_runs(
    fonts: &FontRegistry,
    label: &str,
    font_size_pt: f32,
) -> (Vec<rocx_fonts::ShapedRun>, f64, f64, f64) {
    let fallback = FontFallbackSpec::default();
    let script_runs = segment_paragraph_runs(label, false, &fallback);
    let mut shaped_runs = Vec::new();
    let mut text_w = 0.0_f64;
    let mut max_asc = 5.5_f64;
    let mut max_desc = 1.5_f64;
    for sr in script_runs {
        let slice = &label[sr.byte_range];
        let opts = ShapingOptions {
            font_size_pt: f64::from(font_size_pt),
            ..ShapingOptions::default()
        };
        if let Ok(shaped) = shape_run(fonts, slice, &fallback, false, sr.script, &opts) {
            text_w += shaped.width_pt;
            max_asc = max_asc.max(shaped.ascent_pt);
            max_desc = max_desc.max(shaped.descent_pt);
            shaped_runs.push(shaped);
        }
    }
    (shaped_runs, text_w, max_asc, max_desc)
}

pub(super) fn emit_break_label_pill(
    fonts: &FontRegistry,
    item: BreakLabelCandidate,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    if !item.x0.is_finite()
        || !item.x1.is_finite()
        || !item.y_pt.is_finite()
        || item.x1 <= item.x0 + 1.0
    {
        return;
    }
    let accent = if dark_canvas {
        Rgba8::rgba(125, 180, 245, 210)
    } else {
        Rgba8::rgba(59, 130, 246, 200)
    };
    let pill_bg = if dark_canvas {
        Rgba8::rgba(30, 58, 95, 235)
    } else {
        Rgba8::rgba(239, 246, 255, 235)
    };

    let mut rule = kurbo::BezPath::new();
    rule.move_to((item.x0, item.y_pt));
    rule.line_to((item.x1, item.y_pt));
    list.push(DisplayCommand::StrokePathStyled {
        path: rule,
        color: accent,
        width_pt: 0.75,
        dash: StrokeDash::Dashed,
    });

    let font_size_pt = 7.5_f32;
    let (shaped_runs, text_w, max_asc, max_desc) =
        shape_ui_label_runs(fonts, item.label, font_size_pt);

    let pill_w = (text_w.max(42.0) + 10.0).min((item.x1 - item.x0).max(24.0));
    let pill_h = (max_asc + max_desc + 3.0).clamp(10.0, 16.0);
    let pill_x0 = (item.x0 + (item.x1 - item.x0 - pill_w) * 0.5).max(item.x0);
    let pill_y0 = (item.y_pt - pill_h * 0.5).max(1.0);
    let pill_rect = kurbo::Rect::new(pill_x0, pill_y0, pill_x0 + pill_w, pill_y0 + pill_h);

    list.push(DisplayCommand::FillRect {
        rect: pill_rect,
        color: pill_bg,
    });
    list.push(DisplayCommand::StrokeRect {
        rect: pill_rect,
        color: accent,
        width_pt: 0.5,
    });

    if !shaped_runs.is_empty() {
        let mut pen_x = pill_x0 + ((pill_w - text_w) * 0.5).max(3.0);
        let baseline_y = pill_y0 + (pill_h + max_asc - max_desc) * 0.5;
        for shaped in shaped_runs {
            emit_shaped_watermark_run(&shaped, pen_x, baseline_y, font_size_pt, accent, list);
            pen_x += shaped.width_pt;
        }
    }
}

pub(super) fn effective_para_style_id(para: &ParagraphBox) -> &str {
    para.style_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("Normal")
}

pub(super) fn collect_document_style_spotlight_indices(
    layout: &DocumentLayout,
) -> BTreeMap<String, usize> {
    let mut map = BTreeMap::new();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            collect_block_style_ids(&col.blocks, 0, &mut map);
        }
        collect_block_style_ids(&page.footnotes, 0, &mut map);
        collect_block_style_ids(&page.endnotes, 0, &mut map);
    }
    map
}

pub(super) fn collect_block_style_ids(
    blocks: &[BlockBox],
    depth: usize,
    map: &mut BTreeMap<String, usize>,
) {
    if depth >= MAX_BLOCK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                let style_id = effective_para_style_id(para);
                if !map.contains_key(style_id) {
                    let next = map.len() + 1;
                    map.insert(style_id.to_owned(), next);
                }
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_block_style_ids(&cell.blocks, depth + 1, map);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn paint_page_style_spotlight(
    ctx: &PaintCtx<'_>,
    page: &PageLayout,
    list: &mut PageDisplayList,
) {
    for col in page.columns.iter() {
        paint_spotlight_blocks(ctx, page, &col.blocks, 0, list);
    }
    paint_spotlight_blocks(ctx, page, &page.footnotes, 0, list);
    paint_spotlight_blocks(ctx, page, &page.endnotes, 0, list);
}

pub(super) fn paint_spotlight_blocks(
    ctx: &PaintCtx<'_>,
    page: &PageLayout,
    blocks: &[BlockBox],
    depth: usize,
    list: &mut PageDisplayList,
) {
    if depth >= MAX_BLOCK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => paint_paragraph_spotlight(ctx, page, para, list),
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        paint_spotlight_blocks(ctx, page, &cell.blocks, depth + 1, list);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn paragraph_spotlight_span(
    para: &ParagraphBox,
    page_height_pt: f64,
) -> Option<(f64, f64)> {
    let mut y0 = f64::INFINITY;
    let mut y1 = f64::NEG_INFINITY;
    for line in para.lines.iter() {
        if line.rect.y0.is_finite() && line.rect.y1.is_finite() {
            y0 = y0.min(line.rect.y0.min(line.rect.y1));
            y1 = y1.max(line.rect.y0.max(line.rect.y1));
        }
    }
    if !y0.is_finite() || !y1.is_finite() {
        if para.empty_baseline_y_pt.is_finite() && para.empty_line_height_pt.is_finite() {
            let h = para.empty_line_height_pt.clamp(8.0, 48.0);
            y0 = para.empty_baseline_y_pt - h * 0.78;
            y1 = y0 + h;
        } else if para.content_rect.y0.is_finite() && para.content_rect.y1.is_finite() {
            y0 = para.content_rect.y0.min(para.content_rect.y1);
            y1 = para.content_rect.y0.max(para.content_rect.y1);
        }
    }
    if !y0.is_finite() || !y1.is_finite() || !page_height_pt.is_finite() {
        return None;
    }
    let cy0 = y0.clamp(1.0, (page_height_pt - 2.0).max(1.0));
    let cy1 = y1.clamp(cy0 + 2.0, page_height_pt.max(cy0 + 2.0));
    Some((cy0, cy1))
}

pub(super) fn paint_paragraph_spotlight(
    ctx: &PaintCtx<'_>,
    page: &PageLayout,
    para: &ParagraphBox,
    list: &mut PageDisplayList,
) {
    let Some((y0, y1)) = paragraph_spotlight_span(para, page.height_pt) else {
        return;
    };
    let anchor_x = if page.content_rect.x0.is_finite() {
        page.content_rect.x0
    } else if para.content_rect.x0.is_finite() {
        para.content_rect.x0
    } else {
        72.0
    };
    let bar_w = 2.5_f64;
    let bar_x0 = (anchor_x - 6.0)
        .max(2.0)
        .min((page.width_pt - bar_w - 1.0).max(2.0));
    let style_id = effective_para_style_id(para);
    let accent =
        adapt_color_for_dark_canvas(style_spotlight_color(style_id), ctx.options.dark_canvas);
    fill_positive_rect(
        kurbo::Rect::new(bar_x0, y0, bar_x0 + bar_w, y1),
        accent,
        list,
    );

    let index = ctx
        .style_spotlight_indices
        .get(style_id)
        .copied()
        .unwrap_or(1);
    let tag = format!("{index}");
    let tag_rect = emit_style_spotlight_tag(
        ctx.fonts,
        &tag,
        (bar_x0, y0),
        accent,
        ctx.options.dark_canvas,
        list,
    );

    if paragraph_has_direct_formatting(ctx.pkg, para) {
        emit_direct_override_indicators(para, page.height_pt, accent, tag_rect, list);
    }
}

pub(super) fn emit_style_spotlight_tag(
    fonts: &FontRegistry,
    tag: &str,
    bar_origin: (f64, f64),
    accent: Rgba8,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) -> kurbo::Rect {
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
        if let Ok(shaped) = shape_run(fonts, slice, &fallback, false, sr.script, &opts) {
            text_w += shaped.width_pt;
            max_asc = max_asc.max(shaped.ascent_pt);
            max_desc = max_desc.max(shaped.descent_pt);
            shaped_runs.push(shaped);
        }
    }

    let pill_w = (text_w + 6.0).clamp(11.0, 26.0);
    let pill_h = (max_asc + max_desc + 2.5).clamp(9.0, 13.0);
    let pill_x0 = (bar_origin.0 - pill_w - 6.0).max(1.5);
    let pill_y0 = bar_origin.1.max(1.0);
    let pill_rect = kurbo::Rect::new(pill_x0, pill_y0, pill_x0 + pill_w, pill_y0 + pill_h);
    let pill_bg = if dark_canvas {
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
    pill_rect
}

pub(super) fn build_language_tag_paint_state(
    layout: &DocumentLayout,
    pkg: &OoxmlPackage,
) -> LanguageTagPaintState {
    let main_language = resolve_document_main_language(pkg);
    let mut foreign = BTreeSet::new();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            collect_foreign_langs_from_blocks(&col.blocks, 0, &main_language, &mut foreign);
        }
        collect_foreign_langs_from_blocks(&page.footnotes, 0, &main_language, &mut foreign);
        collect_foreign_langs_from_blocks(&page.endnotes, 0, &main_language, &mut foreign);
        for hf in page.headers.iter().chain(page.footers.iter()) {
            collect_foreign_langs_from_blocks(&hf.blocks, 0, &main_language, &mut foreign);
        }
    }
    let unique: Vec<String> = foreign.into_iter().collect();
    let colors = language_tag_color_map(&unique);
    let badges = build_language_short_badges(&unique);
    LanguageTagPaintState {
        main_language,
        colors,
        badges,
    }
}
