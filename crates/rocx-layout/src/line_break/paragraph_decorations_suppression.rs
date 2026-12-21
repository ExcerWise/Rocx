use super::{
    ActiveColumnPage, AnchorCheckpoint, Arc, BlockBox, BorderBox, BorderEdgeKind,
    BuiltParagraphLines, CompatibilityModeClass, CompatibilityProfile, CompatibilityRule,
    EmptyReflowOutcome, FieldSettlementState, HyphenationAcrossPageRule, InlineSpacerKind,
    LayoutError, LineAtom, LineBox, LineBuildCtx, LineSpacingRule, MAX_PARAGRAPH_SPACING_PT,
    MoveWrapReflowCheck, PageMarginOracle, PaginationCursor, ParagraphBorderSuppression,
    ParagraphComposerMode, ParagraphFragEmitParams, PoppedReflowLine, Rect, ReflowBandCtx,
    ReflowColumnFill, ReflowCursorState, ReflowLineStep, ResolvedBorderEdge,
    ResolvedParagraphStyle, ShadingBox, ShadingKind, WrapFragEmitMeta, WrapObstacle,
    WrapReflowAdjustCtx, WrapReflowBuffers, WrapReflowColGeom, WrapReflowStep, active_page_mut,
    advance_fragment_page_break, at_column_or_drop_cap_pair_top, available_segments_for_band,
    border_group_matches, effective_para_style_for_page, emit_paragraph_fragment_box,
    fill_reflow_column_bands, is_visible_border, line_has_visible_non_ws, make_border_box,
    next_para_overflows_after_reflow, place_reflow_segment_line, reflow_segment_rel_bounds,
    rollback_page_anchors, shift_line_contents_xy,
};

pub(super) fn rollback_frag_and_advance_page(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: &mut PaginationCursor<'_>,
    bufs: WrapReflowBuffers<'_>,
    frag_start: (usize, usize, u16),
) -> Result<(), LayoutError> {
    rollback_all_reflow_checkpoints(bufs.work_atoms, bufs.checkpoints);
    bufs.state.restore_tuple(frag_start);
    advance_fragment_page_break(pages, cursor, false)
}

pub(super) fn resolve_empty_reflow_frag(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: &mut PaginationCursor<'_>,
    fill: &ReflowColumnFill<'_>,
    bufs: &mut WrapReflowBuffers<'_>,
    is_top: bool,
    is_first_frag: bool,
    first_anchors_ck: &mut Option<AnchorCheckpoint>,
) -> Result<EmptyReflowOutcome, LayoutError> {
    if is_top {
        let mut forced_state = ReflowCursorState {
            work_atoms: bufs.work_atoms,
            atom_cursor: bufs.state.atom_cursor,
            logical_line_idx: bufs.state.logical_line_idx,
            consecutive_hyphens: bufs.state.consecutive_hyphens,
            suppress_hyphen_once: false,
        };
        let (forced_lines, _, forced_y, _) =
            fill_reflow_column_bands(fill, &mut forced_state, &[])?;
        bufs.state.sync_from(&forced_state);
        bufs.frag_lines = forced_lines;
        bufs.cur_y = forced_y;
    }
    if !bufs.frag_lines.is_empty() {
        return Ok(EmptyReflowOutcome::KeepGoing);
    }
    if is_first_frag && let Some(ck) = first_anchors_ck.take() {
        let step = rollback_first_frag_and_retry(pages, cursor, Some(ck))?;
        return Ok(EmptyReflowOutcome::ReturnStep(step));
    }
    advance_fragment_page_break(pages, cursor, false)?;
    Ok(EmptyReflowOutcome::ContinueLoop)
}

pub(super) fn emit_wrap_reflow_frag_box(
    pages: &mut [ActiveColumnPage],
    p: &Arc<BuiltParagraphLines>,
    next_para: Option<&BuiltParagraphLines>,
    col_geom: &WrapReflowColGeom,
    bufs: WrapReflowBuffers<'_>,
    meta: WrapFragEmitMeta,
    settlement: &mut FieldSettlementState,
) -> Result<bool, LayoutError> {
    let frag_y0 = bufs
        .frag_lines
        .first()
        .map_or(col_geom.start_y, |l| l.rect.y0);
    let content_rect = Rect::new(
        col_geom.col_x0,
        frag_y0,
        col_geom.col_x0 + col_geom.col_w,
        bufs.cur_y,
    );
    let is_final_frag = bufs.state.atom_cursor >= p.reflow.atoms.len();
    bufs.state.first_frag_emitted = true;
    emit_paragraph_fragment_box(
        pages,
        ParagraphFragEmitParams {
            p,
            next_para,
            content_rect,
            is_first_frag: meta.is_first_frag,
            is_final_frag,
            space_before_col: if meta.is_first_frag {
                col_geom.sb_col
            } else {
                0.0
            },
            ctx_applied: meta.is_first_frag && col_geom.ctx_a,
            collect_tc: meta.collect_tc,
            swap_borders_facing_pages: meta.swap_borders_facing_pages,
            frag_lines: bufs.frag_lines,
        },
        &mut bufs.state.recorded_start,
        settlement,
    )?;
    Ok(is_final_frag)
}

pub(super) fn read_wrap_reflow_col_geom(
    ap: &ActiveColumnPage,
    p: &BuiltParagraphLines,
    is_first_frag: bool,
    fixed_spacing: bool,
    compat: &CompatibilityProfile,
) -> WrapReflowColGeom {
    let col_idx = ap.cur_col_idx;
    let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[col_idx].x_offset_pt;
    let col_w = ap.spec.columns[col_idx].width_pt;
    let col_bottom = ap.col_bottom_pt();
    let is_top = at_column_or_drop_cap_pair_top(Some(ap));
    let (gap, sb_col, ctx_a) = if is_first_frag {
        compute_inter_paragraph_gap_for_page(ap, p, is_top, fixed_spacing, compat)
    } else {
        (0.0, 0.0, false)
    };
    let pad_t = para_top_border_pad_pt(p, frag_suppress_top(ap, p, is_first_frag).0);
    WrapReflowColGeom {
        col_x0,
        col_w,
        col_bottom,
        is_top,
        sb_col,
        ctx_a,
        start_y: ap.cursor_y + gap + pad_t,
    }
}

pub(super) fn build_wrap_reflow_column_fill<'a>(
    p: &'a BuiltParagraphLines,
    para_style: &'a ResolvedParagraphStyle,
    orcl: PageMarginOracle<'a>,
    geom: &WrapReflowColGeom,
) -> ReflowColumnFill<'a> {
    ReflowColumnFill {
        band: ReflowBandCtx {
            line_ctx: LineBuildCtx {
                part_id: &p.part_id,
                paragraph_id: p.paragraph_id,
                para_style,
                marker: p.reflow.marker_resolved.as_ref(),
                col_width: geom.col_w,
                default_tab_stop_pt: p.reflow.default_tab_stop_pt,
                compat: orcl.read.compat,
                measurer: orcl.read.measurer,
                empty_ascent_pt: p.empty_baseline_y_pt,
                empty_height_pt: p.empty_line_height_pt,
                para_has_cjk: p.reflow.para_has_cjk,
                grid_pitch_pt: p.reflow.effective_grid_pitch,
                char_grid: p.reflow.char_grid,
                default_ea_font_size_pt: p.reflow.default_ea_font_size_pt,
                kinsoku_settings: orcl.read.cascade.kinsoku_settings(),
                default_ea_lang: orcl.read.cascade.default_east_asia_lang(),
                note_marks: Some(orcl.note_marks),
                active_note_id: None,
                display_math_align: p.reflow.display_math_align,
                change_markers: &p.reflow.change_markers,
                ppr_change_author: p.reflow.ppr_change_author,
                has_section_break: p.reflow.has_section_break,
                no_wrap: false,
                vertical_mode: p.vertical_mode,
                paragraph_composer: ParagraphComposerMode::Greedy,
                hyphenation: orcl.read.hyphenation,
                hyphenators: orcl.read.hyphenators,
            },
            col_x0: geom.col_x0,
            col_w: geom.col_w,
            est_h: p.empty_line_height_pt,
        },
        col_bottom: geom.col_bottom,
        is_top: geom.is_top,
        start_y: geom.start_y,
    }
}

pub(super) fn should_move_wrap_reflow_frag(chk: MoveWrapReflowCheck<'_>) -> bool {
    if chk.cursor.virtual_unbounded || chk.geom.is_top {
        return false;
    }
    let widow_blocks_split = !chk.all_consumed
        && chk.p.para_style.widow_control()
        && !chk.need_page_break
        && (chk.frag_lines.len() < 2 || (chk.frag_lines.len() == 2 && chk.single_line_rem));
    let keep_next_overflows = chk.all_consumed
        && chk.p.para_style.keep_next()
        && next_para_overflows_after_reflow(
            chk.p,
            chk.next_para,
            (chk.geom.col_x0, chk.geom.col_w, chk.geom.col_bottom),
            chk.cur_y,
            chk.obstacles,
            chk.compat,
            chk.cursor.fixed_spacing,
        );
    chk.frag_lines.is_empty()
        || (chk.is_first_frag && chk.p.para_style.keep_lines() && !chk.all_consumed)
        || (chk.is_first_frag && widow_blocks_split)
        || keep_next_overflows
}

pub(super) fn rollback_first_frag_and_retry(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: &mut PaginationCursor<'_>,
    ck: Option<AnchorCheckpoint>,
) -> Result<WrapReflowStep, LayoutError> {
    if let Some(ck) = ck {
        rollback_page_anchors(active_page_mut(pages)?, ck);
    }
    advance_fragment_page_break(pages, cursor, false)?;
    Ok(WrapReflowStep::RetryAfterMoveFirstFrag)
}

pub(super) fn rollback_all_reflow_checkpoints(
    work_atoms: &mut [LineAtom],
    checkpoints: Vec<ReflowLineStep>,
) {
    for ck in checkpoints.into_iter().rev() {
        if let Some((idx, orig)) = ck.replaced_atom {
            work_atoms[idx] = orig;
        }
    }
}

pub(super) fn pop_last_reflow_line(
    bufs: &mut WrapReflowBuffers<'_>,
    start_y: f64,
) -> Option<PoppedReflowLine> {
    let ck = bufs.checkpoints.pop()?;
    let line = bufs.frag_lines.pop()?;
    let modified_atom = if let Some((idx, orig)) = &ck.replaced_atom {
        let prev_mod = bufs.work_atoms[*idx].clone();
        bufs.work_atoms[*idx] = orig.clone();
        Some((*idx, prev_mod))
    } else {
        None
    };
    bufs.state.atom_cursor = ck.atom_cursor_before;
    bufs.state.logical_line_idx = ck.line_idx_before;
    bufs.state.consecutive_hyphens = ck.consecutive_hyphens_before;
    bufs.cur_y = bufs
        .frag_lines
        .iter()
        .map(|l| l.rect.y1)
        .fold(start_y, f64::max);
    Some(PoppedReflowLine {
        line,
        ck,
        modified_atom,
    })
}

pub(super) fn try_rebreak_reflow_move_word(
    band: &ReflowBandCtx<'_>,
    obstacles: &[WrapObstacle],
    bufs: &mut WrapReflowBuffers<'_>,
    ctx: &WrapReflowAdjustCtx,
) -> Result<bool, LayoutError> {
    let Some(PoppedReflowLine {
        line: orig_line,
        ck: orig_ck,
        modified_atom: orig_mod,
    }) = pop_last_reflow_line(bufs, ctx.start_y)
    else {
        return Ok(false);
    };
    let saved_tuple = bufs.state.cursor_tuple();
    let segs = available_segments_for_band(
        band.col_x0,
        band.col_x0 + band.col_w,
        orig_ck.band_y,
        orig_ck.band_y + band.est_h,
        obstacles,
        band.line_ctx.compat,
    );
    if let Some(&(sx0, sx1)) = segs.get(orig_ck.seg_idx) {
        let (seg_start_rel, seg_end_rel, avail_w) =
            reflow_segment_rel_bounds(band, sx0, sx1, bufs.state.logical_line_idx);
        let mut temp_state = ReflowCursorState {
            work_atoms: bufs.work_atoms,
            atom_cursor: bufs.state.atom_cursor,
            logical_line_idx: bufs.state.logical_line_idx,
            consecutive_hyphens: bufs.state.consecutive_hyphens,
            suppress_hyphen_once: true,
        };
        let (new_lb, new_ck, had_emergency) = place_reflow_segment_line(
            band,
            seg_start_rel,
            seg_end_rel,
            avail_w,
            orig_ck.band_y,
            orig_ck.seg_idx,
            &mut temp_state,
        )?;
        let valid_move_word = !had_emergency
            && !new_lb.ended_with_hyphen
            && new_lb.utf16_end < orig_line.utf16_end
            && line_has_visible_non_ws(&new_lb);
        if valid_move_word {
            bufs.state.sync_from(&temp_state);
            bufs.frag_lines.push(new_lb);
            bufs.checkpoints.push(new_ck);
            bufs.cur_y = bufs
                .frag_lines
                .iter()
                .map(|l| l.rect.y1)
                .fold(ctx.start_y, f64::max);
            return Ok(false);
        }
        if let Some((idx, orig)) = new_ck.replaced_atom {
            bufs.work_atoms[idx] = orig;
        }
        bufs.state.restore_tuple(saved_tuple);
    }
    // Fall back to MoveLine when MoveWord cannot break cleanly before the hyphenated word.
    if !bufs.frag_lines.is_empty() {
        return Ok(false);
    }
    if !ctx.is_top {
        return Ok(true);
    }
    // Single-line page top guard: restore original line so page makes forward progress.
    if let Some((idx, mod_atom)) = orig_mod {
        bufs.work_atoms[idx] = mod_atom;
    }
    bufs.state.atom_cursor = orig_ck.atom_cursor_before;
    bufs.state.logical_line_idx = orig_ck.line_idx_before;
    bufs.state.consecutive_hyphens = orig_ck.consecutive_hyphens_before;
    bufs.frag_lines.push(orig_line);
    bufs.checkpoints.push(orig_ck);
    bufs.cur_y = bufs
        .frag_lines
        .iter()
        .map(|l| l.rect.y1)
        .fold(ctx.start_y, f64::max);
    Ok(false)
}

pub(super) fn adjust_wrap_reflow_widow_and_hyphen(
    band: &ReflowBandCtx<'_>,
    obstacles: &[WrapObstacle],
    bufs: &mut WrapReflowBuffers<'_>,
    ctx: WrapReflowAdjustCtx,
) -> Result<bool, LayoutError> {
    let all_consumed = bufs.state.atom_cursor >= bufs.work_atoms.len();
    if !all_consumed
        && ctx.widow_control
        && ctx.single_line_rem
        && !ctx.need_page_break
        && bufs.frag_lines.len() >= 3
    {
        let _ = pop_last_reflow_line(bufs, ctx.start_y);
    }
    let at_hyphen_boundary = bufs.state.atom_cursor < bufs.work_atoms.len()
        && !ctx.need_page_break
        && !ctx.virtual_unbounded
        && bufs.frag_lines.last().is_some_and(|l| l.ended_with_hyphen);
    if !at_hyphen_boundary {
        return Ok(false);
    }
    match ctx.across_page_rule {
        HyphenationAcrossPageRule::Allow => Ok(false),
        HyphenationAcrossPageRule::MoveLine => {
            if bufs.frag_lines.len() >= 2 {
                let _ = pop_last_reflow_line(bufs, ctx.start_y);
                Ok(false)
            } else {
                Ok(!ctx.is_top)
            }
        }
        HyphenationAcrossPageRule::MoveWord => {
            try_rebreak_reflow_move_word(band, obstacles, bufs, &ctx)
        }
    }
}

pub(crate) fn count_fitting_lines(lines: &[LineBox], avail_h: f64) -> usize {
    count_fitting_lines_with_compat(lines, avail_h, false, LineSpacingRule::Auto)
}

pub(super) fn count_fitting_lines_with_compat(
    lines: &[LineBox],
    avail_h: f64,
    suppress_bottom_spacing: bool,
    line_spacing_rule: LineSpacingRule,
) -> usize {
    let mut sum = 0.0_f64;
    let mut count = 0usize;
    for l in lines {
        let lh = l.rect.height();
        if sum + lh <= avail_h + 0.5 {
            sum += lh;
            count += 1;
            continue;
        }
        if suppress_bottom_spacing && line_spacing_rule == LineSpacingRule::Exact {
            let content_h = ((l.baseline_y_pt - l.rect.y0) + l.descent_pt).clamp(1.0, lh);
            if sum + content_h <= avail_h + 0.5 {
                count += 1;
            }
        }
        break;
    }
    count
}

pub(crate) fn translate_line_box(line: &mut LineBox, dx: f64, dy: f64) {
    shift_line_contents_xy(line, dx, dy, true);
}

pub(crate) fn should_collapse_contextual(a: &BuiltParagraphLines, b: &BuiltParagraphLines) -> bool {
    if !a.para_style.contextual_spacing() || !b.para_style.contextual_spacing() {
        return false;
    }
    match (&a.style_id, &b.style_id) {
        (Some(sa), Some(sb)) => sa.eq_ignore_ascii_case(sb),
        _ => false,
    }
}

pub(super) fn compute_inter_paragraph_gap_for_page(
    ap: &ActiveColumnPage,
    curr: &BuiltParagraphLines,
    at_col_top: bool,
    fixed_spacing: bool,
    compat: &CompatibilityProfile,
) -> (f64, f64, bool) {
    if at_col_top {
        // Microsoft Word preserves `space_before` on the very first paragraph of page 1
        // across all compatibility modes (`compat=12`, `compat=15`, and omitted settings).
        let keep_doc_start = !ap.is_virtual
            && ap.page_index == 0
            && ap.cur_col_idx == 0
            && ap.committed_bands.is_empty();
        let keep_after_break = ap.after_explicit_page_break
            && matches!(compat.mode_class(), CompatibilityModeClass::Legacy)
            && !compat.applies(CompatibilityRule::SuppressSpaceBeforeAfterPageBreak);
        if keep_doc_start || keep_after_break {
            let curr_before = curr
                .para_style
                .space_before_pt
                .clamp(0.0, MAX_PARAGRAPH_SPACING_PT);
            return (curr_before, curr_before, false);
        }
    }
    compute_inter_paragraph_gap(
        ap.last_para_in_col.as_deref(),
        curr,
        at_col_top,
        fixed_spacing,
    )
}

pub(crate) fn compute_inter_paragraph_gap(
    prev: Option<&BuiltParagraphLines>,
    curr: &BuiltParagraphLines,
    at_col_top: bool,
    fixed_spacing: bool,
) -> (f64, f64, bool) {
    if at_col_top {
        return (0.0, 0.0, false);
    }
    let curr_before = curr
        .para_style
        .space_before_pt
        .clamp(0.0, MAX_PARAGRAPH_SPACING_PT);
    let Some(prev_p) = prev else {
        if curr.run_in_from_prev_x.is_some() {
            return (0.0, 0.0, false);
        }
        return (curr_before, curr_before, false);
    };
    if prev_p.para_style.has_spec_vanish_mark() || curr.run_in_from_prev_x.is_some() {
        return (0.0, 0.0, false);
    }
    if should_collapse_contextual(prev_p, curr) {
        return (0.0, 0.0, true);
    }
    let prev_after = prev_p
        .para_style
        .space_after_pt
        .clamp(0.0, MAX_PARAGRAPH_SPACING_PT);
    let gap = if fixed_spacing {
        prev_after + curr_before
    } else {
        prev_after.max(curr_before)
    };
    (gap, curr_before, false)
}

pub(super) fn line_has_column_break(line: &LineBox) -> bool {
    line.spacers
        .iter()
        .any(|s| s.kind == InlineSpacerKind::ColumnBreak)
}

pub(super) fn find_explicit_break_split(slice: &[LineBox]) -> Option<(usize, bool)> {
    for (idx, line) in slice.iter().enumerate() {
        if line.ended_by_page_break {
            return Some((idx + 1, true));
        }
        if line_has_column_break(line) {
            return Some((idx + 1, false));
        }
    }
    None
}

pub(crate) fn para_ends_with_explicit_break(p: &BuiltParagraphLines) -> bool {
    p.only_page_break
        || p.lines
            .last()
            .is_some_and(|l| l.ended_by_page_break || line_has_column_break(l))
}

pub(crate) fn next_para_continues_border_group(
    curr: &BuiltParagraphLines,
    next: Option<&BuiltParagraphLines>,
) -> bool {
    !para_ends_with_explicit_break(curr)
        && next
            .is_some_and(|np| !np.para_style.page_break_before() && border_group_matches(curr, np))
}

pub(crate) fn para_top_border_pad_pt(p: &BuiltParagraphLines, suppress_top: bool) -> f64 {
    if suppress_top {
        return 0.0;
    }
    p.para_style
        .borders
        .as_deref()
        .and_then(|b| b.top.as_ref())
        .map_or(0.0, |e| e.space_pt + e.width_pt)
}

pub(crate) fn para_bottom_border_pad_pt(p: &BuiltParagraphLines, suppress_bottom: bool) -> f64 {
    if suppress_bottom {
        return 0.0;
    }
    p.para_style
        .borders
        .as_deref()
        .and_then(|b| b.bottom.as_ref())
        .map_or(0.0, |e| e.space_pt + e.width_pt)
}

pub(super) fn frag_suppress_top(
    ap: &ActiveColumnPage,
    p: &BuiltParagraphLines,
    is_first_frag: bool,
) -> (bool, bool) {
    if !is_first_frag {
        return (true, false);
    }
    if let Some(pr) = ap.last_para_in_col.as_deref() {
        let same = border_group_matches(pr, p);
        (same, same)
    } else if let Some(pr) = ap.continued_border_para.as_deref() {
        (border_group_matches(pr, p), false)
    } else {
        (false, false)
    }
}

pub(crate) fn build_paragraph_decorations(
    prev: Option<&BuiltParagraphLines>,
    curr: &BuiltParagraphLines,
    content_rect: Rect,
    prev_block_opt: Option<&mut BlockBox>,
) -> (Vec<BorderBox>, Vec<ShadingBox>, Rect) {
    let prev_same_group = prev.is_some_and(|pr| border_group_matches(pr, curr));
    build_paragraph_decorations_with_suppression(
        prev,
        curr,
        content_rect,
        prev_block_opt,
        ParagraphBorderSuppression {
            suppress_top: prev_same_group,
            suppress_bottom: false,
            allow_between: prev_same_group,
            ..ParagraphBorderSuppression::default()
        },
    )
}

pub(super) fn effective_lr_para_borders(
    b: &crate::cascade::ResolvedParagraphBorders,
    suppression: ParagraphBorderSuppression,
) -> (&Option<ResolvedBorderEdge>, &Option<ResolvedBorderEdge>) {
    if suppression.swap_borders_facing_pages && !suppression.is_even_page {
        (&b.right, &b.left)
    } else {
        (&b.left, &b.right)
    }
}

pub(crate) fn build_paragraph_decorations_with_suppression(
    prev: Option<&BuiltParagraphLines>,
    curr: &BuiltParagraphLines,
    content_rect: Rect,
    prev_block_opt: Option<&mut BlockBox>,
    suppression: ParagraphBorderSuppression,
) -> (Vec<BorderBox>, Vec<ShadingBox>, Rect) {
    let mut borders = Vec::new();
    let mut shadings = Vec::new();

    let prev_same_group = prev.is_some_and(|pr| border_group_matches(pr, curr));
    let collapse_ctx = !suppression.suppress_contextual_collapse
        && prev.is_some_and(|pr| should_collapse_contextual(pr, curr));

    if let (Some(_), Some(BlockBox::Paragraph(prev_arc))) = (prev, prev_block_opt)
        && (collapse_ctx || prev_same_group)
    {
        let prev_mut = Arc::make_mut(prev_arc);
        if collapse_ctx {
            prev_mut.space_after_collapsed_pt = 0.0;
            prev_mut.contextual_spacing_applied = true;
        }
        if prev_same_group {
            let prev_bottom = prev_mut.content_rect.y1;
            let mut borders_vec: Vec<BorderBox> = prev_mut
                .borders
                .iter()
                .filter(|edge| edge.edge != BorderEdgeKind::Bottom)
                .cloned()
                .collect();
            for edge in &mut borders_vec {
                if matches!(
                    edge.edge,
                    BorderEdgeKind::Left | BorderEdgeKind::Right | BorderEdgeKind::Bar
                ) {
                    edge.rect.y1 = prev_bottom;
                }
            }
            prev_mut.borders = Arc::from(borders_vec);
            prev_mut.rect.y1 = prev_bottom;
            let mut shd_vec: Vec<ShadingBox> = prev_mut.shadings.to_vec();
            let mut shd_changed = false;
            for sh in &mut shd_vec {
                if sh.kind == ShadingKind::Paragraph && (sh.rect.y1 - prev_bottom).abs() > 1e-6 {
                    sh.rect.y1 = prev_bottom;
                    shd_changed = true;
                }
            }
            if shd_changed {
                prev_mut.shadings = Arc::from(shd_vec);
            }
        }
    }

    let eff_style = effective_para_style_for_page(&curr.para_style, suppression.is_even_page);
    let (left_ind, right_ind) = if eff_style.bidi() {
        (eff_style.indent_right_pt, eff_style.indent_left_pt)
    } else {
        (eff_style.indent_left_pt, eff_style.indent_right_pt)
    };
    let x0 = content_rect.x0 + left_ind;
    let x1 = (content_rect.x1 - right_ind).max(x0 + 4.0);
    let y0 = content_rect.y0;
    let y1 = content_rect.y1;
    let mut outer = content_rect;
    let mut shd_rect = Rect::new(x0, y0, x1, y1);

    if let Some(b) = curr.para_style.borders.as_deref() {
        let (eff_left_b, eff_right_b) = effective_lr_para_borders(b, suppression);
        let draw_top = !suppression.suppress_top && b.top.as_ref().is_some_and(is_visible_border);
        let draw_bottom =
            !suppression.suppress_bottom && b.bottom.as_ref().is_some_and(is_visible_border);
        let pad_l = eff_left_b.as_ref().map_or(0.0, |e| e.space_pt + e.width_pt);
        let pad_r = eff_right_b
            .as_ref()
            .map_or(0.0, |e| e.space_pt + e.width_pt);
        let pad_t = if !suppression.suppress_top {
            b.top.as_ref().map_or(0.0, |e| e.space_pt + e.width_pt)
        } else {
            0.0
        };
        let pad_b = if !suppression.suppress_bottom {
            b.bottom.as_ref().map_or(0.0, |e| e.space_pt + e.width_pt)
        } else {
            0.0
        };
        outer = Rect::new(
            (content_rect.x0 - pad_l).min(x0 - pad_l),
            content_rect.y0 - pad_t,
            (content_rect.x1 + pad_r).max(x1 + pad_r),
            content_rect.y1 + pad_b,
        );

        let bx0 = x0
            - eff_left_b
                .as_ref()
                .filter(|e| is_visible_border(e))
                .map_or(0.0, |e| e.space_pt);
        let bx1 = x1
            + eff_right_b
                .as_ref()
                .filter(|e| is_visible_border(e))
                .map_or(0.0, |e| e.space_pt);
        let sy0 = if draw_top {
            b.top.as_ref().map_or(y0, |e| y0 - e.space_pt)
        } else {
            y0
        };
        let sy1 = if draw_bottom {
            b.bottom.as_ref().map_or(y1, |e| y1 + e.space_pt)
        } else {
            y1
        };
        shd_rect = Rect::new(bx0, sy0, bx1, sy1);

        if draw_top && let Some(ref top) = b.top {
            let by = y0 - top.space_pt;
            borders.push(make_border_box(
                BorderEdgeKind::Top,
                top,
                Rect::new(bx0, by - top.width_pt, bx1, by),
            ));
        }
        if suppression.allow_between
            && let Some(ref btw) = b.between
            && is_visible_border(btw)
        {
            borders.push(make_border_box(
                BorderEdgeKind::Between,
                btw,
                Rect::new(bx0, y0 - btw.width_pt * 0.5, bx1, y0 + btw.width_pt * 0.5),
            ));
        }
        if draw_bottom && let Some(ref bot) = b.bottom {
            let by = y1 + bot.space_pt;
            borders.push(make_border_box(
                BorderEdgeKind::Bottom,
                bot,
                Rect::new(bx0, by, bx1, by + bot.width_pt),
            ));
        }
        if let Some(ref left) = *eff_left_b
            && is_visible_border(left)
        {
            borders.push(make_border_box(
                BorderEdgeKind::Left,
                left,
                Rect::new(bx0 - left.width_pt, sy0, bx0, sy1),
            ));
        }
        if let Some(ref right) = *eff_right_b
            && is_visible_border(right)
        {
            borders.push(make_border_box(
                BorderEdgeKind::Right,
                right,
                Rect::new(bx1, sy0, bx1 + right.width_pt, sy1),
            ));
        }
        if let Some(ref bar) = b.bar
            && is_visible_border(bar)
        {
            borders.push(make_border_box(
                BorderEdgeKind::Bar,
                bar,
                Rect::new(bx0, sy0, bx0 + bar.width_pt, sy1),
            ));
        }
    }

    if let Some(shd_color) = curr.para_style.shading_color {
        shadings.push(ShadingBox {
            rect: shd_rect,
            color: shd_color,
            kind: ShadingKind::Paragraph,
            pattern: curr.para_style.shading_pattern,
        });
    }

    (borders, shadings, outer)
}
