use super::{
    ActiveColumnPage, Arc, BlockBox, BuiltParagraphLines, CompatibilityProfile, Cow,
    FieldSettlementState, LayoutError, LineBox, LineBuildCtx, MAX_LAYOUT_PAGES,
    OpenMarginResolution, PageMarginOracle, PaginationCursor, ParaSecEndBehavior, ParagraphBox,
    Rect, SectionSpec, active_page, active_page_mut, advance_fragment_page_break,
    break_atoms_into_lines, compute_inter_paragraph_gap_for_page,
    emit_empty_or_single_para_on_current_col, format_number_or_picture,
    format_page_number_with_chapter, line_has_column_break, paginate_drop_cap_paragraph,
    place_paragraph_across_pages, record_settled_para_metadata, shift_line_contents_xy,
    should_collapse_contextual,
};

pub(crate) fn initial_vertical_x_for_mode(
    spec: &SectionSpec,
    col_idx: usize,
    stacks_rl: bool,
) -> f64 {
    let col = spec.columns.get(col_idx);
    let col_x0 = spec.margin_left_pt + col.map_or(0.0, |c| c.x_offset_pt);
    let col_w = col.map_or(spec.width_pt, |c| c.width_pt);
    if stacks_rl { col_x0 + col_w } else { col_x0 }
}

pub(crate) fn initial_vertical_col_x(spec: &SectionSpec, col_idx: usize) -> f64 {
    initial_vertical_x_for_mode(spec, col_idx, spec.text_direction.stacks_right_to_left())
}

pub(super) fn vertical_col_avail_width(
    ap: &ActiveColumnPage,
    col_x0: f64,
    col_w: f64,
    stacks_rl: bool,
) -> f64 {
    if stacks_rl {
        (ap.cursor_v_x - col_x0).max(0.0)
    } else {
        (col_x0 + col_w - ap.cursor_v_x).max(0.0)
    }
}

pub(super) fn fit_vertical_line_count(
    slice: &[LineBox],
    avail_w: f64,
    allow_overflow_one: bool,
) -> usize {
    let mut used = 0.0_f64;
    let mut count = 0usize;
    for line in slice {
        let lw = line.rect.width().max(1.0);
        if count > 0 && used + lw > avail_w + 0.5 {
            break;
        }
        if count == 0 && lw > avail_w + 0.5 && !allow_overflow_one {
            return 0;
        }
        used += lw;
        count += 1;
        if line.ended_by_page_break {
            break;
        }
    }
    count
}

pub(super) fn stack_vertical_frag_lines(
    slice: &[LineBox],
    start_x: f64,
    line_y_shift: f64,
    stacks_rl: bool,
) -> (Vec<LineBox>, Rect, f64) {
    let mut cur_x = start_x;
    let mut frag_lines = Vec::with_capacity(slice.len());
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for src in slice {
        let lw = src.rect.width().max(1.0);
        let line_x0 = if stacks_rl { cur_x - lw } else { cur_x };
        let mut shifted = src.clone();
        shift_line_contents_xy(&mut shifted, line_x0, line_y_shift, false);
        min_y = min_y.min(shifted.rect.y0);
        max_y = max_y.max(shifted.rect.y1);
        frag_lines.push(shifted);
        cur_x = if stacks_rl { cur_x - lw } else { cur_x + lw };
    }
    let y0 = if min_y.is_finite() {
        min_y
    } else {
        line_y_shift
    };
    let y1 = if max_y.is_finite() {
        max_y.max(y0)
    } else {
        line_y_shift
    };
    let rect = Rect::new(start_x.min(cur_x), y0, start_x.max(cur_x), y1);
    (frag_lines, rect, cur_x)
}

pub(super) fn vertical_line_band_span(line: &LineBox, btt: bool, lines_col_len: f64) -> f64 {
    if btt {
        (lines_col_len - line.rect.y0).max(0.0)
    } else {
        line.rect.y1.max(0.0)
    }
}

pub(super) fn rebreak_vertical_lines_to_height(
    p: &BuiltParagraphLines,
    target_h: f64,
    orcl: PageMarginOracle<'_>,
) -> Result<Vec<LineBox>, LayoutError> {
    let paragraph_composer = orcl
        .read
        .options
        .paragraph_composer
        .unwrap_or_else(|| orcl.read.compat.paragraph_composer());
    let line_ctx = LineBuildCtx {
        part_id: &p.part_id,
        paragraph_id: p.paragraph_id,
        para_style: &p.para_style,
        marker: p.reflow.marker_resolved.as_ref(),
        col_width: target_h,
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
    break_atoms_into_lines(&line_ctx, &p.reflow.atoms)
}

pub(super) fn place_vertical_empty_paragraph(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: &mut PaginationCursor<'_>,
    p: &Arc<BuiltParagraphLines>,
    settlement: &mut FieldSettlementState,
) -> Result<(), LayoutError> {
    let default_compat = CompatibilityProfile::default();
    let compat = cursor.oracle.map_or(&default_compat, |o| o.read.compat);
    let stacks_rl = p.vertical_mode.stacks_right_to_left();
    let empty_w = p.empty_line_height_pt.max(1.0);
    if !cursor.virtual_unbounded {
        let needs_advance = {
            let ap = active_page(pages)?;
            let at_top = at_column_top(Some(ap));
            let col_idx = ap.cur_col_idx;
            let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[col_idx].x_offset_pt;
            let col_w = ap.spec.columns[col_idx].width_pt;
            if !at_top && (!ap.last_flow_vertical || ap.last_vert_stacks_rl != stacks_rl) {
                let top_y = if ap.last_flow_vertical {
                    ap.v_band_bottom_pt
                } else {
                    ap.cursor_y
                };
                let rem_h = (ap.col_bottom_pt() - top_y).max(0.0);
                rem_h < empty_w.max(18.0)
            } else {
                let avail = vertical_col_avail_width(ap, col_x0, col_w, stacks_rl);
                !at_top && avail < empty_w
            }
        };
        if needs_advance {
            advance_column_or_page_with_oracle(
                pages,
                cursor.sec_spec,
                cursor.sec_idx,
                cursor.sec_page_idx,
                cursor.page_num_counter,
                cursor.oracle,
            )?;
        }
    }
    let ap = active_page_mut(pages)?;
    let starts_new_v_band =
        at_column_top(Some(ap)) || !ap.last_flow_vertical || ap.last_vert_stacks_rl != stacks_rl;
    if !at_column_top(Some(ap)) && !ap.last_flow_vertical {
        let extra_after = ap
            .last_para_in_col
            .as_deref()
            .map_or(0.0, |prev_p| prev_p.para_style.space_after_pt);
        ap.cursor_y = (ap.cursor_y + extra_after).min(ap.col_bottom_pt());
    }
    ap.sync_for_vertical_flow(stacks_rl);
    let treat_as_top = starts_new_v_band;
    let (gap, sb_col, ctx_applied) =
        compute_inter_paragraph_gap_for_page(ap, p, treat_as_top, cursor.fixed_spacing, compat);
    let col_idx = ap.cur_col_idx;
    let y0 = ap.v_band_top_pt;
    let y1 = if cursor.virtual_unbounded {
        y0 + p.inline_budget_pt
    } else {
        ap.col_bottom_pt().max(y0 + 12.0)
    };
    let (x0, x1, next_v_x) = if stacks_rl {
        let xr = ap.cursor_v_x - gap;
        (xr - empty_w, xr, xr - empty_w)
    } else {
        let xl = ap.cursor_v_x + gap;
        (xl, xl + empty_w, xl + empty_w)
    };
    let rect = Rect::new(x0, y0, x1, y1);
    let caret_y = if p.vertical_mode.flows_bottom_to_top() {
        y1 - p.empty_caret_x_rel
    } else {
        y0 + p.empty_caret_x_rel
    };
    ap.col_blocks[col_idx].push(BlockBox::Paragraph(Arc::new(ParagraphBox {
        part_id: p.part_id.clone(),
        paragraph_id: p.paragraph_id,
        style_id: p.style_id.clone(),
        rect,
        content_rect: rect,
        utf16_len: p.utf16_len,
        is_rtl: p.is_rtl,
        empty_line_height_pt: empty_w,
        empty_baseline_y_pt: caret_y,
        empty_caret_x_pt: x0 + 0.5 * empty_w,
        lines: Arc::from(Vec::new()),
        borders: Arc::from(Vec::new()),
        shadings: Arc::from(Vec::new()),
        proof_spans: Arc::from(Vec::new()),
        proof_squiggles: Arc::from(Vec::new()),
        space_before_collapsed_pt: sb_col,
        space_after_collapsed_pt: p.para_style.space_after_pt,
        contextual_spacing_applied: ctx_applied,
        keep_next: p.para_style.keep_next(),
        keep_lines: p.para_style.keep_lines(),
        page_break_before: p.para_style.page_break_before(),
        redacted: p.para_style.redacted(),
        vertical_mode: p.vertical_mode,
        sdt_controls: Arc::from(Vec::new()),
    })));
    ap.cursor_v_x = next_v_x;
    ap.v_band_bottom_pt = ap.v_band_bottom_pt.max(y1);
    ap.cursor_y = ap.cursor_y.max(ap.v_band_bottom_pt);
    ap.last_para_in_col = Some(Arc::clone(p));
    ap.continued_border_para = None;
    ap.after_explicit_page_break = false;
    record_settled_para_metadata(pages.last(), p, cursor.collect_tc, settlement);
    Ok(())
}

pub(super) fn place_vertical_paragraph_across_pages(
    pages: &mut Vec<ActiveColumnPage>,
    mut cursor: PaginationCursor<'_>,
    p: &Arc<BuiltParagraphLines>,
    next_para: Option<&BuiltParagraphLines>,
    settlement: &mut FieldSettlementState,
) -> Result<(), LayoutError> {
    if !cursor.virtual_unbounded && p.para_style.page_break_before() && !at_column_top(pages.last())
    {
        *cursor.page_num_counter += 1;
        *cursor.sec_page_idx += 1;
        start_new_page_with_oracle(
            pages,
            cursor.sec_spec,
            cursor.sec_idx,
            *cursor.sec_page_idx,
            *cursor.page_num_counter,
            false,
            cursor.oracle,
        )?;
    }
    if p.lines.is_empty() {
        return place_vertical_empty_paragraph(pages, &mut cursor, p, settlement);
    }

    let default_compat = CompatibilityProfile::default();
    let compat = cursor.oracle.map_or(&default_compat, |o| o.read.compat);
    let stacks_rl = p.vertical_mode.stacks_right_to_left();
    let btt = p.vertical_mode.flows_bottom_to_top();
    let mut active_lines = Cow::Borrowed(p.lines.as_slice());
    let mut lines_col_len = p.inline_budget_pt;
    let mut rebroken_here = false;
    let mut line_start = 0usize;
    let mut recorded_start = false;

    while line_start < active_lines.len() {
        let is_first_frag = line_start == 0;
        let (gap, sb_col, ctx_applied, avail_w, is_top, start_x, col_y0, band_avail_h) = {
            let ap = active_page_mut(pages)?;
            let at_top = at_column_top(Some(ap));
            let starts_new_v_band =
                at_top || !ap.last_flow_vertical || ap.last_vert_stacks_rl != stacks_rl;
            if !at_top && !ap.last_flow_vertical {
                let extra_after = ap
                    .last_para_in_col
                    .as_deref()
                    .map_or(0.0, |prev_p| prev_p.para_style.space_after_pt);
                ap.cursor_y = (ap.cursor_y + extra_after).min(ap.col_bottom_pt());
            }
            ap.sync_for_vertical_flow(stacks_rl);
            let col_idx = ap.cur_col_idx;
            let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[col_idx].x_offset_pt;
            let col_w = ap.spec.columns[col_idx].width_pt;
            let treat_as_top = starts_new_v_band;
            let (g, sb, ca) = if is_first_frag {
                compute_inter_paragraph_gap_for_page(
                    ap,
                    p,
                    treat_as_top,
                    cursor.fixed_spacing,
                    compat,
                )
            } else {
                (0.0, 0.0, false)
            };
            let raw_avail = vertical_col_avail_width(ap, col_x0, col_w, stacks_rl);
            let eff_avail = (raw_avail - g).max(0.0);
            let sx = if stacks_rl {
                ap.cursor_v_x - g
            } else {
                ap.cursor_v_x + g
            };
            let rem_h = (ap.col_bottom_pt() - ap.v_band_top_pt).max(0.0);
            (
                g,
                sb,
                ca,
                eff_avail,
                treat_as_top,
                sx,
                ap.v_band_top_pt,
                rem_h,
            )
        };
        let _ = gap;
        let needs_band_rebreak = p.para_style.alignment != crate::cascade::ParagraphAlignment::Left
            || active_lines
                .iter()
                .any(|l| vertical_line_band_span(l, btt, lines_col_len) > band_avail_h + 0.5);
        if !cursor.virtual_unbounded
            && line_start == 0
            && !rebroken_here
            && band_avail_h < lines_col_len - 0.5
            && !p.reflow.atoms.is_empty()
            && band_avail_h >= p.empty_line_height_pt.max(12.0)
            && needs_band_rebreak
            && let Some(orcl) = cursor.oracle
        {
            let rebroken = rebreak_vertical_lines_to_height(p, band_avail_h, orcl)?;
            if !rebroken.is_empty() {
                active_lines = Cow::Owned(rebroken);
                lines_col_len = band_avail_h;
                rebroken_here = true;
            }
        }
        let rem_slice = &active_lines[line_start..];
        let allow_one = is_top || cursor.virtual_unbounded;
        let take = fit_vertical_line_count(rem_slice, avail_w, allow_one);
        if take == 0 {
            advance_fragment_page_break(pages, &mut cursor, false)?;
            rebroken_here = false;
            continue;
        }
        let slice = &rem_slice[..take];
        let slice_h = slice
            .iter()
            .map(|l| vertical_line_band_span(l, btt, lines_col_len))
            .fold(0.0_f64, f64::max);
        if !cursor.virtual_unbounded
            && let Some(ap) = pages.last()
            && ap.v_band_top_pt > ap.col_top_pt() + 0.5
            && slice_h > band_avail_h + 0.5
        {
            advance_fragment_page_break(pages, &mut cursor, false)?;
            if line_start == 0 && rebroken_here {
                active_lines = Cow::Borrowed(p.lines.as_slice());
                lines_col_len = p.inline_budget_pt;
            }
            rebroken_here = false;
            continue;
        }
        let line_y_shift = if p.vertical_mode.flows_bottom_to_top() && !cursor.virtual_unbounded {
            (col_y0 + band_avail_h) - lines_col_len
        } else {
            col_y0
        };
        let (frag_lines, content_rect, next_v_x) =
            stack_vertical_frag_lines(slice, start_x, line_y_shift, stacks_rl);
        let ended_explicit_page = slice.last().is_some_and(|l| l.ended_by_page_break);
        let total_lines = active_lines.len();
        let is_final_frag = line_start + take == total_lines;
        let space_after_col =
            if is_final_frag && !next_para.is_some_and(|np| should_collapse_contextual(p, np)) {
                p.para_style.space_after_pt
            } else {
                0.0
            };
        let ap = active_page_mut(pages)?;
        let col_idx = ap.cur_col_idx;
        ap.col_blocks[col_idx].push(BlockBox::Paragraph(Arc::new(ParagraphBox {
            part_id: p.part_id.clone(),
            paragraph_id: p.paragraph_id,
            style_id: p.style_id.clone(),
            rect: content_rect,
            content_rect,
            utf16_len: p.utf16_len,
            is_rtl: p.is_rtl,
            empty_line_height_pt: p.empty_line_height_pt,
            empty_baseline_y_pt: if p.vertical_mode.flows_bottom_to_top() {
                content_rect.y1 - p.empty_caret_x_rel
            } else {
                col_y0 + p.empty_caret_x_rel
            },
            empty_caret_x_pt: content_rect.x0 + 0.5 * p.empty_line_height_pt,
            lines: Arc::from(frag_lines),
            borders: Arc::from(Vec::new()),
            shadings: Arc::from(Vec::new()),
            proof_spans: Arc::from(Vec::new()),
            proof_squiggles: Arc::from(Vec::new()),
            space_before_collapsed_pt: if is_first_frag { sb_col } else { 0.0 },
            space_after_collapsed_pt: space_after_col,
            contextual_spacing_applied: ctx_applied,
            keep_next: p.para_style.keep_next(),
            keep_lines: p.para_style.keep_lines(),
            page_break_before: p.para_style.page_break_before(),
            redacted: p.para_style.redacted(),
            vertical_mode: p.vertical_mode,
            sdt_controls: Arc::from(Vec::new()),
        })));
        ap.cursor_v_x = next_v_x;
        ap.v_band_bottom_pt = ap.v_band_bottom_pt.max(content_rect.y1);
        ap.cursor_y = ap.cursor_y.max(ap.v_band_bottom_pt);
        ap.last_para_in_col = Some(Arc::clone(p));
        ap.continued_border_para = None;
        ap.after_explicit_page_break = false;
        if !recorded_start {
            recorded_start = true;
            record_settled_para_metadata(pages.last(), p, cursor.collect_tc, settlement);
        }
        line_start += take;
        if (line_start < total_lines || ended_explicit_page) && !cursor.virtual_unbounded {
            advance_fragment_page_break(pages, &mut cursor, ended_explicit_page)?;
        }
    }
    Ok(())
}

pub(super) fn paginate_paragraph_item(
    pages_in_prog: &mut Vec<ActiveColumnPage>,
    mut cursor: PaginationCursor<'_>,
    p: &Arc<BuiltParagraphLines>,
    next_para_opt: Option<&BuiltParagraphLines>,
    pg_brk_next: bool,
    end_behavior: ParaSecEndBehavior,
    settlement: &mut FieldSettlementState,
) -> Result<(), LayoutError> {
    if let Some(dc) = p.para_style.drop_cap.as_deref() {
        return paginate_drop_cap_paragraph(
            pages_in_prog,
            cursor,
            p,
            next_para_opt,
            settlement,
            dc,
        );
    }
    let pair_start_loc = pages_in_prog
        .last()
        .map(|ap| (ap.page_index, ap.cur_col_idx));
    let pending_clear_y = if pages_in_prog
        .last()
        .is_some_and(|ap| ap.drop_cap_pair_active)
    {
        pages_in_prog.last().and_then(|ap| ap.drop_cap_min_clear_y)
    } else {
        if let Some(ap) = pages_in_prog.last_mut()
            && let Some(clear_y) = ap.drop_cap_min_clear_y.take()
        {
            ap.cursor_y = ap.cursor_y.max(clear_y);
        }
        None
    };

    let sec_spec = cursor.sec_spec;
    let cur_sec_idx = cursor.sec_idx;
    if !cursor.virtual_unbounded
        && p.para_style.page_break_before()
        && !at_column_top(pages_in_prog.last())
    {
        *cursor.page_num_counter += 1;
        *cursor.sec_page_idx += 1;
        start_new_page_with_oracle(
            pages_in_prog,
            sec_spec,
            cur_sec_idx,
            *cursor.sec_page_idx,
            *cursor.page_num_counter,
            false,
            cursor.oracle,
        )?;
    }

    if !cursor.virtual_unbounded && p.only_page_break {
        let default_compat = CompatibilityProfile::default();
        let compat = cursor.oracle.map_or(&default_compat, |o| o.read.compat);
        if end_behavior.suppress_trailing_page_break {
            emit_empty_or_single_para_on_current_col(
                pages_in_prog.last_mut(),
                p,
                cursor.fixed_spacing,
                compat,
            );
            record_settled_para_metadata(pages_in_prog.last(), p, cursor.collect_tc, settlement);
            return Ok(());
        }
        if !pg_brk_next {
            emit_empty_or_single_para_on_current_col(
                pages_in_prog.last_mut(),
                p,
                cursor.fixed_spacing,
                compat,
            );
        }
        *cursor.page_num_counter += 1;
        *cursor.sec_page_idx += 1;
        start_new_page_with_oracle(
            pages_in_prog,
            sec_spec,
            cur_sec_idx,
            *cursor.sec_page_idx,
            *cursor.page_num_counter,
            false,
            cursor.oracle,
        )?;
        if let Some(ap) = pages_in_prog.last_mut() {
            ap.after_explicit_page_break = true;
        }
        if pg_brk_next {
            emit_empty_or_single_para_on_current_col(
                pages_in_prog.last_mut(),
                p,
                cursor.fixed_spacing,
                compat,
            );
        }
        record_settled_para_metadata(pages_in_prog.last(), p, cursor.collect_tc, settlement);
        return Ok(());
    }

    place_paragraph_across_pages(
        pages_in_prog,
        PaginationCursor {
            sec_spec,
            sec_idx: cur_sec_idx,
            sec_page_idx: cursor.sec_page_idx,
            page_num_counter: cursor.page_num_counter,
            fixed_spacing: cursor.fixed_spacing,
            collect_tc: cursor.collect_tc,
            oracle: cursor.oracle,
            virtual_unbounded: cursor.virtual_unbounded,
        },
        p,
        next_para_opt,
        end_behavior.absorb_empty_sec_term_overflow,
        settlement,
    )?;

    if let Some(ap) = pages_in_prog.last_mut() {
        ap.drop_cap_pair_active = false;
        if let Some(clear_y) = pending_clear_y
            && Some((ap.page_index, ap.cur_col_idx)) == pair_start_loc
        {
            ap.cursor_y = ap.cursor_y.max(clear_y);
            ap.drop_cap_min_clear_y = None;
        }
    }

    if !cursor.virtual_unbounded {
        if !end_behavior.suppress_trailing_page_break
            && p.lines.last().is_some_and(|l| l.ended_by_page_break)
        {
            *cursor.page_num_counter += 1;
            *cursor.sec_page_idx += 1;
            start_new_page_with_oracle(
                pages_in_prog,
                sec_spec,
                cur_sec_idx,
                *cursor.sec_page_idx,
                *cursor.page_num_counter,
                false,
                cursor.oracle,
            )?;
            if let Some(ap) = pages_in_prog.last_mut() {
                ap.after_explicit_page_break = true;
            }
        } else if p.lines.last().is_some_and(line_has_column_break) {
            advance_column_or_page_cursor(pages_in_prog, &mut cursor)?;
        }
    }
    Ok(())
}

pub(crate) fn start_new_page_with_oracle(
    pages: &mut Vec<ActiveColumnPage>,
    spec: &SectionSpec,
    section_index: usize,
    section_page_index: usize,
    display_page_number: u32,
    is_blank_filler: bool,
    oracle: Option<PageMarginOracle<'_>>,
) -> Result<(), LayoutError> {
    if pages.len() >= MAX_LAYOUT_PAGES {
        return Err(LayoutError::ResourceLimitExceeded(format!(
            "document exceeded {MAX_LAYOUT_PAGES} pages"
        )));
    }
    let page_index = pages.len();
    let (formatted, _) = if let Some(orcl) = oracle {
        format_page_number_with_chapter(
            display_page_number,
            spec,
            page_index,
            orcl.prev_settlement,
            &orcl.read.style_meta.aliases,
        )
    } else {
        (
            format_number_or_picture(display_page_number, spec.pg_num_fmt, None),
            None,
        )
    };
    let formatted = Arc::from(formatted);
    let mut eff_spec = spec.clone();
    let num_cols = spec.columns.len().max(1);
    let res = if let Some(orcl) = oracle {
        orcl.resolve_open_margins(
            spec,
            section_index,
            page_index,
            section_page_index,
            display_page_number,
            is_blank_filler,
        )?
    } else {
        let t = spec.margin_top_pt;
        let b = (spec.height_pt - spec.margin_bottom_pt).max(t + 18.0);
        OpenMarginResolution {
            margin_left_pt: spec.margin_left_pt,
            margin_right_pt: spec.margin_right_pt,
            effective_top_pt: t,
            effective_bottom_pt: b,
            body_bottom_pt: b,
            col_bottom_limits: vec![b; num_cols],
            wrap_obstacles: Vec::new(),
        }
    };
    eff_spec.margin_left_pt = res.margin_left_pt;
    eff_spec.margin_right_pt = res.margin_right_pt;
    eff_spec.margin_top_pt = res.effective_top_pt;
    eff_spec.margin_bottom_pt = (eff_spec.height_pt - res.body_bottom_pt).max(0.0);

    let col_blocks = vec![Vec::new(); num_cols];
    let cursor_v_x = initial_vertical_col_x(&eff_spec, 0);
    let last_vert_stacks_rl = eff_spec.text_direction.stacks_right_to_left();
    pages.push(ActiveColumnPage {
        page_index,
        display_page_number,
        formatted_page_number: formatted,
        section_index,
        active_band_section_index: section_index,
        col_section_indices: vec![section_index; num_cols],
        section_page_index,
        spec: eff_spec,
        raw_spec: spec.clone(),
        band_top_pt: res.effective_top_pt,
        raw_eff_top_pt: res.effective_top_pt,
        raw_eff_bottom_pt: res.effective_bottom_pt,
        col_bottom_limits: res.col_bottom_limits,
        is_blank_filler,
        is_virtual: false,
        cur_col_idx: 0,
        cursor_y: res.effective_top_pt,
        cursor_v_x,
        v_band_top_pt: res.effective_top_pt,
        v_band_bottom_pt: res.effective_top_pt,
        last_flow_vertical: false,
        last_vert_stacks_rl,
        col_blocks,
        committed_bands: Vec::new(),
        last_para_in_col: None,
        continued_border_para: None,
        footnotes: Vec::new(),
        endnotes: Vec::new(),
        note_separators: Vec::new(),
        note_separator_blocks: Vec::new(),
        floating_anchors: Vec::new(),
        wrap_obstacles: res.wrap_obstacles,
        receives_fn_overflow_from_prev: false,
        drop_cap_min_clear_y: None,
        drop_cap_pair_active: false,
        after_explicit_page_break: false,
    });
    Ok(())
}

pub(crate) fn advance_column_or_page_with_oracle(
    pages: &mut Vec<ActiveColumnPage>,
    spec: &SectionSpec,
    section_index: usize,
    section_page_idx: &mut usize,
    page_num_counter: &mut u32,
    oracle: Option<PageMarginOracle<'_>>,
) -> Result<(), LayoutError> {
    let carried_border_para = pages.last().and_then(|ap| {
        ap.last_para_in_col.clone().or_else(|| {
            ap.col_blocks
                .get(ap.cur_col_idx)
                .is_some_and(Vec::is_empty)
                .then(|| ap.continued_border_para.clone())
                .flatten()
        })
    });
    if let Some(cur) = pages.last_mut()
        && cur.cur_col_idx + 1 < cur.spec.columns.len()
    {
        cur.cur_col_idx += 1;
        cur.cursor_y = cur.band_top_pt;
        cur.cursor_v_x = initial_vertical_col_x(&cur.spec, cur.cur_col_idx);
        cur.v_band_top_pt = cur.band_top_pt;
        cur.v_band_bottom_pt = cur.band_top_pt;
        cur.last_flow_vertical = false;
        cur.last_vert_stacks_rl = cur.spec.text_direction.stacks_right_to_left();
        cur.last_para_in_col = None;
        cur.continued_border_para = carried_border_para;
        cur.drop_cap_min_clear_y = None;
        cur.drop_cap_pair_active = false;
        cur.after_explicit_page_break = false;
        cur.active_band_section_index = section_index;
        for col_sec in cur.col_section_indices.iter_mut().skip(cur.cur_col_idx) {
            *col_sec = section_index;
        }
        return Ok(());
    }
    *page_num_counter += 1;
    *section_page_idx += 1;
    start_new_page_with_oracle(
        pages,
        spec,
        section_index,
        *section_page_idx,
        *page_num_counter,
        false,
        oracle,
    )?;
    if let Some(new_ap) = pages.last_mut() {
        new_ap.continued_border_para = carried_border_para;
    }
    Ok(())
}

pub(crate) fn advance_column_or_page_cursor(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: &mut PaginationCursor<'_>,
) -> Result<(), LayoutError> {
    advance_column_or_page_with_oracle(
        pages,
        cursor.sec_spec,
        cursor.sec_idx,
        cursor.sec_page_idx,
        cursor.page_num_counter,
        cursor.oracle,
    )
}

pub(crate) fn at_column_top(page: Option<&ActiveColumnPage>) -> bool {
    let Some(p) = page else {
        return true;
    };
    p.col_blocks.get(p.cur_col_idx).is_none_or(Vec::is_empty)
}
