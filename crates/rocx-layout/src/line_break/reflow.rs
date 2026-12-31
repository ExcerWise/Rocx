use super::{
    ActiveColumnPage, AnchorCheckpoint, Arc, BandAdvance, BuiltParagraphLines,
    CompatibilityProfile, CompatibilityRule, ConsumeLineOpts, EmptyReflowOutcome,
    FieldSettlementState, LayoutError, LineAtom, LineBox, LineBuildCtx, MAX_PARAGRAPH_LINES,
    MoveWrapReflowCheck, PageMarginOracle, PaginationCursor, ReflowBandCtx, ReflowColumnFill,
    ReflowCursorState, ReflowLineStep, SingleLineBounds, WrapFragEmitMeta, WrapObstacle,
    WrapReflowAdjustCtx, WrapReflowBuffers, WrapReflowCtx, WrapReflowLoopState, WrapReflowStep,
    active_page, adjust_wrap_reflow_widow_and_hyphen, advance_fragment_page_break,
    advance_y_past_full_width_obstacles, available_segments_for_band,
    build_single_line_box_in_bounds, build_wrap_reflow_column_fill, compute_inter_paragraph_gap,
    consume_next_line_atoms, effective_para_style_for_page, emit_wrap_reflow_frag_box,
    find_explicit_break_split, is_mid_hangul_word_break, line_break_offsets, line_start_indent,
    line_visual_horizontal_bounds, measure_text_advance, next_obstacle_clear_y, note_ref_run_style,
    note_separator_rule_width, read_wrap_reflow_col_geom, resolve_empty_reflow_frag,
    resolve_note_ref_label, rollback_first_frag_and_retry, rollback_frag_and_advance_page,
    should_move_wrap_reflow_frag, translate_line_box,
};

pub(super) fn has_active_wrap_overlap(
    col_x0: f64,
    col_w: f64,
    y_start: f64,
    obstacles: &[WrapObstacle],
) -> bool {
    obstacles.iter().any(|o| {
        o.wrap_kind != crate::drawing::DrawingWrapKind::None
            && o.outer_rect.y1 > y_start + 0.1
            && o.outer_rect.x1 > col_x0 + 0.5
            && o.outer_rect.x0 < col_x0 + col_w - 0.5
    })
}

pub(super) fn next_atom_min_width(
    ctx: &LineBuildCtx<'_>,
    atom: &LineAtom,
) -> Result<f64, LayoutError> {
    match atom {
        LineAtom::Drawing(d) => Ok(d.width_pt),
        LineAtom::AttachmentCard(c) => Ok(c.card.rect.width()),
        LineAtom::Math(m) => Ok(m.math.rect.width()),
        LineAtom::Ruby(rb) => Ok(rb.ruby.inline_width_pt),
        LineAtom::OrnamentGroup(og) => Ok(og.width_pt),
        LineAtom::NoteRef(nr) => {
            let label = resolve_note_ref_label(nr, ctx.note_marks, ctx.active_note_id);
            if label.is_empty() {
                Ok(0.0)
            } else {
                measure_text_advance(ctx, &label, &note_ref_run_style(nr))
            }
        }
        LineAtom::NoteSeparator(ns) => {
            Ok(note_separator_rule_width(ctx.col_width, ns.is_continuation))
        }
        LineAtom::Text(txt) => {
            let word_wrap = ctx.para_style.word_wrap()
                && !ctx
                    .compat
                    .applies(CompatibilityRule::UseWord97LineBreakRules);
            for b_idx in line_break_offsets(&txt.text) {
                if word_wrap && b_idx < txt.text.len() && is_mid_hangul_word_break(&txt.text, b_idx)
                {
                    continue;
                }
                if b_idx > 0 && b_idx <= txt.text.len() {
                    let word = txt.text[..b_idx].trim();
                    if !word.is_empty() {
                        return measure_text_advance(ctx, word, &txt.style);
                    }
                }
            }
            measure_text_advance(ctx, txt.text.trim(), &txt.style)
        }
        LineAtom::Tab(_)
        | LineAtom::Break(_)
        | LineAtom::Hidden(_)
        | LineAtom::SoftHyphen(_)
        | LineAtom::BidiControl(_) => Ok(0.0),
    }
}

pub(super) fn next_band_height_hint(atoms: &[LineAtom], cursor: usize, empty_h: f64) -> f64 {
    let mut h = empty_h.max(8.0);
    for atom in &atoms[cursor..] {
        match atom {
            LineAtom::Drawing(d) => h = h.max(d.height_pt),
            LineAtom::AttachmentCard(c) => h = h.max(c.card.rect.height()),
            LineAtom::Math(m) => h = h.max(m.math.rect.height()),
            LineAtom::Ruby(rb) => h = h.max(rb.ruby.ascent_pt + rb.ruby.descent_pt),
            LineAtom::OrnamentGroup(og) => h = h.max(og.ascent_pt + og.descent_pt),
            LineAtom::Break(_) => break,
            LineAtom::Text(_) => break,
            _ => {}
        }
    }
    h
}

pub(super) fn reflow_segment_rel_bounds(
    band: &ReflowBandCtx<'_>,
    sx0: f64,
    sx1: f64,
    logical_line_idx: usize,
) -> (f64, f64, f64) {
    let left_margin_side = sx0 <= band.col_x0 + 0.5;
    let right_margin_side = sx1 >= band.col_x0 + band.col_w - 0.5;
    let (left_ind, right_ind) = if band.line_ctx.para_style.bidi() {
        let li = if left_margin_side {
            band.line_ctx.para_style.indent_right_pt
        } else {
            0.0
        };
        let ri = if right_margin_side {
            line_start_indent(band.line_ctx.para_style, logical_line_idx)
        } else {
            0.0
        };
        (li, ri)
    } else {
        let li = if logical_line_idx == 0 {
            line_start_indent(band.line_ctx.para_style, 0)
        } else if left_margin_side {
            band.line_ctx.para_style.indent_left_pt
        } else {
            0.0
        };
        let ri = if right_margin_side {
            band.line_ctx.para_style.indent_right_pt
        } else {
            0.0
        };
        (li, ri)
    };
    let seg_start_rel = (sx0 - band.col_x0) + left_ind;
    let seg_end_rel = (sx1 - band.col_x0) - right_ind;
    let avail_w = (seg_end_rel - seg_start_rel).max(1.0);
    (seg_start_rel, seg_end_rel, avail_w)
}

pub(super) fn place_reflow_segment_line(
    band: &ReflowBandCtx<'_>,
    seg_start_rel: f64,
    seg_end_rel: f64,
    avail_w: f64,
    cur_y: f64,
    seg_idx: usize,
    state: &mut ReflowCursorState<'_>,
) -> Result<(LineBox, ReflowLineStep, bool), LayoutError> {
    let atom_cursor_before = state.atom_cursor;
    let line_idx_before = state.logical_line_idx;
    let consecutive_hyphens_before = state.consecutive_hyphens;
    let limit = band.line_ctx.hyphenation.consecutive_hyphen_limit;
    let allow_auto_hyphen = band.line_ctx.hyphenation.auto_hyphenation
        && !band.line_ctx.para_style.suppress_auto_hyphens()
        && !state.suppress_hyphen_once
        && (limit == 0 || state.consecutive_hyphens < limit);
    state.suppress_hyphen_once = false;
    let step = consume_next_line_atoms(
        &band.line_ctx,
        state.work_atoms,
        &mut state.atom_cursor,
        ConsumeLineOpts {
            line_idx: state.logical_line_idx,
            avail: avail_w,
            line_start_override: Some(seg_start_rel),
            allow_auto_hyphen,
        },
    )?;
    if step.ended_with_hyphen {
        state.consecutive_hyphens = state.consecutive_hyphens.saturating_add(1);
    } else {
        state.consecutive_hyphens = 0;
    }
    let ck = ReflowLineStep {
        atom_cursor_before,
        replaced_atom: step.replaced_atom,
        line_idx_before,
        consecutive_hyphens_before,
        band_y: cur_y,
        seg_idx,
    };
    let is_last = state.atom_cursor >= state.work_atoms.len();
    let mut lb = build_single_line_box_in_bounds(
        &band.line_ctx,
        SingleLineBounds {
            line_index: state.logical_line_idx,
            is_last_line: is_last,
            ended_by_manual_break: step.ended_manual,
            ended_by_page_break: step.ended_page,
            start_rel: seg_start_rel,
            end_rel: seg_end_rel,
        },
        &step.atoms,
    )?;
    translate_line_box(&mut lb, band.col_x0, cur_y);
    state.logical_line_idx += 1;
    Ok((lb, ck, step.had_emergency_break))
}

pub(super) fn place_single_band_with_wrap(
    band: &ReflowBandCtx<'_>,
    cur_y: f64,
    state: &mut ReflowCursorState<'_>,
    obstacles: &[WrapObstacle],
    frag_lines: &mut Vec<LineBox>,
    checkpoints: &mut Vec<ReflowLineStep>,
) -> Result<BandAdvance, LayoutError> {
    let segs = available_segments_for_band(
        band.col_x0,
        band.col_x0 + band.col_w,
        cur_y,
        cur_y + band.est_h,
        obstacles,
        band.line_ctx.compat,
    );
    if segs.is_empty() {
        let next_y = next_obstacle_clear_y(cur_y, cur_y + band.est_h, obstacles)
            .unwrap_or(cur_y + band.est_h);
        return Ok(BandAdvance::SkippedTo(next_y));
    }

    let mut band_max_h = 0.0_f64;
    let has_clear_below = next_obstacle_clear_y(cur_y, cur_y + band.est_h, obstacles).is_some();
    for (seg_i, &(sx0, sx1)) in segs.iter().enumerate() {
        if state.atom_cursor >= state.work_atoms.len() {
            break;
        }
        let (seg_start_rel, seg_end_rel, avail_w) =
            reflow_segment_rel_bounds(band, sx0, sx1, state.logical_line_idx);
        let min_word_w = next_atom_min_width(&band.line_ctx, &state.work_atoms[state.atom_cursor])?;
        if min_word_w > avail_w + 0.5
            && avail_w < band.col_w * 0.75
            && (seg_i + 1 < segs.len() || has_clear_below)
        {
            continue;
        }
        let (lb, ck, _) = place_reflow_segment_line(
            band,
            seg_start_rel,
            seg_end_rel,
            avail_w,
            cur_y,
            seg_i,
            state,
        )?;
        band_max_h = band_max_h.max(lb.rect.height());
        frag_lines.push(lb);
        checkpoints.push(ck);
    }

    if band_max_h <= 0.0 {
        let next_y = next_obstacle_clear_y(cur_y, cur_y + band.est_h, obstacles)
            .unwrap_or(cur_y + band.est_h);
        Ok(BandAdvance::SkippedTo(next_y))
    } else {
        Ok(BandAdvance::Emitted(cur_y + band_max_h))
    }
}

pub(super) fn remaining_atoms_fit_single_line(
    band: &ReflowBandCtx<'_>,
    remaining: &[LineAtom],
    logical_line_idx: usize,
) -> Result<bool, LayoutError> {
    if remaining.is_empty() {
        return Ok(false);
    }
    if remaining.len() > 1
        && remaining[..remaining.len() - 1]
            .iter()
            .any(|a| matches!(a, LineAtom::Break(_)))
    {
        return Ok(false);
    }
    let (start_rel, end_rel) = line_visual_horizontal_bounds(
        band.line_ctx.para_style,
        band.col_w,
        logical_line_idx,
        band.line_ctx.char_grid_pitch_pt(),
    );
    let avail_w = (end_rel - start_rel).max(12.0);
    let mut probe_work = remaining.to_vec();
    let mut probe_cursor = 0usize;
    let _ = consume_next_line_atoms(
        &band.line_ctx,
        &mut probe_work,
        &mut probe_cursor,
        ConsumeLineOpts {
            line_idx: logical_line_idx,
            avail: avail_w,
            line_start_override: Some(start_rel),
            allow_auto_hyphen: false,
        },
    )?;
    Ok(probe_cursor >= probe_work.len())
}

pub(super) fn fill_reflow_column_bands(
    fill: &ReflowColumnFill<'_>,
    state: &mut ReflowCursorState<'_>,
    obstacles: &[WrapObstacle],
) -> Result<(Vec<LineBox>, Vec<ReflowLineStep>, f64, bool), LayoutError> {
    let mut frag_lines = Vec::new();
    let mut checkpoints = Vec::new();
    let mut cur_y = fill.start_y;
    let mut need_page_break = false;
    let mut guard = 0usize;

    while state.atom_cursor < state.work_atoms.len() {
        guard += 1;
        if guard > MAX_PARAGRAPH_LINES {
            break;
        }
        let est_h = next_band_height_hint(
            state.work_atoms,
            state.atom_cursor,
            fill.band.line_ctx.empty_height_pt,
        );
        if cur_y + est_h > fill.col_bottom + 0.5 && (!fill.is_top || !frag_lines.is_empty()) {
            break;
        }
        let band = ReflowBandCtx {
            line_ctx: LineBuildCtx {
                part_id: fill.band.line_ctx.part_id,
                paragraph_id: fill.band.line_ctx.paragraph_id,
                para_style: fill.band.line_ctx.para_style,
                marker: fill.band.line_ctx.marker,
                col_width: fill.band.col_width_val(),
                default_tab_stop_pt: fill.band.line_ctx.default_tab_stop_pt,
                compat: fill.band.line_ctx.compat,
                measurer: fill.band.line_ctx.measurer,
                empty_ascent_pt: fill.band.line_ctx.empty_ascent_pt,
                empty_height_pt: fill.band.line_ctx.empty_height_pt,
                para_has_cjk: fill.band.line_ctx.para_has_cjk,
                grid_pitch_pt: fill.band.line_ctx.grid_pitch_pt,
                char_grid: fill.band.line_ctx.char_grid,
                default_ea_font_size_pt: fill.band.line_ctx.default_ea_font_size_pt,
                kinsoku_settings: fill.band.line_ctx.kinsoku_settings,
                default_ea_lang: fill.band.line_ctx.default_ea_lang,
                note_marks: fill.band.line_ctx.note_marks,
                active_note_id: fill.band.line_ctx.active_note_id,
                display_math_align: fill.band.line_ctx.display_math_align,
                change_markers: fill.band.line_ctx.change_markers,
                ppr_change_author: fill.band.line_ctx.ppr_change_author,
                has_section_break: fill.band.line_ctx.has_section_break,
                no_wrap: fill.band.line_ctx.no_wrap,
                vertical_mode: fill.band.line_ctx.vertical_mode,
                paragraph_composer: fill.band.line_ctx.paragraph_composer,
                hyphenation: fill.band.line_ctx.hyphenation,
                hyphenators: fill.band.line_ctx.hyphenators,
            },
            col_x0: fill.band.col_x0,
            col_w: fill.band.col_w,
            est_h,
        };
        match place_single_band_with_wrap(
            &band,
            cur_y,
            state,
            obstacles,
            &mut frag_lines,
            &mut checkpoints,
        )? {
            BandAdvance::SkippedTo(next_y) => {
                cur_y = next_y;
                if cur_y + est_h > fill.col_bottom + 0.5 {
                    break;
                }
            }
            BandAdvance::Emitted(next_y) => {
                cur_y = next_y;
                if frag_lines.last().is_some_and(|l| l.ended_by_page_break) {
                    need_page_break = true;
                    break;
                }
            }
        }
    }

    Ok((frag_lines, checkpoints, cur_y, need_page_break))
}

pub(super) fn next_para_min_keep_height(np: &BuiltParagraphLines) -> f64 {
    if np.lines.is_empty() {
        return np.empty_line_height_pt;
    }
    let effective = if np.para_style.keep_lines() {
        np.lines.len()
    } else if np.para_style.widow_control() && np.lines.len() >= 2 {
        let count = if np.lines.len() <= 3 {
            np.lines.len()
        } else {
            2
        };
        find_explicit_break_split(&np.lines[..count]).map_or(count, |(brk_len, _)| brk_len.max(1))
    } else {
        1
    };
    np.lines[..effective].iter().map(|l| l.rect.height()).sum()
}

pub(super) fn next_para_overflows_after_reflow(
    p: &BuiltParagraphLines,
    next_para: Option<&BuiltParagraphLines>,
    col_bounds: (f64, f64, f64),
    cur_y: f64,
    obstacles: &[WrapObstacle],
    compat: &CompatibilityProfile,
    fixed_spacing: bool,
) -> bool {
    let (col_x0, col_w, col_bottom) = col_bounds;
    let Some(np) = next_para else {
        return false;
    };
    let next_first_h = next_para_min_keep_height(np);
    let next_gap = compute_inter_paragraph_gap(Some(p), np, false, fixed_spacing).0;
    let ny = advance_y_past_full_width_obstacles(
        col_x0,
        col_w,
        cur_y + next_gap,
        next_first_h,
        obstacles,
        compat,
    );
    ny + next_first_h > col_bottom + 0.5
}

pub(super) fn run_wrap_reflow_step(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: &mut PaginationCursor<'_>,
    rctx: WrapReflowCtx<'_>,
    settlement: &mut FieldSettlementState,
    work_atoms: &mut [LineAtom],
    state: &mut WrapReflowLoopState,
    first_anchors_ck: &mut Option<AnchorCheckpoint>,
) -> Result<Option<WrapReflowStep>, LayoutError> {
    let frag_start = state.cursor_tuple();
    let is_first_frag = !state.first_frag_emitted;
    let is_even_page = active_page(pages)?.display_page_number.is_multiple_of(2);
    let eff_para_style = effective_para_style_for_page(&rctx.p.para_style, is_even_page);
    let col_geom = read_wrap_reflow_col_geom(
        active_page(pages)?,
        rctx.p,
        is_first_frag,
        cursor.fixed_spacing,
        rctx.orcl.read.compat,
    );
    let fill = build_wrap_reflow_column_fill(rctx.p, eff_para_style.as_ref(), rctx.orcl, &col_geom);
    let (frag_lines, checkpoints, cur_y, need_page_break) = run_wrap_band_fill(
        &fill,
        work_atoms,
        state,
        &active_page(pages)?.wrap_obstacles,
    )?;
    let mut bufs = WrapReflowBuffers {
        work_atoms,
        state,
        frag_lines,
        checkpoints,
        cur_y,
    };
    let all_consumed = bufs.state.atom_cursor >= bufs.work_atoms.len();
    let single_line_rem = !all_consumed
        && rctx.p.para_style.widow_control()
        && !need_page_break
        && remaining_atoms_fit_single_line(
            &fill.band,
            &bufs.work_atoms[bufs.state.atom_cursor..],
            bufs.state.logical_line_idx,
        )?;
    if should_move_wrap_reflow_frag(MoveWrapReflowCheck {
        p: rctx.p,
        next_para: rctx.next_para,
        geom: &col_geom,
        frag_lines: &bufs.frag_lines,
        cur_y: bufs.cur_y,
        obstacles: &active_page(pages)?.wrap_obstacles,
        compat: rctx.orcl.read.compat,
        cursor,
        is_first_frag,
        all_consumed,
        single_line_rem,
        need_page_break,
    }) {
        if is_first_frag {
            return rollback_first_frag_and_retry(pages, cursor, first_anchors_ck.take()).map(Some);
        }
        rollback_frag_and_advance_page(pages, cursor, bufs, frag_start)?;
        return Ok(None);
    }

    if adjust_wrap_reflow_widow_and_hyphen(
        &fill.band,
        &active_page(pages)?.wrap_obstacles,
        &mut bufs,
        WrapReflowAdjustCtx {
            start_y: col_geom.start_y,
            widow_control: rctx.p.para_style.widow_control(),
            single_line_rem,
            need_page_break,
            virtual_unbounded: cursor.virtual_unbounded,
            across_page_rule: rctx.orcl.read.hyphenation.across_page_rule,
            is_top: col_geom.is_top,
        },
    )? {
        rollback_frag_and_advance_page(pages, cursor, bufs, frag_start)?;
        return Ok(None);
    }

    if bufs.frag_lines.is_empty() {
        match resolve_empty_reflow_frag(
            pages,
            cursor,
            &fill,
            &mut bufs,
            col_geom.is_top,
            is_first_frag,
            first_anchors_ck,
        )? {
            EmptyReflowOutcome::KeepGoing => {}
            EmptyReflowOutcome::ContinueLoop => return Ok(None),
            EmptyReflowOutcome::ReturnStep(step) => return Ok(Some(step)),
        }
    }

    *first_anchors_ck = None;
    let is_final_frag = emit_wrap_reflow_frag_box(
        pages,
        rctx.p,
        rctx.next_para,
        &col_geom,
        bufs,
        WrapFragEmitMeta {
            is_first_frag,
            collect_tc: cursor.collect_tc,
            swap_borders_facing_pages: rctx
                .orcl
                .read
                .compat
                .applies(CompatibilityRule::SwapBordersFacingPages),
        },
        settlement,
    )?;
    if !is_final_frag {
        advance_fragment_page_break(pages, cursor, need_page_break)?;
    }
    Ok(None)
}

pub(super) fn place_paragraph_with_wrap_reflow(
    pages: &mut Vec<ActiveColumnPage>,
    mut cursor: PaginationCursor<'_>,
    p: &Arc<BuiltParagraphLines>,
    next_para: Option<&BuiltParagraphLines>,
    settlement: &mut FieldSettlementState,
    orcl: PageMarginOracle<'_>,
    mut first_anchors_ck: Option<AnchorCheckpoint>,
) -> Result<WrapReflowStep, LayoutError> {
    let mut work_atoms = p.reflow.atoms.clone();
    let mut state = WrapReflowLoopState::default();
    let mut guard = 0usize;

    while state.atom_cursor < work_atoms.len() {
        guard += 1;
        if guard > MAX_PARAGRAPH_LINES {
            break;
        }
        if let Some(step) = run_wrap_reflow_step(
            pages,
            &mut cursor,
            WrapReflowCtx { p, next_para, orcl },
            settlement,
            &mut work_atoms,
            &mut state,
            &mut first_anchors_ck,
        )? {
            return Ok(step);
        }
    }
    Ok(WrapReflowStep::Done)
}

pub(super) fn run_wrap_band_fill(
    fill: &ReflowColumnFill<'_>,
    work_atoms: &mut [LineAtom],
    state: &mut WrapReflowLoopState,
    obstacles: &[WrapObstacle],
) -> Result<(Vec<LineBox>, Vec<ReflowLineStep>, f64, bool), LayoutError> {
    let mut cursor_state = ReflowCursorState {
        work_atoms,
        atom_cursor: state.atom_cursor,
        logical_line_idx: state.logical_line_idx,
        consecutive_hyphens: state.consecutive_hyphens,
        suppress_hyphen_once: false,
    };
    let res = fill_reflow_column_bands(fill, &mut cursor_state, obstacles)?;
    state.sync_from(&cursor_state);
    Ok(res)
}
