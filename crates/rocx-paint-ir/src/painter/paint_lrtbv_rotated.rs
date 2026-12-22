use super::{
    Arc, DisplayCommand, DocumentViewMode, FORMAT_CHANGE_TINT_ALPHA, LineBox, MarkupViewMode,
    PageDisplayList, PaintCtx, PaintError, ParagraphBox, PdfBlockRole, PositionedGlyph,
    PositionedRun, PositionedRunKind, RevisionDecoration, RevisionKind, Rgba8, RunEffectPaintInput,
    RunPaintEnv, SdtControlBox, SemanticCollector, ShadingKind, SubDocumentBox, TableBox,
    UnderlineStyle, VerticalLayoutMode, VerticalRunOrientation, WarpedGlyphsInput,
    adapt_color_for_dark_canvas, author_markup_color, emit_shaped_watermark_run,
    fill_positive_rect, pack_synthesis_flags, paint_attachment_card, paint_blocks,
    paint_border_box, paint_drawing_box, paint_emphasis_marks_horizontal,
    paint_emphasis_marks_rotated, paint_emphasis_marks_upright_vertical,
    paint_line_language_backgrounds, paint_list_bullet_image, paint_math_box,
    paint_revision_decoration, paint_revision_format_tint, paint_ruby_box, paint_run_decorations,
    paint_shading_box, paint_styled_glyph_run, paint_tab_leader, paint_table_cell_revision_overlay,
    paint_warped_run, paint_warped_run_glyphs, push_glyph_run, revision_glyph_color, rgb_to_rgba8,
    shape_ui_label_runs, suppresses_page_chrome,
};

pub(super) fn format_subdocument_card_label(subdoc: &SubDocumentBox) -> String {
    let char_count = subdoc.target_path.chars().count();
    let target = if char_count > 68 {
        let prefix: String = subdoc.target_path.chars().take(65).collect();
        format!("{prefix}...")
    } else {
        subdoc.target_path.clone()
    };
    if subdoc.locked {
        format!("Subdocument (Locked): {target} [{}]", subdoc.rel_id)
    } else {
        format!("Subdocument: {target} [{}]", subdoc.rel_id)
    }
}

pub(super) fn paint_subdocument(
    ctx: &mut PaintCtx<'_>,
    subdoc: &SubDocumentBox,
    list: &mut PageDisplayList,
) {
    let r = subdoc.rect;
    if !r.x0.is_finite() || !r.y0.is_finite() || r.width() <= 2.0 || r.height() <= 2.0 {
        return;
    }
    let start_idx = list.commands.len();
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.begin_scope(PdfBlockRole::Paragraph, start_idx, None);
    }

    let dark = ctx.options.dark_canvas;
    let (fill, border, accent) = match (subdoc.locked, dark) {
        (true, true) => (
            Rgba8::rgba(52, 44, 34, 232),
            Rgba8::rgba(217, 166, 78, 220),
            Rgba8::rgba(245, 158, 11, 235),
        ),
        (true, false) => (
            Rgba8::rgba(254, 249, 239, 240),
            Rgba8::rgba(217, 155, 56, 220),
            Rgba8::rgba(217, 119, 6, 225),
        ),
        (false, true) => (
            Rgba8::rgba(36, 44, 58, 232),
            Rgba8::rgba(110, 148, 198, 220),
            Rgba8::rgba(96, 165, 250, 235),
        ),
        (false, false) => (
            Rgba8::rgba(244, 247, 251, 240),
            Rgba8::rgba(148, 163, 184, 220),
            Rgba8::rgba(37, 99, 235, 220),
        ),
    };
    let text_color = adapt_color_for_dark_canvas(Rgba8::rgb(0x1E, 0x29, 0x3B), dark);

    fill_positive_rect(r, fill, list);
    list.push(DisplayCommand::StrokeRect {
        rect: r,
        color: border,
        width_pt: 0.75,
    });
    fill_positive_rect(
        kurbo::Rect::new(r.x0, r.y0, (r.x0 + 3.5).min(r.x1), r.y1),
        accent,
        list,
    );

    let label = format_subdocument_card_label(subdoc);
    let font_size_pt = 9.0_f32;
    let (shaped_runs, _, max_asc, max_desc) = shape_ui_label_runs(ctx.fonts, &label, font_size_pt);
    if !shaped_runs.is_empty() {
        let mut pen_x = r.x0 + 10.0;
        let baseline_y = r.y0 + (r.height() + max_asc - max_desc) * 0.5;
        let max_x = r.x1 - 6.0;
        for shaped in shaped_runs {
            if pen_x >= max_x {
                break;
            }
            emit_shaped_watermark_run(&shaped, pen_x, baseline_y, font_size_pt, text_color, list);
            pen_x += shaped.width_pt;
        }
    }

    if let Some(sem) = ctx.semantics.as_mut() {
        sem.end_scope(PdfBlockRole::Paragraph, list.commands.len());
    }
}

pub(super) fn format_table_alt_text(
    caption: Option<&str>,
    description: Option<&str>,
) -> Option<Arc<str>> {
    match (
        caption.map(str::trim).filter(|s| !s.is_empty()),
        description.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(c), Some(d)) => Some(Arc::from(format!("{c}: {d}"))),
        (Some(c), None) => Some(Arc::from(c)),
        (None, Some(d)) => Some(Arc::from(d)),
        (None, None) => None,
    }
}

pub(super) fn paint_table(
    ctx: &mut PaintCtx<'_>,
    table: &TableBox,
    depth: usize,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    let tbl_start = list.commands.len();
    if let Some(sem) = ctx.semantics.as_mut() {
        let alt = format_table_alt_text(table.caption.as_deref(), table.description.as_deref());
        sem.begin_block(
            PdfBlockRole::Table,
            tbl_start,
            alt,
            &table.part_id,
            table.node_id,
        );
    }
    let dark_canvas = ctx.options.dark_canvas;
    for sh in table.shadings.iter() {
        paint_shading_box(
            sh.rect,
            sh.color,
            sh.pattern,
            dark_canvas,
            ctx.diagnostics.as_mut(),
            list,
        );
    }
    for row in table.rows.iter() {
        let row_start = list.commands.len();
        let is_header = row.is_repeated_header
            || ctx
                .semantics
                .as_ref()
                .is_some_and(|sem| sem.is_table_header_row(&table.part_id, row.node_id));
        if let Some(sem) = ctx.semantics.as_mut() {
            sem.begin_block(
                PdfBlockRole::TableRow,
                row_start,
                None,
                &table.part_id,
                row.node_id,
            );
        }
        for cell in row.cells.iter() {
            let cell_start = list.commands.len();
            if let Some(sem) = ctx.semantics.as_mut() {
                if row.is_repeated_header {
                    sem.begin_scope(PdfBlockRole::TableCell { is_header }, cell_start, None);
                } else {
                    sem.begin_block(
                        PdfBlockRole::TableCell { is_header },
                        cell_start,
                        None,
                        &table.part_id,
                        sem.cell_origin(cell),
                    );
                }
            }
            paint_table_cell_revision_overlay(cell, dark_canvas, list);
            paint_blocks(ctx, &cell.blocks, depth + 1, list)?;
            if let Some(sem) = ctx.semantics.as_mut() {
                sem.end_scope(PdfBlockRole::TableCell { is_header }, list.commands.len());
            }
        }
        if let Some(sem) = ctx.semantics.as_mut() {
            sem.end_scope(PdfBlockRole::TableRow, list.commands.len());
        }
    }
    let suppress_shadow = suppresses_page_chrome(ctx.view_mode);
    for border in table.borders.iter() {
        paint_border_box(
            border,
            suppress_shadow,
            dark_canvas,
            ctx.diagnostics.as_mut(),
            list,
        );
    }
    if let Some(sem) = ctx.semantics.as_mut() {
        sem.end_scope(PdfBlockRole::Table, list.commands.len());
    }
    Ok(())
}

pub(super) fn span_overlaps_inline_sdt(controls: &[SdtControlBox], start: u32, len: u32) -> bool {
    let end = start.saturating_add(len);
    controls.iter().any(|c| {
        c.utf16_range
            .is_some_and(|(s, e)| s < e && start < e && end > s)
    })
}

pub(super) fn run_is_placeholder(controls: &[SdtControlBox], run: &PositionedRun) -> bool {
    let run_end = run.utf16_start.saturating_add(run.utf16_len);
    controls.iter().any(|c| {
        c.is_placeholder
            && match c.utf16_range {
                None => true,
                Some((s, e)) => s < e && run.utf16_start < e && run_end > s,
            }
    })
}

pub(super) fn placeholder_ink_color(dark_canvas: bool) -> Rgba8 {
    if dark_canvas {
        Rgba8::rgba(160, 168, 180, 220)
    } else {
        Rgba8::rgba(118, 124, 134, 230)
    }
}

pub(super) fn paint_paragraph(
    ctx: &mut PaintCtx<'_>,
    para: &ParagraphBox,
    depth: usize,
    skip_para_shading: bool,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    let suppress_shadow = suppresses_page_chrome(ctx.view_mode);
    let dark_canvas = ctx.options.dark_canvas;
    let para_start = list.commands.len();
    let has_block_form = para.sdt_controls.iter().any(|c| c.utf16_range.is_none());
    let para_role = ctx.semantics.as_mut().map(|sem| sem.paragraph_role(para));
    if let (Some(sem), Some(role)) = (ctx.semantics.as_mut(), para_role) {
        if has_block_form {
            sem.begin_scope(PdfBlockRole::Form, para_start, None);
        }
        sem.begin_block(role, para_start, None, &para.part_id, para.paragraph_id);
    }
    for sh in para.shadings.iter() {
        if skip_para_shading && sh.kind == ShadingKind::Paragraph {
            continue;
        }
        paint_shading_box(
            sh.rect,
            sh.color,
            sh.pattern,
            dark_canvas,
            ctx.diagnostics.as_mut(),
            list,
        );
    }
    for border in para.borders.iter() {
        paint_border_box(
            border,
            suppress_shadow,
            dark_canvas,
            ctx.diagnostics.as_mut(),
            list,
        );
    }
    for line in para.lines.iter() {
        paint_paragraph_line(ctx, para, line, has_block_form, depth, list)?;
    }
    if let (Some(sem), Some(role)) = (ctx.semantics.as_mut(), para_role) {
        let end_idx = list.commands.len();
        sem.end_scope(role, end_idx);
        if has_block_form {
            sem.end_scope(PdfBlockRole::Form, end_idx);
        }
    }
    Ok(())
}

pub(super) fn paint_paragraph_line(
    ctx: &mut PaintCtx<'_>,
    para: &ParagraphBox,
    line: &LineBox,
    has_block_form: bool,
    depth: usize,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    let suppress_shadow = suppresses_page_chrome(ctx.view_mode);
    let dark_canvas = ctx.options.dark_canvas;
    for sh in line.shadings.iter() {
        paint_shading_box(
            sh.rect,
            sh.color,
            sh.pattern,
            dark_canvas,
            ctx.diagnostics.as_mut(),
            list,
        );
    }
    if ctx.view_mode != DocumentViewMode::Outline && ctx.options.visual_aids.show_language_tags {
        paint_line_language_backgrounds(ctx, line, list);
    }
    let line_link_floor = ctx
        .semantics
        .as_ref()
        .map_or(0, SemanticCollector::link_count);
    if let Some(bullet_img) = line.list_bullet_image.as_deref() {
        paint_list_bullet_image(ctx, bullet_img, list)?;
    }
    for run in line.runs.iter() {
        let inline_form = !has_block_form
            && (run.kind == PositionedRunKind::SdtControl
                || span_overlaps_inline_sdt(&para.sdt_controls, run.utf16_start, run.utf16_len));
        let muted_ph = ctx.options.show_form_chrome && run_is_placeholder(&para.sdt_controls, run);
        let run_start = list.commands.len();
        if inline_form && let Some(sem) = ctx.semantics.as_mut() {
            sem.begin_scope(PdfBlockRole::Form, run_start, None);
        }
        let mut env = RunPaintEnv {
            options: ctx.options,
            fonts: Some(ctx.fonts),
            semantics: ctx.semantics.as_mut(),
            active_warp: ctx.active_text_warp.as_mut(),
        };
        paint_run_inner(
            &mut env,
            run,
            line.vertical_mode,
            line_link_floor,
            muted_ph,
            list,
        );
        if inline_form && let Some(sem) = ctx.semantics.as_mut() {
            sem.end_scope(PdfBlockRole::Form, list.commands.len());
        }
    }
    for ib in line.inline_borders.iter() {
        paint_border_box(
            ib,
            suppress_shadow,
            dark_canvas,
            ctx.diagnostics.as_mut(),
            list,
        );
    }
    for tl in line.tab_leaders.iter() {
        paint_tab_leader(tl, line.vertical_mode.is_vertical_flow(), dark_canvas, list);
    }
    for spacer in line.spacers.iter() {
        paint_paragraph_spacer(ctx, para, spacer, has_block_form, depth, list)?;
    }
    Ok(())
}

pub(super) fn paint_paragraph_spacer(
    ctx: &mut PaintCtx<'_>,
    para: &ParagraphBox,
    spacer: &rocx_layout::InlineSpacerBox,
    has_block_form: bool,
    depth: usize,
    list: &mut PageDisplayList,
) -> Result<(), PaintError> {
    let sp_form = !has_block_form
        && spacer.utf16_len > 0
        && span_overlaps_inline_sdt(&para.sdt_controls, spacer.utf16_start, spacer.utf16_len);
    let sp_start = list.commands.len();
    if sp_form && let Some(sem) = ctx.semantics.as_mut() {
        sem.begin_scope(PdfBlockRole::Form, sp_start, None);
    }
    match &spacer.kind {
        rocx_layout::InlineSpacerKind::InlineDrawing(Some(db)) => {
            paint_drawing_box(ctx, db, depth + 1, list)?;
        }
        rocx_layout::InlineSpacerKind::AttachmentCard(card) => {
            paint_attachment_card(card, false, ctx.options.dark_canvas, list);
        }
        rocx_layout::InlineSpacerKind::Equation(Some(mb)) => {
            paint_math_box(ctx, mb, list);
        }
        rocx_layout::InlineSpacerKind::Ruby(Some(rb)) => {
            paint_ruby_box(ctx, rb, list);
        }
        _ => {}
    }
    if sp_form && let Some(sem) = ctx.semantics.as_mut() {
        sem.end_scope(PdfBlockRole::Form, list.commands.len());
    }
    Ok(())
}

pub(crate) fn positioned_run_page_rect(
    run: &PositionedRun,
    is_vertical_flow: bool,
) -> Option<kurbo::Rect> {
    if !run.x_pt.is_finite()
        || !run.baseline_y_pt.is_finite()
        || !run.width_pt.is_finite()
        || run.width_pt <= 0.0
    {
        return None;
    }
    let asc = run.ascent_pt.max(0.0);
    let desc = run.descent_pt.max(0.0);
    if !is_vertical_flow {
        return Some(kurbo::Rect::new(
            run.x_pt,
            run.baseline_y_pt - asc,
            run.x_pt + run.width_pt,
            run.baseline_y_pt + desc,
        ));
    }
    Some(match run.vertical_orientation {
        VerticalRunOrientation::Horizontal => kurbo::Rect::new(
            run.x_pt,
            run.baseline_y_pt - asc,
            run.x_pt + run.width_pt,
            run.baseline_y_pt + desc,
        ),
        VerticalRunOrientation::RotatedCw90 => kurbo::Rect::new(
            run.x_pt - desc,
            run.baseline_y_pt,
            run.x_pt + asc,
            run.baseline_y_pt + run.width_pt,
        ),
        VerticalRunOrientation::RotatedCcw90 => kurbo::Rect::new(
            run.x_pt - asc,
            run.baseline_y_pt - run.width_pt,
            run.x_pt + desc,
            run.baseline_y_pt,
        ),
        VerticalRunOrientation::UprightVertical => {
            let half_w = 0.5 * (asc + desc).max(f64::from(run.font_size_pt));
            kurbo::Rect::new(
                run.x_pt - half_w,
                run.baseline_y_pt,
                run.x_pt + half_w,
                run.baseline_y_pt + run.width_pt,
            )
        }
    })
}

pub(super) fn emit_run_glyphs_with_effects(
    env: &mut RunPaintEnv<'_, '_>,
    run: &PositionedRun,
    glyphs: &[PositionedGlyph],
    color: Rgba8,
    list: &mut PageDisplayList,
) -> Option<usize> {
    let dark_canvas = env.options.dark_canvas;
    if let (Some(warp_ctx), Some(fonts)) = (env.active_warp.as_deref_mut(), env.fonts) {
        return paint_warped_run(warp_ctx, fonts, run, glyphs, color, dark_canvas, list);
    }
    if let Some(fonts) = env.fonts {
        let input = RunEffectPaintInput {
            run,
            glyphs,
            base_color: color,
            fonts,
            dark_canvas,
        };
        return paint_styled_glyph_run(&input, list);
    }
    let cmd_idx = list.commands.len();
    push_glyph_run(
        run.font_key.0,
        run.font_size_pt,
        color,
        pack_synthesis_flags(run.synthesis),
        run.variation_coords(),
        glyphs.to_vec(),
        list,
    );
    (list.commands.len() > cmd_idx).then_some(cmd_idx)
}

pub(super) fn paint_run_inner(
    env: &mut RunPaintEnv<'_, '_>,
    run: &PositionedRun,
    line_vertical_mode: VerticalLayoutMode,
    line_link_floor: usize,
    muted_placeholder: bool,
    list: &mut PageDisplayList,
) {
    if run.kind == PositionedRunKind::Hidden {
        return;
    }
    let dark_canvas = env.options.dark_canvas;
    let cmd_start = list.commands.len();
    let active_rev = (env.options.markup_mode == MarkupViewMode::AllMarkup)
        .then_some(run.revision_decoration)
        .flatten();
    let color = if muted_placeholder && active_rev.is_none() {
        placeholder_ink_color(dark_canvas)
    } else {
        adapt_color_for_dark_canvas(
            revision_glyph_color(rgb_to_rgba8(run.color), active_rev),
            dark_canvas,
        )
    };
    let shift = if run.baseline_shift_pt.is_finite() {
        run.baseline_shift_pt
    } else {
        0.0
    };
    let is_vflow = line_vertical_mode.is_vertical_flow();
    if is_vflow && run.vertical_orientation.is_rotated() {
        paint_rotated_vertical_run(env, run, active_rev, color, shift, list);
    } else if is_vflow && run.vertical_orientation == VerticalRunOrientation::UprightVertical {
        paint_upright_vertical_run(env, run, active_rev, color, shift, list);
    } else if !is_vflow
        && line_vertical_mode == VerticalLayoutMode::HorizontalRotatedCcw
        && run.vertical_orientation == VerticalRunOrientation::RotatedCcw90
    {
        paint_lrtbv_rotated_run(env, run, active_rev, color, shift, list);
    } else {
        let is_warped = env.active_warp.is_some();
        if let Some(dec) = active_rev {
            paint_revision_format_tint(run, dec, shift, dark_canvas, list);
        }
        if !run.glyphs.is_empty() {
            let glyphs: Vec<PositionedGlyph> = run
                .glyphs
                .iter()
                .map(|g| PositionedGlyph {
                    glyph_id: g.glyph_id,
                    x: g.x_pt,
                    y: g.y_pt - shift,
                })
                .collect();
            if let Some(glyph_cmd_idx) =
                emit_run_glyphs_with_effects(env, run, &glyphs, color, list)
                && let Some(sem) = env.semantics.as_deref_mut()
            {
                sem.record_glyph_run(run, glyph_cmd_idx);
            }
        }
        if !is_warped {
            paint_run_decorations(run, color, shift, dark_canvas, list);
            paint_emphasis_marks_horizontal(run, color, shift, list);
        }
        if let Some(dec) = active_rev {
            paint_revision_decoration(run, dec, shift, dark_canvas, list);
        }
    }
    if let Some(sem) = env.semantics.as_deref_mut() {
        sem.record_link_run(
            run,
            is_vflow,
            cmd_start,
            list.commands.len(),
            line_link_floor,
        );
    }
}

pub(super) fn build_local_horizontal_run(run: &PositionedRun) -> PositionedRun {
    let mut local = run.clone();
    local.x_pt = 0.0;
    local.baseline_y_pt = 0.0;
    local.vertical_orientation = VerticalRunOrientation::Horizontal;
    local
}

pub(super) fn paint_rotated_vertical_run(
    env: &mut RunPaintEnv<'_, '_>,
    run: &PositionedRun,
    active_rev: Option<RevisionDecoration>,
    color: Rgba8,
    shift: f32,
    list: &mut PageDisplayList,
) {
    let dark_canvas = env.options.dark_canvas;
    let is_cw = run.vertical_orientation == VerticalRunOrientation::RotatedCw90;
    let angle = if is_cw {
        std::f64::consts::FRAC_PI_2
    } else {
        -std::f64::consts::FRAC_PI_2
    };
    let bx = run.x_pt;
    let by = run.baseline_y_pt;
    if !(bx.is_finite() && by.is_finite()) {
        return;
    }
    let local = build_local_horizontal_run(run);
    let run_xf = kurbo::Affine::translate((bx, by)) * kurbo::Affine::rotate(angle);
    if env.active_warp.is_some() {
        paint_rotated_vertical_warped(
            env,
            run,
            &local,
            (bx, by, is_cw, run_xf),
            (active_rev, color, shift),
            list,
        );
        return;
    }
    list.push(DisplayCommand::PushTransform(run_xf));
    if let Some(dec) = active_rev {
        paint_revision_format_tint(&local, dec, shift, dark_canvas, list);
    }
    if !run.glyphs.is_empty() {
        let glyphs: Vec<PositionedGlyph> = run
            .glyphs
            .iter()
            .map(|g| {
                let (lx, ly) = rotated_local_xy(bx, by, is_cw, g.x_pt, g.y_pt);
                PositionedGlyph {
                    glyph_id: g.glyph_id,
                    x: lx as f32,
                    y: (ly as f32) - shift,
                }
            })
            .collect();
        if let Some(glyph_cmd_idx) = emit_run_glyphs_with_effects(env, &local, &glyphs, color, list)
            && let Some(sem) = env.semantics.as_deref_mut()
        {
            sem.record_glyph_run(run, glyph_cmd_idx);
        }
    }
    paint_run_decorations(&local, color, shift, dark_canvas, list);
    paint_emphasis_marks_rotated(run, (bx, by, is_cw), color, shift, list);
    if let Some(dec) = active_rev {
        paint_revision_decoration(&local, dec, shift, dark_canvas, list);
    }
    list.push(DisplayCommand::PopTransform);
}

pub(super) fn rotated_local_xy(bx: f64, by: f64, is_cw: bool, gx: f32, gy: f32) -> (f64, f64) {
    if is_cw {
        (f64::from(gy) - by, bx - f64::from(gx))
    } else {
        (by - f64::from(gy), f64::from(gx) - bx)
    }
}

pub(super) fn paint_rotated_vertical_warped(
    env: &mut RunPaintEnv<'_, '_>,
    run: &PositionedRun,
    local: &PositionedRun,
    geom: (f64, f64, bool, kurbo::Affine),
    style: (Option<RevisionDecoration>, Rgba8, f32),
    list: &mut PageDisplayList,
) {
    let (bx, by, is_cw, run_xf) = geom;
    let (active_rev, color, shift) = style;
    let dark_canvas = env.options.dark_canvas;
    if let Some(dec) = active_rev {
        list.push(DisplayCommand::PushTransform(run_xf));
        paint_revision_format_tint(local, dec, shift, dark_canvas, list);
        paint_revision_decoration(local, dec, shift, dark_canvas, list);
        list.push(DisplayCommand::PopTransform);
    }
    if let (Some(warp_ctx), Some(fonts)) = (env.active_warp.as_deref_mut(), env.fonts)
        && !run.glyphs.is_empty()
    {
        let mapped: Vec<(u32, kurbo::Affine)> = run
            .glyphs
            .iter()
            .filter(|g| g.x_pt.is_finite() && g.y_pt.is_finite())
            .map(|g| {
                let (lx, ly) = rotated_local_xy(bx, by, is_cw, g.x_pt, g.y_pt);
                let page_xf = run_xf * kurbo::Affine::translate((lx, ly - f64::from(shift)));
                (g.glyph_id, page_xf)
            })
            .collect();
        let input = WarpedGlyphsInput {
            run: local,
            glyphs: &mapped,
            base_color: color,
            dark_canvas,
        };
        if let Some(glyph_cmd_idx) = paint_warped_run_glyphs(warp_ctx, fonts, &input, list)
            && let Some(sem) = env.semantics.as_deref_mut()
        {
            sem.record_glyph_run(run, glyph_cmd_idx);
        }
    }
}

pub(super) fn paint_upright_vertical_run(
    env: &mut RunPaintEnv<'_, '_>,
    run: &PositionedRun,
    active_rev: Option<RevisionDecoration>,
    color: Rgba8,
    shift: f32,
    list: &mut PageDisplayList,
) {
    let dark_canvas = env.options.dark_canvas;
    let is_warped = env.active_warp.is_some();
    if let Some(dec) = active_rev
        && matches!(
            dec.kind,
            RevisionKind::FormatChange | RevisionKind::TableCellMerge
        )
        && let Some(rect) = positioned_run_page_rect(run, true)
    {
        let rev_color =
            adapt_color_for_dark_canvas(author_markup_color(dec.author_color), dark_canvas);
        fill_positive_rect(
            rect,
            Rgba8::rgba(
                rev_color.r,
                rev_color.g,
                rev_color.b,
                FORMAT_CHANGE_TINT_ALPHA,
            ),
            list,
        );
    }
    if !run.glyphs.is_empty() {
        let glyphs: Vec<PositionedGlyph> = run
            .glyphs
            .iter()
            .map(|g| PositionedGlyph {
                glyph_id: g.glyph_id,
                x: g.x_pt + shift,
                y: g.y_pt,
            })
            .collect();
        if let Some(glyph_cmd_idx) = emit_run_glyphs_with_effects(env, run, &glyphs, color, list)
            && let Some(sem) = env.semantics.as_deref_mut()
        {
            sem.record_glyph_run(run, glyph_cmd_idx);
        }
    }
    let has_line_deco =
        !is_warped && (run.underline != UnderlineStyle::None || run.strike || run.double_strike);
    if (has_line_deco || active_rev.is_some())
        && run.width_pt > 0.0
        && run.x_pt.is_finite()
        && run.baseline_y_pt.is_finite()
    {
        let size = f64::from(run.font_size_pt.max(1.0));
        let local = build_local_horizontal_run(run);
        let origin = (run.x_pt + size * 0.28, run.baseline_y_pt + run.width_pt);
        list.push(DisplayCommand::PushTransform(
            kurbo::Affine::translate(origin) * kurbo::Affine::rotate(-std::f64::consts::FRAC_PI_2),
        ));
        if has_line_deco {
            paint_run_decorations(&local, color, shift, dark_canvas, list);
        }
        if let Some(dec) = active_rev {
            paint_revision_decoration(&local, dec, shift, dark_canvas, list);
        }
        list.push(DisplayCommand::PopTransform);
    }
    if !is_warped {
        paint_emphasis_marks_upright_vertical(run, color, shift, list);
    }
}

pub(super) fn paint_lrtbv_rotated_run(
    env: &mut RunPaintEnv<'_, '_>,
    run: &PositionedRun,
    active_rev: Option<RevisionDecoration>,
    color: Rgba8,
    shift: f32,
    list: &mut PageDisplayList,
) {
    let dark_canvas = env.options.dark_canvas;
    if let Some(dec) = active_rev {
        paint_revision_format_tint(run, dec, shift, dark_canvas, list);
    }
    let size = f64::from(run.font_size_pt.max(1.0));
    if env.active_warp.is_some() {
        if let (Some(warp_ctx), Some(fonts)) = (env.active_warp.as_deref_mut(), env.fonts)
            && !run.glyphs.is_empty()
        {
            let mapped: Vec<(u32, kurbo::Affine)> = run
                .glyphs
                .iter()
                .filter(|g| g.x_pt.is_finite() && g.y_pt.is_finite())
                .map(|g| {
                    let half_adv = f64::from(g.advance_pt).max(size * 0.5) * 0.5;
                    let gx = f64::from(g.x_pt);
                    let gy = f64::from(g.y_pt) - f64::from(shift);
                    let cx = gx + half_adv;
                    let cy = gy - size * 0.35;
                    let page_xf = kurbo::Affine::translate((cx, cy))
                        * kurbo::Affine::rotate(-std::f64::consts::FRAC_PI_2)
                        * kurbo::Affine::translate((-half_adv, size * 0.35));
                    (g.glyph_id, page_xf)
                })
                .collect();
            let input = WarpedGlyphsInput {
                run,
                glyphs: &mapped,
                base_color: color,
                dark_canvas,
            };
            if let Some(glyph_cmd_idx) = paint_warped_run_glyphs(warp_ctx, fonts, &input, list)
                && let Some(sem) = env.semantics.as_deref_mut()
            {
                sem.record_glyph_run(run, glyph_cmd_idx);
            }
        }
    } else {
        for (idx, g) in run.glyphs.iter().enumerate() {
            let half_adv = f64::from(g.advance_pt).max(size * 0.5) * 0.5;
            let gx = f64::from(g.x_pt);
            let gy = f64::from(g.y_pt) - f64::from(shift);
            let cx = gx + half_adv;
            let cy = gy - size * 0.35;
            list.push(DisplayCommand::PushTransform(
                kurbo::Affine::translate((cx, cy))
                    * kurbo::Affine::rotate(-std::f64::consts::FRAC_PI_2),
            ));
            let single = [PositionedGlyph {
                glyph_id: g.glyph_id,
                x: (-half_adv) as f32,
                y: (size * 0.35) as f32,
            }];
            if let Some(glyph_cmd_idx) =
                emit_run_glyphs_with_effects(env, run, &single, color, list)
                && let Some(sem) = env.semantics.as_deref_mut()
            {
                sem.record_single_glyph_from_run(run, idx, glyph_cmd_idx);
            }
            list.push(DisplayCommand::PopTransform);
        }
        paint_run_decorations(run, color, shift, dark_canvas, list);
        paint_emphasis_marks_horizontal(run, color, shift, list);
    }
    if let Some(dec) = active_rev {
        paint_revision_decoration(run, dec, shift, dark_canvas, list);
    }
}
