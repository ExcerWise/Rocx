use super::{
    AuthorColorIndex, BlockBox, CHANGE_BAR_OFFSET_PT, CHANGE_BAR_WIDTH_PT, DARK_CANVAS_PAPER_RGBA,
    DisplayCommand, EmphasisMark, FORMATTING_MARK_RGBA, FontRegistry, FormattingMarkBox,
    FormattingMarkKind, MAX_BLOCK_DEPTH, MAX_REDACTION_HATCH_LINES, MarkupViewMode, MathLayoutBox,
    PageDisplayList, PageLayout, PaintCtx, PaintError, PaintOptions, ParagraphBox, PositionedRun,
    REDACTION_BORDER_WIDTH_PT, REDACTION_HATCH_STEP_PT, REDACTION_PREVIEW_BLACK_FILL_RGBA,
    REDACTION_PREVIEW_BORDER_RGBA, REDACTION_PREVIEW_HATCH_RGBA, REDACTION_PREVIEW_WHITE_FILL_RGBA,
    REDACTION_WHITE_BORDER_RGBA, RedactionStyle, Rgba8, RunPaintEnv, SemanticCollector,
    VerticalLayoutMode, adapt_color_for_dark_canvas, author_markup_color, circle_bez_path,
    comment_highlight_fill, emit_break_rule, emit_formatting_mark_with_color, fill_positive_rect,
    finite_rect_x_span, paint_run_inner, paint_shading_box, resolve_line_rule_span, rgb_to_rgba8,
    suppresses_page_chrome,
};

pub(super) fn sesame_emphasis_path(cx: f64, cy: f64, r: f64) -> kurbo::BezPath {
    let mut p = kurbo::BezPath::new();
    p.move_to((cx + r * 0.45, cy - r * 1.1));
    p.curve_to(
        (cx + r * 0.95, cy - r * 0.35),
        (cx + r * 0.35, cy + r * 0.85),
        (cx - r * 0.45, cy + r * 1.15),
    );
    p.curve_to(
        (cx - r * 0.85, cy + r * 0.45),
        (cx - r * 0.25, cy - r * 0.55),
        (cx + r * 0.45, cy - r * 1.1),
    );
    p.close_path();
    p
}

pub(super) fn emit_single_emphasis_mark(
    mark: EmphasisMark,
    cx: f64,
    cy: f64,
    size: f64,
    color: Rgba8,
    list: &mut PageDisplayList,
) {
    if !(cx.is_finite() && cy.is_finite()) {
        return;
    }
    match mark {
        EmphasisMark::None => {}
        EmphasisMark::Dot | EmphasisMark::UnderDot => {
            let r = (size * 0.085).clamp(0.75, 2.5);
            list.push(DisplayCommand::FillPath {
                path: circle_bez_path(cx, cy, r),
                color,
            });
        }
        EmphasisMark::Circle => {
            let r = (size * 0.11).clamp(0.95, 3.0);
            list.push(DisplayCommand::StrokePath {
                path: circle_bez_path(cx, cy, r),
                color,
                width_pt: (size * 0.055).clamp(0.5, 1.4),
            });
        }
        EmphasisMark::Comma => {
            let r = (size * 0.105).clamp(0.85, 2.8);
            list.push(DisplayCommand::FillPath {
                path: sesame_emphasis_path(cx, cy, r),
                color,
            });
        }
    }
}

pub(super) fn collect_cluster_spans_for_emphasis(run: &PositionedRun) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < run.glyphs.len() {
        let cid = run.glyphs[i].cluster_utf16;
        let mut end = i + 1;
        while end < run.glyphs.len() && run.glyphs[end].cluster_utf16 == cid {
            end += 1;
        }
        out.push((i, end));
        i = end;
    }
    out
}

pub(super) fn paint_emphasis_marks_horizontal(
    run: &PositionedRun,
    color: Rgba8,
    shift: f32,
    list: &mut PageDisplayList,
) {
    if run.emphasis_mark == EmphasisMark::None || run.glyphs.is_empty() {
        return;
    }
    let size = f64::from(run.font_size_pt.max(1.0));
    let eff_y = run.baseline_y_pt - f64::from(shift);
    let cy = match run.emphasis_mark {
        EmphasisMark::UnderDot => eff_y + run.descent_pt.max(size * 0.18) + size * 0.12,
        EmphasisMark::Dot | EmphasisMark::Comma | EmphasisMark::Circle => {
            eff_y - run.ascent_pt.max(size * 0.72) - size * 0.12
        }
        EmphasisMark::None => return,
    };
    for (s, e) in collect_cluster_spans_for_emphasis(run) {
        let x0 = f64::from(run.glyphs[s].x_pt);
        let last = &run.glyphs[e - 1];
        let adv = f64::from(last.advance_pt).max(size * 0.25);
        let x1 = f64::from(last.x_pt) + adv;
        emit_single_emphasis_mark(run.emphasis_mark, 0.5 * (x0 + x1), cy, size, color, list);
    }
}

pub(super) fn paint_emphasis_marks_rotated(
    run: &PositionedRun,
    (bx, by, is_cw): (f64, f64, bool),
    color: Rgba8,
    shift: f32,
    list: &mut PageDisplayList,
) {
    if run.emphasis_mark == EmphasisMark::None || run.glyphs.is_empty() {
        return;
    }
    let size = f64::from(run.font_size_pt.max(1.0));
    let eff_y = -f64::from(shift);
    let cy = match run.emphasis_mark {
        EmphasisMark::UnderDot => eff_y + run.descent_pt.max(size * 0.18) + size * 0.12,
        EmphasisMark::Dot | EmphasisMark::Comma | EmphasisMark::Circle => {
            eff_y - run.ascent_pt.max(size * 0.72) - size * 0.12
        }
        EmphasisMark::None => return,
    };
    for (s, e) in collect_cluster_spans_for_emphasis(run) {
        let g0 = &run.glyphs[s];
        let gl = &run.glyphs[e - 1];
        let lx0 = if is_cw {
            f64::from(g0.y_pt) - by
        } else {
            by - f64::from(g0.y_pt)
        };
        let lx1 = if is_cw {
            f64::from(gl.y_pt) - by
        } else {
            by - f64::from(gl.y_pt)
        } + f64::from(gl.advance_pt).max(size * 0.25);
        let _ = bx;
        emit_single_emphasis_mark(run.emphasis_mark, 0.5 * (lx0 + lx1), cy, size, color, list);
    }
}

pub(super) fn paint_emphasis_marks_upright_vertical(
    run: &PositionedRun,
    color: Rgba8,
    shift: f32,
    list: &mut PageDisplayList,
) {
    if run.emphasis_mark == EmphasisMark::None || run.glyphs.is_empty() {
        return;
    }
    let size = f64::from(run.font_size_pt.max(1.0));
    let side_offset = match run.emphasis_mark {
        EmphasisMark::UnderDot => -size * 0.58,
        EmphasisMark::Dot | EmphasisMark::Comma | EmphasisMark::Circle => size * 0.58,
        EmphasisMark::None => return,
    };
    for (s, e) in collect_cluster_spans_for_emphasis(run) {
        let g0 = &run.glyphs[s];
        let gl = &run.glyphs[e - 1];
        let cx = f64::from(g0.x_pt) + f64::from(shift) + side_offset;
        let y0 = f64::from(g0.y_pt);
        let adv = f64::from(gl.advance_pt).max(size * 0.25);
        let y1 = f64::from(gl.y_pt) + adv;
        emit_single_emphasis_mark(run.emphasis_mark, cx, 0.5 * (y0 + y1), size, color, list);
    }
}

pub(super) fn paint_math_box(
    ctx: &mut PaintCtx<'_>,
    math: &MathLayoutBox,
    list: &mut PageDisplayList,
) {
    paint_math_box_inner(
        ctx.options,
        Some(ctx.fonts),
        ctx.semantics.as_mut(),
        math,
        list,
    );
}

pub(super) fn paint_math_box_inner(
    options: &PaintOptions,
    fonts: Option<&FontRegistry>,
    semantics: Option<&mut SemanticCollector<'_>>,
    math: &MathLayoutBox,
    list: &mut PageDisplayList,
) {
    for sh in math.shadings.iter() {
        paint_shading_box(
            sh.rect,
            sh.color,
            sh.pattern,
            options.dark_canvas,
            None,
            list,
        );
    }
    let default_color =
        adapt_color_for_dark_canvas(rgb_to_rgba8(math.default_color), options.dark_canvas);
    for rule in math.rules.iter() {
        fill_positive_rect(*rule, default_color, list);
    }
    for path in math.paths.iter() {
        list.push(DisplayCommand::StrokePath {
            path: path.clone(),
            color: default_color,
            width_pt: 0.75,
        });
    }
    let mut env = RunPaintEnv {
        options,
        fonts,
        semantics,
        active_warp: None,
    };
    let math_link_floor = env
        .semantics
        .as_deref()
        .map_or(0, SemanticCollector::link_count);
    for run in math.runs.iter() {
        paint_run_inner(
            &mut env,
            run,
            VerticalLayoutMode::Horizontal,
            math_link_floor,
            false,
            list,
        );
    }
}

/// Paints an isolated [`MathLayoutBox`] centered and fitted inside `(width_pt, height_pt)`
/// for live UI rasterization via `rocx-render` (`vello_cpu`).
pub fn paint_math_box_preview(
    math: &MathLayoutBox,
    width_pt: f64,
    height_pt: f64,
    dark_canvas: bool,
) -> Result<PageDisplayList, PaintError> {
    let w = width_pt.max(1.0);
    let h = height_pt.max(1.0);
    let mut list = PageDisplayList::new(0, w, h)?;
    let paper = if dark_canvas {
        DARK_CANVAS_PAPER_RGBA
    } else {
        Rgba8::WHITE
    };
    fill_positive_rect(kurbo::Rect::new(0.0, 0.0, w, h), paper, &mut list);
    let mw = math.rect.width().max(1.0);
    let mh = math.rect.height().max(1.0);
    let pad = 10.0_f64;
    let avail_w = (w - 2.0 * pad).max(8.0);
    let avail_h = (h - 2.0 * pad).max(8.0);
    let scale = (avail_w / mw).min(avail_h / mh).clamp(0.25, 1.5);
    let scaled_w = mw * scale;
    let scaled_h = mh * scale;
    let tx = (w - scaled_w) * 0.5 - math.rect.x0 * scale;
    let ty = (h - scaled_h) * 0.5 - math.rect.y0 * scale;
    list.push(DisplayCommand::PushTransform(
        kurbo::Affine::translate((tx, ty)) * kurbo::Affine::scale(scale),
    ));
    let options = PaintOptions {
        dark_canvas,
        ..PaintOptions::default()
    };
    paint_math_box_inner(&options, None, None, math, &mut list);
    list.push(DisplayCommand::PopTransform);
    Ok(list)
}

pub(super) const fn shows_markup_overlays(mode: MarkupViewMode) -> bool {
    matches!(
        mode,
        MarkupViewMode::AllMarkup | MarkupViewMode::SimpleMarkup
    )
}

pub(super) fn paint_comment_highlights(
    options: &PaintOptions,
    page: &PageLayout,
    list: &mut PageDisplayList,
) {
    for hl in &page.comment_highlights {
        if !hl.x_pt.is_finite()
            || !hl.y_pt.is_finite()
            || !hl.width_pt.is_finite()
            || !hl.height_pt.is_finite()
            || hl.width_pt <= 0.0
            || hl.height_pt <= 0.0
        {
            continue;
        }
        let selected = options
            .active_comment_id
            .as_deref()
            .is_some_and(|id| id == hl.comment_id);
        let color = comment_highlight_fill(hl.author_color, selected);
        fill_positive_rect(
            kurbo::Rect::new(
                hl.x_pt,
                hl.y_pt,
                hl.x_pt + hl.width_pt,
                hl.y_pt + hl.height_pt,
            ),
            color,
            list,
        );
    }
}

pub(super) fn page_change_bar_x0(page: &PageLayout) -> Option<f64> {
    if !page.width_pt.is_finite() || !page.content_rect.x0.is_finite() {
        return None;
    }
    let max_x = (page.width_pt - CHANGE_BAR_WIDTH_PT).max(0.0);
    Some(
        (page.content_rect.x0 - CHANGE_BAR_OFFSET_PT)
            .max(2.0)
            .min(max_x),
    )
}

pub(super) fn paint_page_change_bars(
    ctx: &mut PaintCtx<'_>,
    page: &PageLayout,
    list: &mut PageDisplayList,
) {
    let Some(bar_x0) = page_change_bar_x0(page) else {
        return;
    };
    if !suppresses_page_chrome(ctx.view_mode) {
        for hf in page.headers.iter().chain(page.footers.iter()) {
            collect_change_bars_in_blocks(ctx, &hf.blocks, bar_x0, 0, list);
        }
    }
    for col in page.columns.iter() {
        collect_change_bars_in_blocks(ctx, &col.blocks, bar_x0, 0, list);
    }
    collect_change_bars_in_blocks(ctx, &page.note_separator_blocks, bar_x0, 0, list);
    collect_change_bars_in_blocks(ctx, &page.footnotes, bar_x0, 0, list);
    collect_change_bars_in_blocks(ctx, &page.endnotes, bar_x0, 0, list);
    for anchor in page.floating_anchors.iter() {
        if let Some(drawing) = &anchor.drawing {
            collect_change_bars_in_blocks(ctx, &drawing.textbox_blocks, bar_x0, 0, list);
        }
    }
}

pub(super) fn collect_change_bars_in_blocks(
    ctx: &mut PaintCtx<'_>,
    blocks: &[BlockBox],
    bar_x0: f64,
    depth: usize,
    list: &mut PageDisplayList,
) {
    if depth >= MAX_BLOCK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                emit_paragraph_change_bars(ctx, para, bar_x0, depth, list);
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_change_bars_in_blocks(ctx, &cell.blocks, bar_x0, depth + 1, list);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn emit_paragraph_change_bars(
    ctx: &mut PaintCtx<'_>,
    para: &ParagraphBox,
    bar_x0: f64,
    depth: usize,
    list: &mut PageDisplayList,
) {
    for line in para.lines.iter() {
        if line.has_change_bar && line.rect.y0.is_finite() && line.rect.y1.is_finite() {
            let y0 = line.rect.y0.min(line.rect.y1);
            let y1 = line.rect.y0.max(line.rect.y1);
            let rect = kurbo::Rect::new(bar_x0, y0, bar_x0 + CHANGE_BAR_WIDTH_PT, y1);
            if rect.width() > 0.0 && rect.height() > 0.0 {
                let color = adapt_color_for_dark_canvas(
                    author_markup_color(
                        line.change_bar_author_color.unwrap_or(AuthorColorIndex(0)),
                    ),
                    ctx.options.dark_canvas,
                );
                fill_positive_rect(rect, color, list);
                if let Some(sem) = ctx.semantics.as_mut() {
                    sem.record_change_bar_rect(rect);
                }
            }
        }
        for sp in line.spacers.iter() {
            if let rocx_layout::InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                collect_change_bars_in_blocks(ctx, &db.textbox_blocks, bar_x0, depth + 1, list);
            }
        }
    }
}

pub(super) fn paint_page_redaction_overlays(
    options: &PaintOptions,
    page_index: usize,
    list: &mut PageDisplayList,
) {
    for &(target_page, rect, style) in &options.redaction_rects {
        if target_page != page_index || !is_positive_finite_rect(rect) {
            continue;
        }
        if options.redaction_preview_mode {
            paint_redaction_preview_rect(rect, style, list);
        } else {
            paint_redaction_opaque_rect(rect, style, list);
        }
    }
}

pub(super) fn is_positive_finite_rect(rect: kurbo::Rect) -> bool {
    rect.x0.is_finite()
        && rect.y0.is_finite()
        && rect.x1.is_finite()
        && rect.y1.is_finite()
        && rect.width() > 0.0
        && rect.height() > 0.0
}

pub(super) fn paint_redaction_opaque_rect(
    rect: kurbo::Rect,
    style: RedactionStyle,
    list: &mut PageDisplayList,
) {
    match style {
        RedactionStyle::Black => {
            list.push(DisplayCommand::FillRect {
                rect,
                color: Rgba8::BLACK,
            });
        }
        RedactionStyle::White => {
            list.push(DisplayCommand::FillRect {
                rect,
                color: Rgba8::WHITE,
            });
            list.push(DisplayCommand::StrokeRect {
                rect,
                color: REDACTION_WHITE_BORDER_RGBA,
                width_pt: REDACTION_BORDER_WIDTH_PT,
            });
        }
    }
}

pub(super) fn paint_redaction_preview_rect(
    rect: kurbo::Rect,
    style: RedactionStyle,
    list: &mut PageDisplayList,
) {
    let fill_color = match style {
        RedactionStyle::Black => REDACTION_PREVIEW_BLACK_FILL_RGBA,
        RedactionStyle::White => REDACTION_PREVIEW_WHITE_FILL_RGBA,
    };
    list.push(DisplayCommand::FillRect {
        rect,
        color: fill_color,
    });
    let hatch = build_redaction_hatch_path(rect);
    if !hatch.elements().is_empty() {
        list.push(DisplayCommand::StrokePath {
            path: hatch,
            color: REDACTION_PREVIEW_HATCH_RGBA,
            width_pt: REDACTION_BORDER_WIDTH_PT,
        });
    }
    list.push(DisplayCommand::StrokeRect {
        rect,
        color: REDACTION_PREVIEW_BORDER_RGBA,
        width_pt: REDACTION_BORDER_WIDTH_PT,
    });
}

pub(super) fn build_redaction_hatch_path(rect: kurbo::Rect) -> kurbo::BezPath {
    let mut path = kurbo::BezPath::new();
    let span = (rect.x1 - rect.x0) + (rect.y1 - rect.y0);
    if !span.is_finite() || span <= 0.0 {
        return path;
    }
    let step = REDACTION_HATCH_STEP_PT.max(span / MAX_REDACTION_HATCH_LINES as f64);
    let min_k = rect.x0 + rect.y0;
    let max_k = rect.x1 + rect.y1;
    let mut count = 0_usize;
    let mut k = min_k + step;
    while k < max_k && count < MAX_REDACTION_HATCH_LINES {
        let xa = rect.x0.max(k - rect.y1);
        let xb = rect.x1.min(k - rect.y0);
        if xb - xa > 1e-3 {
            path.move_to((xa, k - xa));
            path.line_to((xb, k - xb));
        }
        k += step;
        count += 1;
    }
    path
}

pub(super) fn paint_page_formatting_marks(
    page: &PageLayout,
    suppress_chrome: bool,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let mark_color = adapt_color_for_dark_canvas(FORMATTING_MARK_RGBA, dark_canvas);
    if !suppress_chrome {
        for hf in page.headers.iter().chain(page.footers.iter()) {
            collect_formatting_marks_in_blocks(&hf.blocks, 0, mark_color, list);
        }
    }
    for col in page.columns.iter() {
        collect_formatting_marks_in_blocks(&col.blocks, 0, mark_color, list);
    }
    collect_formatting_marks_in_blocks(&page.note_separator_blocks, 0, mark_color, list);
    collect_formatting_marks_in_blocks(&page.footnotes, 0, mark_color, list);
    collect_formatting_marks_in_blocks(&page.endnotes, 0, mark_color, list);
    for anchor in page.floating_anchors.iter() {
        if let Some(drawing) = &anchor.drawing {
            collect_formatting_marks_in_blocks(&drawing.textbox_blocks, 0, mark_color, list);
        }
    }
}

pub(super) fn paint_draft_break_rules(
    page: &PageLayout,
    already_painted_line_breaks: bool,
    dark_canvas: bool,
    list: &mut PageDisplayList,
) {
    let mark_color = adapt_color_for_dark_canvas(FORMATTING_MARK_RGBA, dark_canvas);
    for col in page.columns.iter() {
        collect_draft_breaks_in_blocks(
            &col.blocks,
            already_painted_line_breaks,
            0,
            mark_color,
            list,
        );
    }
    for pair in page.columns.windows(2) {
        if !column_ends_with_section_break(&pair[0])
            && let Some(span) = finite_rect_x_span(pair[0].rect)
        {
            let mark = FormattingMarkBox {
                kind: FormattingMarkKind::SectionBreak,
                x_pt: span.0,
                baseline_y_pt: pair[0].rect.y1,
                font_size_pt: 11.0,
                advance_pt: span.1 - span.0,
            };
            emit_break_rule(Some(span), &mark, 11.0, true, 0.85, mark_color, list);
        }
    }
}

pub(super) fn column_ends_with_section_break(col: &rocx_layout::SectionColumnBox) -> bool {
    let Some(BlockBox::Paragraph(para)) = col.blocks.last() else {
        return false;
    };
    para.lines.last().is_some_and(|line| {
        line.formatting_marks
            .iter()
            .any(|m| m.kind == FormattingMarkKind::SectionBreak)
    })
}

pub(super) fn collect_draft_breaks_in_blocks(
    blocks: &[BlockBox],
    already_painted_line_breaks: bool,
    depth: usize,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    if depth >= MAX_BLOCK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                paint_paragraph_draft_breaks(
                    para,
                    already_painted_line_breaks,
                    depth,
                    mark_color,
                    list,
                );
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_draft_breaks_in_blocks(
                            &cell.blocks,
                            already_painted_line_breaks,
                            depth + 1,
                            mark_color,
                            list,
                        );
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn paint_paragraph_draft_breaks(
    para: &ParagraphBox,
    already_painted_line_breaks: bool,
    depth: usize,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    let span = finite_rect_x_span(para.content_rect);
    if para.lines.is_empty() {
        let needs_empty_pb =
            (!already_painted_line_breaks && para.utf16_len > 0) || para.page_break_before;
        if needs_empty_pb {
            let mark = FormattingMarkBox {
                kind: FormattingMarkKind::PageBreak,
                x_pt: para.empty_caret_x_pt,
                baseline_y_pt: para.empty_baseline_y_pt,
                font_size_pt: 11.0,
                advance_pt: 72.0,
            };
            emit_formatting_mark_with_color(&mark, span, mark_color, list);
        }
        return;
    }

    if para.page_break_before
        && !para.lines[0]
            .formatting_marks
            .iter()
            .any(|m| m.kind == FormattingMarkKind::PageBreak)
    {
        let mark = FormattingMarkBox {
            kind: FormattingMarkKind::PageBreak,
            x_pt: para.content_rect.x0,
            baseline_y_pt: para.content_rect.y0 + 3.0,
            font_size_pt: 11.0,
            advance_pt: 72.0,
        };
        emit_formatting_mark_with_color(&mark, span, mark_color, list);
    }

    for line in para.lines.iter() {
        if !already_painted_line_breaks {
            let line_span = span.or_else(|| finite_rect_x_span(line.rect));
            for mark in line.formatting_marks.iter() {
                if matches!(
                    mark.kind,
                    FormattingMarkKind::PageBreak | FormattingMarkKind::SectionBreak
                ) {
                    emit_formatting_mark_with_color(mark, line_span, mark_color, list);
                }
            }
        }
        for sp in line.spacers.iter() {
            if let rocx_layout::InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                collect_draft_breaks_in_blocks(
                    &db.textbox_blocks,
                    already_painted_line_breaks,
                    depth + 1,
                    mark_color,
                    list,
                );
            }
        }
    }
}

pub(super) fn collect_formatting_marks_in_blocks(
    blocks: &[BlockBox],
    depth: usize,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    if depth >= MAX_BLOCK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                paint_paragraph_formatting_marks(para, depth, mark_color, list);
            }
            BlockBox::Table(table) => {
                for row in table.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_formatting_marks_in_blocks(
                            &cell.blocks,
                            depth + 1,
                            mark_color,
                            list,
                        );
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn paint_paragraph_formatting_marks(
    para: &ParagraphBox,
    depth: usize,
    mark_color: Rgba8,
    list: &mut PageDisplayList,
) {
    if para.lines.is_empty() {
        let fs = if para.empty_line_height_pt.is_finite() && para.empty_line_height_pt > 0.0 {
            (para.empty_line_height_pt * 0.78).clamp(8.0, 36.0)
        } else {
            11.0
        };
        let para_span = finite_rect_x_span(para.content_rect);
        if para.utf16_len > 0 {
            let pb = FormattingMarkBox {
                kind: FormattingMarkKind::PageBreak,
                x_pt: para.empty_caret_x_pt,
                baseline_y_pt: para.empty_baseline_y_pt,
                font_size_pt: fs,
                advance_pt: 0.0,
            };
            emit_formatting_mark_with_color(&pb, para_span, mark_color, list);
        }
        let pilcrow = FormattingMarkBox {
            kind: FormattingMarkKind::ParagraphMark,
            x_pt: para.empty_caret_x_pt,
            baseline_y_pt: para.empty_baseline_y_pt,
            font_size_pt: fs,
            advance_pt: 0.0,
        };
        emit_formatting_mark_with_color(&pilcrow, para_span, mark_color, list);
        return;
    }

    for line in para.lines.iter() {
        let rule_span = resolve_line_rule_span(line, para);
        for mark in line.formatting_marks.iter() {
            emit_formatting_mark_with_color(mark, rule_span, mark_color, list);
        }
        for sp in line.spacers.iter() {
            if let rocx_layout::InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                collect_formatting_marks_in_blocks(&db.textbox_blocks, depth + 1, mark_color, list);
            }
        }
    }
}
