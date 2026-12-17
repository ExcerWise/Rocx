use super::{
    AcrossPageBoundary, AcrossPageFragPlan, AcrossPageLoopState, AcrossPageOutcome,
    ActiveColumnPage, AnchorCheckpoint, Arc, BTreeSet, BlockBox, BuiltParagraphLines,
    CompatibilityProfile, CompatibilityRule, Cow, FieldSettlementState, HyphenationAcrossPageRule,
    LayoutError, LineBox, LineBuildCtx, PageMarginOracle, PaginationCursor, ParagraphBox,
    ParagraphFragEmitParams, PositionedRun, Rect, ResolvedParagraphStyle, SdtControlBox,
    WholeFragCheck, WrapReflowStep, advance_fragment_page_break, apply_across_page_hyphen_rule,
    at_column_or_drop_cap_pair_top, break_atoms_greedy_from, break_atoms_into_lines,
    build_shifted_frag_lines, compute_empty_caret_x_rel, compute_inter_paragraph_gap,
    compute_inter_paragraph_gap_for_page, count_fitting_lines_with_compat,
    emit_paragraph_fragment_box, find_explicit_break_split, frag_suppress_top,
    has_active_wrap_overlap, next_para_continues_border_group, next_para_min_keep_height,
    para_bottom_border_pad_pt, para_top_border_pad_pt, place_empty_paragraph_across_pages,
    place_paragraph_with_wrap_reflow, place_vertical_paragraph_across_pages,
    resolve_p_anchors_with_checkpoint, resolve_paragraph_floating_anchors, rollback_page_anchors,
    shift_line_contents_xy, slice_atoms_for_line_tail, top_line_collapse_delta,
};

pub(super) fn emit_empty_or_single_para_on_current_col(
    page: Option<&mut ActiveColumnPage>,
    p: &Arc<BuiltParagraphLines>,
    fixed_spacing: bool,
    compat: &CompatibilityProfile,
) {
    let Some(ap) = page else {
        return;
    };
    let col_idx = ap.cur_col_idx;
    let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[col_idx].x_offset_pt;
    let col_w = ap.spec.columns[col_idx].width_pt;
    let is_even = ap.display_page_number.is_multiple_of(2);
    let eff_style = effective_para_style_for_page(&p.para_style, is_even);
    let eff_caret_x_rel = if p.para_style.mirror_indents() && is_even {
        let grid_pitch = ap
            .spec
            .char_grid_spec()
            .char_pitch_pt(p.reflow.default_ea_font_size_pt);
        compute_empty_caret_x_rel(&eff_style, col_w, grid_pitch)
    } else {
        p.empty_caret_x_rel
    };
    let (gap, _, _) = compute_inter_paragraph_gap_for_page(
        ap,
        p,
        at_column_or_drop_cap_pair_top(Some(ap)),
        fixed_spacing,
        compat,
    );
    if !p.floating_anchors.is_empty() {
        resolve_paragraph_floating_anchors(ap, p, gap, compat);
    }
    let y0 = ap.cursor_y + gap;
    let h = p.empty_line_height_pt;
    let rect = Rect::new(col_x0, y0, col_x0 + col_w, y0 + h);
    let sdt_controls = resolve_sdt_controls_for_fragment(
        &p.sdt_controls,
        &[],
        rect,
        col_x0 + eff_caret_x_rel,
        y0 + p.empty_baseline_y_pt,
        p.empty_line_height_pt,
    );
    ap.col_blocks[col_idx].push(BlockBox::Paragraph(Arc::new(ParagraphBox {
        part_id: p.part_id.clone(),
        paragraph_id: p.paragraph_id,
        style_id: p.style_id.clone(),
        rect,
        content_rect: rect,
        utf16_len: p.utf16_len,
        is_rtl: p.is_rtl,
        empty_line_height_pt: p.empty_line_height_pt,
        empty_baseline_y_pt: y0 + p.empty_baseline_y_pt,
        empty_caret_x_pt: col_x0 + eff_caret_x_rel,
        lines: Arc::from(Vec::new()),
        borders: Arc::from(Vec::new()),
        shadings: Arc::from(Vec::new()),
        proof_spans: Arc::from(Vec::new()),
        proof_squiggles: Arc::from(Vec::new()),
        space_before_collapsed_pt: gap,
        space_after_collapsed_pt: p.para_style.space_after_pt,
        contextual_spacing_applied: false,
        keep_next: p.para_style.keep_next(),
        keep_lines: p.para_style.keep_lines(),
        page_break_before: p.para_style.page_break_before(),
        vertical_mode: p.vertical_mode,
        sdt_controls,
    })));
    ap.cursor_y = y0 + h;
    ap.last_para_in_col = Some(Arc::clone(p));
    ap.continued_border_para = None;
    ap.after_explicit_page_break = false;
}

pub(super) fn union_opt_rect(acc: Option<Rect>, next: Rect) -> Option<Rect> {
    Some(match acc {
        Some(prev) => Rect::new(
            prev.x0.min(next.x0),
            prev.y0.min(next.y0),
            prev.x1.max(next.x1),
            prev.y1.max(next.y1),
        ),
        None => next,
    })
}

pub(super) fn accumulate_run_sdt_rect(
    run: &PositionedRun,
    line_y0: f64,
    line_y1: f64,
    start_u16: u32,
    end_u16: u32,
    mut bounds: Option<Rect>,
) -> Option<Rect> {
    let run_end = run.utf16_start.saturating_add(run.utf16_len);
    if run.utf16_len == 0 || run_end <= start_u16 || run.utf16_start >= end_u16 {
        return bounds;
    }
    let mut matched_glyph = false;
    for g in run.glyphs.iter() {
        let g_end = g.cluster_utf16.saturating_add(u32::from(g.utf16_len));
        let overlaps = if g.utf16_len > 0 {
            g.cluster_utf16 < end_u16 && g_end > start_u16
        } else {
            g.cluster_utf16 >= start_u16 && g.cluster_utf16 < end_u16
        };
        if overlaps {
            matched_glyph = true;
            bounds = union_opt_rect(
                bounds,
                Rect::new(
                    f64::from(g.x_pt),
                    line_y0,
                    f64::from(g.x_pt + g.advance_pt),
                    line_y1,
                ),
            );
        }
    }
    if !matched_glyph {
        bounds = union_opt_rect(
            bounds,
            Rect::new(run.x_pt, line_y0, run.x_pt + run.width_pt, line_y1),
        );
    }
    bounds
}

pub(super) fn resolve_non_empty_inline_sdt_rect(
    lines: &[LineBox],
    start_u16: u32,
    end_u16: u32,
) -> Option<Rect> {
    let mut bounds: Option<Rect> = None;
    for line in lines {
        for run in line.runs.iter() {
            bounds = accumulate_run_sdt_rect(
                run,
                line.rect.y0,
                line.rect.y1,
                start_u16,
                end_u16,
                bounds,
            );
        }
        for spacer in line.spacers.iter() {
            let sp_end = spacer.utf16_start.saturating_add(spacer.utf16_len);
            if spacer.utf16_len > 0 && spacer.utf16_start < end_u16 && sp_end > start_u16 {
                bounds = union_opt_rect(
                    bounds,
                    Rect::new(
                        spacer.x_pt,
                        spacer.y_pt,
                        spacer.x_pt + spacer.width_pt,
                        spacer.y_pt + spacer.height_pt,
                    ),
                );
            }
        }
    }
    bounds.map(|r| Rect::new(r.x0, r.y0, r.x1.max(r.x0 + 8.0), r.y1.max(r.y0 + 10.0)))
}

pub(super) fn resolve_empty_inline_sdt_rect(
    lines: &[LineBox],
    start_u16: u32,
    content_rect: Rect,
    empty_caret_x_pt: f64,
    empty_baseline_y_pt: f64,
    empty_line_height_pt: f64,
) -> Option<Rect> {
    if lines.is_empty() {
        let h = empty_line_height_pt.max(12.0);
        let x0 = empty_caret_x_pt;
        let x1 = if content_rect.x1 > x0 + 18.0 {
            (x0 + 72.0).min(content_rect.x1)
        } else {
            x0 + 24.0
        };
        return Some(Rect::new(
            x0,
            empty_baseline_y_pt - h,
            x1,
            empty_baseline_y_pt,
        ));
    }
    let line = lines
        .iter()
        .find(|l| l.utf16_start <= start_u16 && start_u16 <= l.utf16_end)?;
    let mut caret_x = line.rect.x0.max(content_rect.x0);
    'outer: for run in line.runs.iter() {
        for g in run.glyphs.iter() {
            if g.cluster_utf16 == start_u16 {
                caret_x = f64::from(g.x_pt);
                break 'outer;
            }
            if g.cluster_utf16.saturating_add(u32::from(g.utf16_len)) == start_u16 {
                caret_x = f64::from(g.x_pt + g.advance_pt);
            }
        }
    }
    let x1 = if content_rect.x1 > caret_x + 18.0 {
        (caret_x + 72.0).min(content_rect.x1)
    } else {
        caret_x + 24.0
    };
    Some(Rect::new(
        caret_x,
        line.rect.y0,
        x1,
        line.rect.y1.max(line.rect.y0 + 12.0),
    ))
}

pub(crate) fn resolve_sdt_controls_for_fragment(
    controls: &[SdtControlBox],
    lines: &[LineBox],
    content_rect: Rect,
    empty_caret_x_pt: f64,
    empty_baseline_y_pt: f64,
    empty_line_height_pt: f64,
) -> Arc<[SdtControlBox]> {
    if controls.is_empty() {
        return Arc::from([]);
    }
    let mut resolved = Vec::with_capacity(controls.len());
    for ctl in controls {
        let rect = match ctl.utf16_range {
            None => {
                if content_rect.width() > 4.0 && content_rect.height() > 4.0 {
                    Some(content_rect)
                } else {
                    let h = empty_line_height_pt.max(12.0);
                    Some(Rect::new(
                        empty_caret_x_pt,
                        empty_baseline_y_pt - h,
                        content_rect.x1.max(empty_caret_x_pt + 24.0),
                        empty_baseline_y_pt,
                    ))
                }
            }
            Some((s, e)) if s < e => resolve_non_empty_inline_sdt_rect(lines, s, e),
            Some((s, _)) => resolve_empty_inline_sdt_rect(
                lines,
                s,
                content_rect,
                empty_caret_x_pt,
                empty_baseline_y_pt,
                empty_line_height_pt,
            ),
        };
        if let Some(r) = rect {
            let mut copy = ctl.clone();
            copy.rect = r;
            resolved.push(copy);
        }
    }
    Arc::from(resolved)
}

pub(super) fn active_page(pages: &[ActiveColumnPage]) -> Result<&ActiveColumnPage, LayoutError> {
    pages.last().ok_or_else(|| {
        LayoutError::InvalidDefinition("layout pagination missing active page".to_owned())
    })
}

pub(super) fn active_page_mut(
    pages: &mut [ActiveColumnPage],
) -> Result<&mut ActiveColumnPage, LayoutError> {
    pages.last_mut().ok_or_else(|| {
        LayoutError::InvalidDefinition("layout pagination missing active page".to_owned())
    })
}

pub(crate) fn effective_para_style_for_page<'a>(
    para_style: &'a ResolvedParagraphStyle,
    is_even_page: bool,
) -> Cow<'a, ResolvedParagraphStyle> {
    if is_even_page
        && para_style.mirror_indents()
        && (para_style.indent_left_pt - para_style.indent_right_pt).abs() > 1e-6
    {
        let mut mirrored = para_style.clone();
        std::mem::swap(&mut mirrored.indent_left_pt, &mut mirrored.indent_right_pt);
        Cow::Owned(mirrored)
    } else {
        Cow::Borrowed(para_style)
    }
}

pub(super) fn shift_tail_lines_for_mirror(
    lines: &mut [LineBox],
    para_style: &ResolvedParagraphStyle,
    to_mirrored: bool,
) {
    let raw_dx = if para_style.bidi() {
        para_style.indent_left_pt - para_style.indent_right_pt
    } else {
        para_style.indent_right_pt - para_style.indent_left_pt
    };
    let dx = if to_mirrored { raw_dx } else { -raw_dx };
    if dx.abs() <= 1e-6 {
        return;
    }
    for line in lines {
        shift_line_contents_xy(line, dx, 0.0, true);
    }
}

pub(super) fn maybe_sync_mirror_indents_for_page(
    ap: &ActiveColumnPage,
    p: &BuiltParagraphLines,
    oracle: Option<PageMarginOracle<'_>>,
    st: &mut AcrossPageLoopState<'_>,
) -> Result<(), LayoutError> {
    if !p.para_style.mirror_indents()
        || (p.para_style.indent_left_pt - p.para_style.indent_right_pt).abs() <= 1e-6
    {
        return Ok(());
    }
    let need_mirror = ap.display_page_number.is_multiple_of(2);
    if need_mirror == st.cur_lines_mirrored {
        return Ok(());
    }
    let col_w = ap.spec.columns[ap.cur_col_idx].width_pt;
    if !p.reflow.atoms.is_empty()
        && let Some(orcl) = oracle
    {
        let eff_style = effective_para_style_for_page(&p.para_style, need_mirror);
        let paragraph_composer = orcl
            .read
            .options
            .paragraph_composer
            .unwrap_or_else(|| orcl.read.compat.paragraph_composer());
        let line_ctx = LineBuildCtx {
            part_id: &p.part_id,
            paragraph_id: p.paragraph_id,
            para_style: eff_style.as_ref(),
            marker: p.reflow.marker_resolved.as_ref(),
            col_width: col_w,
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
            paragraph_composer,
            hyphenation: orcl.read.hyphenation,
            hyphenators: orcl.read.hyphenators,
        };
        let rebuilt = if st.line_start == 0 {
            if st.suppressed_boundary_lines.is_empty() {
                Some(break_atoms_into_lines(&line_ctx, &p.reflow.atoms)?)
            } else {
                let (lines, _) = break_atoms_greedy_from(
                    &line_ctx,
                    &p.reflow.atoms,
                    0,
                    &st.suppressed_boundary_lines,
                )?;
                Some(lines)
            }
        } else {
            let boundary_u16 = st.cur_lines[st.line_start].utf16_start;
            slice_atoms_for_line_tail(
                &p.reflow.atoms,
                &st.cur_lines[..st.line_start],
                boundary_u16,
            )
            .map(|tail_atoms| {
                let (tail_lines, _) = break_atoms_greedy_from(
                    &line_ctx,
                    &tail_atoms,
                    st.line_start,
                    &st.suppressed_boundary_lines,
                )?;
                let mut combined = Vec::with_capacity(st.line_start + tail_lines.len());
                combined.extend_from_slice(&st.cur_lines[..st.line_start]);
                combined.extend(tail_lines);
                Ok::<Vec<LineBox>, LayoutError>(combined)
            })
            .transpose()?
        };
        if let Some(updated) = rebuilt {
            st.total_lines = updated.len();
            st.cur_lines = Cow::Owned(updated);
            st.cur_lines_mirrored = need_mirror;
            return Ok(());
        }
    }
    let mut owned = st.cur_lines.as_ref().to_vec();
    shift_tail_lines_for_mirror(&mut owned[st.line_start..], &p.para_style, need_mirror);
    st.cur_lines = Cow::Owned(owned);
    st.cur_lines_mirrored = need_mirror;
    Ok(())
}

pub(super) fn run_across_page_step(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: &mut PaginationCursor<'_>,
    p: &Arc<BuiltParagraphLines>,
    next_para: Option<&BuiltParagraphLines>,
    settlement: &mut FieldSettlementState,
    st: &mut AcrossPageLoopState<'_>,
) -> Result<bool, LayoutError> {
    let is_first_frag = st.line_start == 0;
    if is_first_frag && !cursor.virtual_unbounded {
        match prepare_first_frag_and_maybe_reflow(
            pages,
            cursor,
            p,
            next_para,
            settlement,
            st.compat,
            &mut st.first_anchors_ck,
        )? {
            Some(WrapReflowStep::Done) => return Ok(true),
            Some(WrapReflowStep::RetryAfterMoveFirstFrag) => return Ok(false),
            None => {}
        }
    }

    maybe_sync_mirror_indents_for_page(active_page(pages)?, p, cursor.oracle, st)?;

    let plan = compute_across_page_frag_plan(
        active_page(pages)?,
        p,
        next_para,
        &st.cur_lines[st.line_start..],
        is_first_frag,
        cursor,
    );
    if plan.move_whole_to_next {
        if is_first_frag && let Some(ck) = st.first_anchors_ck.take() {
            rollback_page_anchors(active_page_mut(pages)?, ck);
        }
        advance_fragment_page_break(pages, cursor, false)?;
        return Ok(false);
    }
    st.first_anchors_ck = None;

    let mut take = plan.take;
    if !cursor.virtual_unbounded
        && plan.frag_break_kind.is_none()
        && st.line_start + take < st.total_lines
        && st.cur_lines[st.line_start + take - 1].ended_with_hyphen
        && let Some(orcl) = cursor.oracle
    {
        match apply_across_page_hyphen_rule(
            st.across_page_rule,
            p,
            &mut st.cur_lines,
            &mut st.suppressed_boundary_lines,
            AcrossPageBoundary {
                boundary_idx: st.line_start + take - 1,
                take,
                is_top: plan.is_top,
                col_w: plan.col_w,
            },
            orcl,
        )? {
            AcrossPageOutcome::Keep => {}
            AcrossPageOutcome::UpdatedLines { new_total } => st.total_lines = new_total,
            AcrossPageOutcome::DecrementTake => take -= 1,
            AcrossPageOutcome::AdvanceToNext => {
                advance_fragment_page_break(pages, cursor, false)?;
                return Ok(false);
            }
        }
    }

    let (frag_lines, content_rect, _) = build_shifted_frag_lines(
        active_page(pages)?,
        &st.cur_lines[st.line_start..st.line_start + take],
        plan.frag_y0,
        plan.col_w,
        plan.is_top,
        &p.para_style,
        st.compat,
    );
    let is_final_frag = st.line_start + take == st.total_lines;
    let swap_borders_facing_pages = st.compat.applies(CompatibilityRule::SwapBordersFacingPages);
    emit_paragraph_fragment_box(
        pages,
        ParagraphFragEmitParams {
            p,
            next_para,
            content_rect,
            is_first_frag,
            is_final_frag,
            space_before_col: plan.space_before_col,
            ctx_applied: plan.ctx_applied,
            collect_tc: cursor.collect_tc,
            swap_borders_facing_pages,
            frag_lines,
        },
        &mut st.recorded_start,
        settlement,
    )?;

    st.line_start += take;
    if st.line_start < st.total_lines && !cursor.virtual_unbounded {
        advance_fragment_page_break(pages, cursor, matches!(plan.frag_break_kind, Some(true)))?;
    }
    Ok(false)
}

pub(super) fn place_paragraph_across_pages(
    pages: &mut Vec<ActiveColumnPage>,
    mut cursor: PaginationCursor<'_>,
    p: &Arc<BuiltParagraphLines>,
    next_para: Option<&BuiltParagraphLines>,
    absorb_empty_sec_term_overflow: bool,
    settlement: &mut FieldSettlementState,
) -> Result<(), LayoutError> {
    if p.vertical_mode.is_vertical_flow() {
        return place_vertical_paragraph_across_pages(pages, cursor, p, next_para, settlement);
    }
    if let Some(ap) = pages.last_mut() {
        ap.sync_for_horizontal_flow();
    }
    let default_compat = CompatibilityProfile::default();
    let compat = cursor.oracle.map_or(&default_compat, |o| o.read.compat);

    if p.lines.is_empty() {
        return place_empty_paragraph_across_pages(
            pages,
            cursor,
            p,
            next_para,
            absorb_empty_sec_term_overflow,
            settlement,
            compat,
        );
    }

    let across_page_rule = cursor.oracle.map_or(HyphenationAcrossPageRule::Allow, |o| {
        o.read.hyphenation.across_page_rule
    });
    let mut st = AcrossPageLoopState {
        cur_lines: Cow::Borrowed(&p.lines),
        cur_lines_mirrored: false,
        suppressed_boundary_lines: BTreeSet::new(),
        across_page_rule,
        compat,
        line_start: 0,
        total_lines: p.lines.len(),
        recorded_start: false,
        first_anchors_ck: None,
    };

    while st.line_start < st.total_lines {
        if run_across_page_step(pages, &mut cursor, p, next_para, settlement, &mut st)? {
            return Ok(());
        }
    }

    Ok(())
}

pub(super) fn prepare_first_frag_and_maybe_reflow(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: &mut PaginationCursor<'_>,
    p: &Arc<BuiltParagraphLines>,
    next_para: Option<&BuiltParagraphLines>,
    settlement: &mut FieldSettlementState,
    compat: &CompatibilityProfile,
    first_anchors_ck: &mut Option<AnchorCheckpoint>,
) -> Result<Option<WrapReflowStep>, LayoutError> {
    if !p.floating_anchors.is_empty() && first_anchors_ck.is_none() {
        let fixed_spacing = cursor.fixed_spacing;
        let ap = active_page_mut(pages)?;
        let is_top = at_column_or_drop_cap_pair_top(Some(ap));
        let gap =
            compute_inter_paragraph_gap(ap.last_para_in_col.as_deref(), p, is_top, fixed_spacing).0;
        *first_anchors_ck = Some(resolve_p_anchors_with_checkpoint(ap, p, gap, compat));
    }
    if p.reflow.atoms.is_empty() {
        return Ok(None);
    }
    let Some(orcl) = cursor.oracle else {
        return Ok(None);
    };
    let should_reflow = {
        let ap = active_page(pages)?;
        let col_idx = ap.cur_col_idx;
        let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[col_idx].x_offset_pt;
        let col_w = ap.spec.columns[col_idx].width_pt;
        let is_top = at_column_or_drop_cap_pair_top(Some(ap));
        let gap = compute_inter_paragraph_gap(
            ap.last_para_in_col.as_deref(),
            p,
            is_top,
            cursor.fixed_spacing,
        )
        .0;
        has_active_wrap_overlap(col_x0, col_w, ap.cursor_y + gap, &ap.wrap_obstacles)
    };
    if !should_reflow {
        return Ok(None);
    }
    let step = place_paragraph_with_wrap_reflow(
        pages,
        PaginationCursor {
            sec_spec: cursor.sec_spec,
            sec_idx: cursor.sec_idx,
            sec_page_idx: &mut *cursor.sec_page_idx,
            page_num_counter: &mut *cursor.page_num_counter,
            fixed_spacing: cursor.fixed_spacing,
            collect_tc: cursor.collect_tc,
            oracle: Some(orcl),
            virtual_unbounded: cursor.virtual_unbounded,
        },
        p,
        next_para,
        settlement,
        orcl,
        first_anchors_ck.take(),
    )?;
    Ok(Some(step))
}

pub(super) fn should_move_whole_frag(chk: WholeFragCheck<'_>) -> bool {
    if chk.is_top {
        return false;
    }
    let remaining = chk.rem_lines.len();
    let widow_blocks_split = chk.p.para_style.widow_control()
        && chk.explicit_break_before_end.is_none()
        && ((remaining >= 2 && chk.fitting < 2) || (remaining == 3 && chk.fitting == 2));
    if chk.fitting == 0
        || (chk.p.para_style.keep_lines() && chk.fitting < remaining)
        || widow_blocks_split
    {
        return true;
    }
    if !(chk.p.para_style.keep_next() && chk.fitting == remaining) {
        return false;
    }
    let Some(np) = chk.next_para else {
        return false;
    };
    let full_rem_h: f64 = chk.rem_lines.iter().map(|l| l.rect.height()).sum();
    let next_first_h = next_para_min_keep_height(np);
    let next_gap = compute_inter_paragraph_gap(Some(chk.p), np, false, chk.fixed_spacing).0;
    full_rem_h + next_gap + next_first_h > chk.avail_h + 0.5
}

pub(super) fn compute_frag_take_count(
    p: &BuiltParagraphLines,
    fitting: usize,
    remaining: usize,
    explicit_break_before_end: Option<(usize, bool)>,
) -> (usize, Option<bool>) {
    let (mut take, frag_break_kind) = match explicit_break_before_end {
        Some((brk_len, is_page_brk)) if brk_len < remaining => (brk_len, Some(is_page_brk)),
        _ => (fitting.max(1).min(remaining), None),
    };
    if frag_break_kind.is_none()
        && p.para_style.widow_control()
        && take < remaining
        && remaining - take == 1
        && take >= 2
    {
        take -= 1;
    }
    (take, frag_break_kind)
}

pub(super) fn compute_across_page_frag_plan(
    ap: &ActiveColumnPage,
    p: &BuiltParagraphLines,
    next_para: Option<&BuiltParagraphLines>,
    rem_lines: &[LineBox],
    is_first_frag: bool,
    cursor: &PaginationCursor<'_>,
) -> AcrossPageFragPlan {
    let col_w = ap.spec.columns[ap.cur_col_idx].width_pt;
    let is_top = at_column_or_drop_cap_pair_top(Some(ap));
    let default_compat = CompatibilityProfile::default();
    let compat = cursor.oracle.map_or(&default_compat, |o| o.read.compat);
    let (gap, space_before_col, ctx_applied) = if is_first_frag {
        compute_inter_paragraph_gap_for_page(ap, p, is_top, cursor.fixed_spacing, compat)
    } else {
        (0.0, 0.0, false)
    };
    let (suppress_top, _) = frag_suppress_top(ap, p, is_first_frag);
    let pad_t = para_top_border_pad_pt(p, suppress_top);
    let mut frag_y0 = ap.cursor_y + gap + pad_t;
    if is_first_frag
        && p.run_in_from_prev_x.is_some()
        && let Some(prev_p) = ap.last_para_in_col.as_deref()
        && let (Some(prev_last), Some(curr_first)) = (prev_p.lines.last(), rem_lines.first())
        && curr_first.rect.x0 >= prev_last.rect.x1 - 0.5
    {
        frag_y0 = (ap.cursor_y - prev_last.rect.height()
            + (prev_last.ascent_pt - curr_first.ascent_pt))
            .max(ap.band_top_pt);
    }
    let avail_h = (ap.col_bottom_pt() - frag_y0).max(0.0);
    let remaining = rem_lines.len();
    let suppress_bottom_at_end = next_para_continues_border_group(p, next_para);
    let final_pad_b = para_bottom_border_pad_pt(p, suppress_bottom_at_end);
    let (fitting, explicit_break_before_end) = if cursor.virtual_unbounded {
        (remaining, None)
    } else {
        let top_collapse_delta = if is_top && !rem_lines.is_empty() {
            top_line_collapse_delta(&rem_lines[0], &p.para_style, compat)
        } else {
            0.0
        };
        let mut fit = count_fitting_lines_with_compat(
            rem_lines,
            avail_h + top_collapse_delta,
            compat.applies(CompatibilityRule::SuppressBottomSpacing),
            p.para_style.line_spacing.rule,
        );
        if fit == remaining && final_pad_b > 0.0 {
            let total_rem_h: f64 = rem_lines.iter().map(|l| l.rect.height()).sum();
            if total_rem_h - top_collapse_delta + final_pad_b > avail_h + 0.5 {
                fit = fit.saturating_sub(1);
            }
        }
        let brk = find_explicit_break_split(&rem_lines[..fit.max(1).min(remaining)]);
        (fit, brk)
    };
    let move_whole_to_next = !cursor.virtual_unbounded
        && should_move_whole_frag(WholeFragCheck {
            p,
            next_para,
            rem_lines,
            avail_h,
            fitting,
            is_top,
            fixed_spacing: cursor.fixed_spacing,
            explicit_break_before_end,
        });
    let (take, frag_break_kind) =
        compute_frag_take_count(p, fitting, remaining, explicit_break_before_end);
    AcrossPageFragPlan {
        col_w,
        is_top,
        frag_y0,
        space_before_col,
        ctx_applied,
        move_whole_to_next,
        take,
        frag_break_kind,
    }
}
