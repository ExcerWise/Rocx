use super::{
    ActiveColumnPage, Arc, BandPackCtx, BandSliceItem, BlockBox, BuiltParagraphLines,
    CommittedColumnBand, EndnoteTracking, FieldSettlementState, LayoutError,
    MAX_COLUMN_BALANCE_STEPS, PageMarginOracle, PageVerticalAlign, PaginationCursor,
    ParaSecEndBehavior, PendingSectionItem, SectionBreakType, SectionPaginateEnv, SectionSpec,
    advance_column_or_page_with_oracle, collect_endnotes_from_pages,
    format_page_number_with_chapter, initial_vertical_col_x, paginate_frame_pr_group,
    paginate_paragraph_item, paginate_subdocument_item, paginate_table_across_pages,
    place_paragraph_across_pages, start_new_page_with_oracle,
};

pub(super) fn init_continuous_first_spec(
    first_spec: &SectionSpec,
    section_specs: &[SectionSpec],
    is_continuous: bool,
) -> SectionSpec {
    let mut spec = first_spec.clone();
    if is_continuous {
        spec.width_pt = section_specs
            .iter()
            .map(|s| s.width_pt)
            .fold(first_spec.width_pt, f64::max);
    }
    spec
}

pub(super) fn transition_continuous_stream_section(
    pages_in_prog: &mut [ActiveColumnPage],
    sec_spec: &SectionSpec,
    sec_idx: usize,
) {
    let Some(last_ap) = pages_in_prog.last_mut() else {
        return;
    };
    let prev_bottom = band_max_bottom(last_ap);
    last_ap.committed_bands.push(CommittedColumnBand {
        section_index: last_ap.active_band_section_index,
        col_section_indices: std::mem::take(&mut last_ap.col_section_indices),
        spec: last_ap.spec.clone(),
        top_y_pt: last_ap.band_top_pt,
        max_bottom_pt: prev_bottom,
        col_blocks: std::mem::take(&mut last_ap.col_blocks),
    });
    let num_cols = sec_spec.columns.len().max(1);
    last_ap.active_band_section_index = sec_idx;
    last_ap.col_section_indices = vec![sec_idx; num_cols];
    last_ap.spec.columns = sec_spec.columns.clone();
    last_ap.spec.has_column_sep = false;
    last_ap.spec.margin_left_pt = sec_spec.margin_left_pt;
    last_ap.spec.margin_right_pt = sec_spec.margin_right_pt;
    last_ap.spec.text_direction = sec_spec.text_direction;
    last_ap.spec.v_align = PageVerticalAlign::Top;
    last_ap.band_top_pt = prev_bottom;
    last_ap.cursor_y = prev_bottom;
    last_ap.cursor_v_x = initial_vertical_col_x(&last_ap.spec, 0);
    last_ap.v_band_top_pt = prev_bottom;
    last_ap.v_band_bottom_pt = prev_bottom;
    last_ap.last_flow_vertical = false;
    last_ap.last_vert_stacks_rl = last_ap.spec.text_direction.stacks_right_to_left();
    last_ap.cur_col_idx = 0;
    last_ap.col_blocks = vec![Vec::new(); num_cols];
    last_ap.last_para_in_col = None;
    last_ap.continued_border_para = None;
}

pub(super) fn compute_items_word_and_char_counts(items: &[PendingSectionItem]) -> (u64, u64) {
    let mut words = 0u64;
    let mut chars = 0u64;
    for item in items {
        match item {
            PendingSectionItem::Paragraph { para, .. } => {
                let (w, c) = para.body_words_and_chars();
                words = words.saturating_add(w);
                chars = chars.saturating_add(c);
            }
            PendingSectionItem::Table { table, .. } => {
                let (w, c) = table.count_body_words_and_chars();
                words = words.saturating_add(w);
                chars = chars.saturating_add(c);
            }
            PendingSectionItem::SubDocument { .. } => {}
        }
    }
    (words, chars)
}

pub(super) fn partition_items_by_section(
    sec_count: usize,
    items: &[PendingSectionItem],
) -> Vec<std::ops::Range<usize>> {
    let mut ranges = vec![0..0; sec_count];
    let mut cursor = 0usize;
    for (sec_idx, range) in ranges.iter_mut().enumerate().take(sec_count) {
        let start = cursor;
        while cursor < items.len() {
            let item_sec = match &items[cursor] {
                PendingSectionItem::Paragraph { section_index, .. }
                | PendingSectionItem::Table { section_index, .. }
                | PendingSectionItem::SubDocument { section_index, .. } => *section_index,
            };
            if item_sec != sec_idx {
                break;
            }
            cursor += 1;
        }
        *range = start..cursor;
    }
    ranges
}

pub(super) fn band_max_bottom(ap: &ActiveColumnPage) -> f64 {
    ap.col_blocks
        .iter()
        .flat_map(|col| col.iter())
        .map(|b| b.rect().y1)
        .fold(ap.band_top_pt, f64::max)
}

pub(super) fn can_continue_next_column_on_page(
    last_ap: &ActiveColumnPage,
    sec_spec: &SectionSpec,
) -> bool {
    !last_ap.is_blank_filler
        && (sec_spec.width_pt - last_ap.raw_spec.width_pt).abs() <= 1.0
        && (sec_spec.height_pt - last_ap.raw_spec.height_pt).abs() <= 1.0
        && last_ap.spec.columns.len() == sec_spec.columns.len()
        && last_ap
            .spec
            .columns
            .iter()
            .zip(sec_spec.columns.iter())
            .all(|(a, b)| {
                (a.x_offset_pt - b.x_offset_pt).abs() <= 1.0
                    && (a.width_pt - b.width_pt).abs() <= 1.0
            })
}

pub(super) fn transition_section_page(
    pages_in_prog: &mut Vec<ActiveColumnPage>,
    _prev_spec: &SectionSpec,
    sec_spec: &SectionSpec,
    sec_idx: usize,
    sec_page_idx: &mut usize,
    page_num_counter: &mut u32,
    oracle: PageMarginOracle<'_>,
) -> Result<(), LayoutError> {
    match sec_spec.break_type {
        SectionBreakType::Continuous => {
            if let Some(last_ap) = pages_in_prog.last_mut() {
                let prev_bottom = band_max_bottom(last_ap);
                let avail_bottom = last_ap.spec.height_pt - last_ap.spec.margin_bottom_pt;
                let same_sz = (sec_spec.width_pt - last_ap.raw_spec.width_pt).abs() <= 1.0
                    && (sec_spec.height_pt - last_ap.raw_spec.height_pt).abs() <= 1.0;
                if !last_ap.is_blank_filler
                    && last_ap.endnotes.is_empty()
                    && last_ap.footnotes.is_empty()
                    && same_sz
                    && prev_bottom + 18.0 <= avail_bottom
                {
                    last_ap.committed_bands.push(CommittedColumnBand {
                        section_index: last_ap.active_band_section_index,
                        col_section_indices: std::mem::take(&mut last_ap.col_section_indices),
                        spec: last_ap.spec.clone(),
                        top_y_pt: last_ap.band_top_pt,
                        max_bottom_pt: prev_bottom,
                        col_blocks: std::mem::take(&mut last_ap.col_blocks),
                    });
                    let (eff_l, eff_r) = crate::section::effective_page_lr_margins(
                        sec_spec,
                        last_ap.display_page_number,
                    );
                    let num_cols = sec_spec.columns.len().max(1);
                    last_ap.active_band_section_index = sec_idx;
                    last_ap.col_section_indices = vec![sec_idx; num_cols];
                    last_ap.spec.columns = sec_spec.columns.clone();
                    last_ap.spec.has_column_sep = sec_spec.has_column_sep;
                    last_ap.spec.margin_left_pt = eff_l;
                    last_ap.spec.margin_right_pt = eff_r;
                    last_ap.spec.text_direction = sec_spec.text_direction;
                    last_ap.spec.v_align = PageVerticalAlign::Top;
                    last_ap.band_top_pt = prev_bottom;
                    last_ap.cursor_y = prev_bottom;
                    last_ap.cursor_v_x = initial_vertical_col_x(&last_ap.spec, 0);
                    last_ap.v_band_top_pt = prev_bottom;
                    last_ap.v_band_bottom_pt = prev_bottom;
                    last_ap.last_flow_vertical = false;
                    last_ap.last_vert_stacks_rl =
                        last_ap.spec.text_direction.stacks_right_to_left();
                    last_ap.cur_col_idx = 0;
                    last_ap.col_blocks = vec![Vec::new(); num_cols];
                    last_ap.col_bottom_limits = vec![avail_bottom; num_cols];
                    last_ap.last_para_in_col = None;
                    last_ap.continued_border_para = None;
                    return Ok(());
                }
            }
            *page_num_counter = sec_spec.pg_num_start.unwrap_or(*page_num_counter + 1);
            *sec_page_idx = 0;
            start_new_page_with_oracle(
                pages_in_prog,
                sec_spec,
                sec_idx,
                *sec_page_idx,
                *page_num_counter,
                false,
                Some(oracle),
            )
        }
        SectionBreakType::EvenPage | SectionBreakType::OddPage => {
            let want_even = sec_spec.break_type == SectionBreakType::EvenPage;
            let next_physical_even = (pages_in_prog.len() + 1).is_multiple_of(2);
            if next_physical_even != want_even {
                *page_num_counter += 1;
                let filler_sec_idx = sec_idx.saturating_sub(1);
                let filler_sec_page = pages_in_prog
                    .iter()
                    .filter(|p| p.section_index == filler_sec_idx)
                    .count();
                start_new_page_with_oracle(
                    pages_in_prog,
                    sec_spec,
                    filler_sec_idx,
                    filler_sec_page,
                    *page_num_counter,
                    true,
                    Some(oracle),
                )?;
            }
            *page_num_counter = sec_spec.pg_num_start.unwrap_or(*page_num_counter + 1);
            *sec_page_idx = 0;
            start_new_page_with_oracle(
                pages_in_prog,
                sec_spec,
                sec_idx,
                *sec_page_idx,
                *page_num_counter,
                false,
                Some(oracle),
            )
        }
        SectionBreakType::NextColumn => {
            if !pages_in_prog
                .last()
                .is_some_and(|ap| can_continue_next_column_on_page(ap, sec_spec))
            {
                *page_num_counter = sec_spec.pg_num_start.unwrap_or(*page_num_counter + 1);
                *sec_page_idx = 0;
                return start_new_page_with_oracle(
                    pages_in_prog,
                    sec_spec,
                    sec_idx,
                    *sec_page_idx,
                    *page_num_counter,
                    false,
                    Some(oracle),
                );
            }
            let prev_pages = pages_in_prog.len();
            advance_column_or_page_with_oracle(
                pages_in_prog,
                sec_spec,
                sec_idx,
                sec_page_idx,
                page_num_counter,
                Some(oracle),
            )?;
            if pages_in_prog.len() > prev_pages {
                *sec_page_idx = 0;
                if let Some(ap) = pages_in_prog.last_mut() {
                    ap.section_page_index = 0;
                    ap.section_index = sec_idx;
                    ap.active_band_section_index = sec_idx;
                    ap.col_section_indices.fill(sec_idx);
                    if let Some(restart) = sec_spec.pg_num_start {
                        *page_num_counter = restart;
                        ap.display_page_number = restart;
                        ap.formatted_page_number = Arc::from(
                            format_page_number_with_chapter(
                                restart,
                                sec_spec,
                                ap.page_index,
                                oracle.prev_settlement,
                                &oracle.read.style_meta.aliases,
                            )
                            .0,
                        );
                    }
                    refresh_active_page_margins(ap, oracle)?;
                }
            } else if let Some(ap) = pages_in_prog.last_mut() {
                ap.active_band_section_index = sec_idx;
                for col_sec in ap.col_section_indices.iter_mut().skip(ap.cur_col_idx) {
                    *col_sec = sec_idx;
                }
            }
            Ok(())
        }
        SectionBreakType::NextPage => {
            *page_num_counter = sec_spec.pg_num_start.unwrap_or(*page_num_counter + 1);
            *sec_page_idx = 0;
            start_new_page_with_oracle(
                pages_in_prog,
                sec_spec,
                sec_idx,
                *sec_page_idx,
                *page_num_counter,
                false,
                Some(oracle),
            )
        }
    }
}

pub(super) fn refresh_active_page_margins(
    ap: &mut ActiveColumnPage,
    oracle: PageMarginOracle<'_>,
) -> Result<(), LayoutError> {
    let res = oracle.resolve_open_margins(
        &ap.raw_spec,
        ap.section_index,
        ap.page_index,
        ap.section_page_index,
        ap.display_page_number,
        ap.is_blank_filler,
    )?;
    ap.spec.margin_left_pt = res.margin_left_pt;
    ap.spec.margin_right_pt = res.margin_right_pt;
    ap.spec.margin_top_pt = res.effective_top_pt;
    ap.spec.margin_bottom_pt = (ap.spec.height_pt - res.body_bottom_pt).max(0.0);
    ap.col_bottom_limits = res.col_bottom_limits;
    ap.raw_eff_top_pt = res.effective_top_pt;
    ap.raw_eff_bottom_pt = res.effective_bottom_pt;
    if ap.committed_bands.is_empty() {
        ap.band_top_pt = res.effective_top_pt;
        ap.cursor_y = res.effective_top_pt;
        if ap.wrap_obstacles.is_empty() {
            ap.wrap_obstacles = res.wrap_obstacles;
        }
    }
    Ok(())
}

pub(super) fn is_empty_section_terminator(p: &BuiltParagraphLines) -> bool {
    p.reflow.has_section_break
        && p.lines.is_empty()
        && p.floating_anchors.is_empty()
        && p.marker_text.is_none()
        && p.sdt_controls.is_empty()
        && p.para_style.borders.is_none()
        && p.para_style.shading_color.is_none()
        && p.para_style.frame_pr().is_none()
        && !p.para_style.page_break_before()
}

pub(super) fn paginate_section_items(
    pages_in_prog: &mut Vec<ActiveColumnPage>,
    env: SectionPaginateEnv<'_>,
    cursor: PaginationCursor<'_>,
    settlement: &mut FieldSettlementState,
    endnotes: &mut EndnoteTracking,
    mut hooks: Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> Result<bool, LayoutError> {
    let mut idx = 0usize;
    while idx < env.sec_items.len() {
        let global_idx = env.base_global_idx + idx;
        if let PendingSectionItem::Paragraph { para: first_p, .. } = &env.sec_items[idx]
            && first_p.para_style.drop_cap.is_none()
            && let Some(fp) = first_p.para_style.frame_pr()
        {
            let mut group_end = idx + 1;
            while group_end < env.sec_items.len() {
                if let PendingSectionItem::Paragraph { para: np, .. } = &env.sec_items[group_end]
                    && np.para_style.drop_cap.is_none()
                    && !np.para_style.page_break_before()
                    && np.para_style.frame_pr() == Some(fp)
                {
                    group_end += 1;
                } else {
                    break;
                }
            }
            paginate_frame_pr_group(
                pages_in_prog,
                PaginationCursor {
                    sec_spec: cursor.sec_spec,
                    sec_idx: cursor.sec_idx,
                    sec_page_idx: cursor.sec_page_idx,
                    page_num_counter: cursor.page_num_counter,
                    fixed_spacing: cursor.fixed_spacing,
                    collect_tc: cursor.collect_tc,
                    oracle: cursor.oracle,
                    virtual_unbounded: cursor.virtual_unbounded,
                },
                &env.sec_items[idx..group_end],
                fp,
                env.compat,
                settlement,
            )?;
            idx = group_end;
            continue;
        }

        let next_para_opt = env.sec_items.get(idx + 1).and_then(|n| match n {
            PendingSectionItem::Paragraph { para, .. } => Some(para.as_ref()),
            PendingSectionItem::Table { .. } | PendingSectionItem::SubDocument { .. } => None,
        });

        let mut pre_ck = None;
        if let Some(h) = hooks.as_deref_mut() {
            if h.should_check_trailing_splice(global_idx, pages_in_prog) {
                let filled_end = pages_in_prog.len().saturating_sub(1);
                if filled_end > env.start_page_for_sec {
                    collect_endnotes_from_pages(
                        &pages_in_prog[env.start_page_for_sec..filled_end],
                        cursor.sec_idx,
                        env.custom_mark_refs,
                        &mut endnotes.seen,
                        &mut endnotes.pending,
                    );
                }
                if h.try_splice_trailing(
                    global_idx,
                    pages_in_prog,
                    cursor.sec_page_idx,
                    cursor.page_num_counter,
                    endnotes,
                    settlement,
                ) {
                    return Ok(true);
                }
            }
            let ck = crate::incremental::capture_pre_item_checkpoint(
                pages_in_prog,
                endnotes,
                settlement,
                &env.sec_items[idx],
            );
            if h.try_reuse_single_block(
                global_idx,
                &env.sec_items[idx],
                next_para_opt,
                pages_in_prog,
                settlement,
            ) {
                h.record_placed_item(
                    global_idx,
                    &env.sec_items[idx],
                    next_para_opt,
                    pages_in_prog,
                    &ck,
                    settlement,
                );
                idx += 1;
                continue;
            }
            pre_ck = Some(ck);
        }

        match &env.sec_items[idx] {
            PendingSectionItem::Paragraph { para: p, .. } => {
                let next_is_empty_sec_term = idx + 2 == env.sec_items.len()
                    && matches!(
                        &env.sec_items[idx + 1],
                        PendingSectionItem::Paragraph { para: np, .. }
                            if is_empty_section_terminator(np)
                    );
                let end_behavior = ParaSecEndBehavior {
                    suppress_trailing_page_break: env.next_section_starts_new_page
                        && ((idx + 1 == env.sec_items.len() && p.reflow.has_section_break)
                            || next_is_empty_sec_term),
                    absorb_empty_sec_term_overflow: env.next_section_starts_new_page
                        && idx + 1 == env.sec_items.len()
                        && is_empty_section_terminator(p),
                };
                paginate_paragraph_item(
                    pages_in_prog,
                    PaginationCursor {
                        sec_spec: cursor.sec_spec,
                        sec_idx: cursor.sec_idx,
                        sec_page_idx: cursor.sec_page_idx,
                        page_num_counter: cursor.page_num_counter,
                        fixed_spacing: cursor.fixed_spacing,
                        collect_tc: cursor.collect_tc,
                        oracle: cursor.oracle,
                        virtual_unbounded: cursor.virtual_unbounded,
                    },
                    p,
                    next_para_opt,
                    env.pg_brk_next,
                    end_behavior,
                    settlement,
                )?;
            }
            PendingSectionItem::Table { table, .. } => {
                if let Some(ap) = pages_in_prog.last_mut() {
                    ap.drop_cap_pair_active = false;
                    if let Some(clear_y) = ap.drop_cap_min_clear_y.take() {
                        ap.cursor_y = ap.cursor_y.max(clear_y);
                    }
                }
                paginate_table_across_pages(
                    pages_in_prog,
                    PaginationCursor {
                        sec_spec: cursor.sec_spec,
                        sec_idx: cursor.sec_idx,
                        sec_page_idx: cursor.sec_page_idx,
                        page_num_counter: cursor.page_num_counter,
                        fixed_spacing: cursor.fixed_spacing,
                        collect_tc: cursor.collect_tc,
                        oracle: cursor.oracle,
                        virtual_unbounded: cursor.virtual_unbounded,
                    },
                    table,
                    env.compat,
                    settlement,
                )?;
            }
            PendingSectionItem::SubDocument { subdoc, .. } => {
                paginate_subdocument_item(
                    pages_in_prog,
                    PaginationCursor {
                        sec_spec: cursor.sec_spec,
                        sec_idx: cursor.sec_idx,
                        sec_page_idx: cursor.sec_page_idx,
                        page_num_counter: cursor.page_num_counter,
                        fixed_spacing: cursor.fixed_spacing,
                        collect_tc: cursor.collect_tc,
                        oracle: cursor.oracle,
                        virtual_unbounded: cursor.virtual_unbounded,
                    },
                    subdoc,
                    env.compat,
                )?;
            }
        }

        if let (Some(h), Some(ck)) = (hooks.as_deref_mut(), pre_ck.as_ref()) {
            h.record_placed_item(
                global_idx,
                &env.sec_items[idx],
                next_para_opt,
                pages_in_prog,
                ck,
                settlement,
            );
        }
        idx += 1;
    }
    Ok(false)
}

pub(super) fn build_band_slices_from_final_page<'a>(
    ap: &ActiveColumnPage,
    sec_items: &'a [PendingSectionItem],
) -> Option<(Vec<BandSliceItem<'a>>, bool)> {
    let first_blk = ap.col_blocks.iter().find_map(|c| c.first())?;
    let (start_idx, first_line_idx) = match first_blk {
        BlockBox::Paragraph(p0) => {
            let line_off = p0.lines.first().map_or(0, |l| l.line_index);
            let idx = sec_items.iter().position(|it| match it {
                PendingSectionItem::Paragraph { para, .. } => para.paragraph_id == p0.paragraph_id,
                PendingSectionItem::Table { .. } | PendingSectionItem::SubDocument { .. } => false,
            })?;
            (idx, line_off)
        }
        BlockBox::Table(t0) => {
            let idx = sec_items.iter().position(|it| match it {
                PendingSectionItem::Table { table, .. } => table.node_id() == t0.node_id,
                PendingSectionItem::Paragraph { .. } | PendingSectionItem::SubDocument { .. } => {
                    false
                }
            })?;
            (idx, 0)
        }
        BlockBox::SubDocument(s0) => {
            let idx = sec_items.iter().position(|it| match it {
                PendingSectionItem::SubDocument { subdoc, .. } => subdoc.node_id == s0.node_id,
                PendingSectionItem::Paragraph { .. } | PendingSectionItem::Table { .. } => false,
            })?;
            (idx, 0)
        }
    };

    let mut slices = Vec::with_capacity(sec_items.len() - start_idx);
    let mut has_tables = false;
    for (offset, item) in sec_items[start_idx..].iter().enumerate() {
        match item {
            PendingSectionItem::Paragraph { para, .. } => {
                if offset == 0 && first_line_idx > 0 && first_line_idx < para.lines.len() {
                    let mut cloned = para.as_ref().clone();
                    cloned.lines = cloned.lines[first_line_idx..].to_vec();
                    slices.push(BandSliceItem::Paragraph {
                        para: Arc::new(cloned),
                    });
                } else {
                    slices.push(BandSliceItem::Paragraph {
                        para: Arc::clone(para),
                    });
                }
            }
            PendingSectionItem::Table { table, .. } => {
                has_tables = true;
                slices.push(BandSliceItem::Table(table));
            }
            PendingSectionItem::SubDocument { subdoc, .. } => {
                slices.push(BandSliceItem::SubDocument(subdoc));
            }
        }
    }
    Some((slices, has_tables))
}

pub(super) fn try_pack_band_columns(
    slices: &[BandSliceItem<'_>],
    template_ap: &ActiveColumnPage,
    start_col: usize,
    cap_bottom_pt: f64,
    pack_ctx: BandPackCtx<'_>,
) -> Option<Vec<Vec<BlockBox>>> {
    let mut trial = ActiveColumnPage::new_virtual(template_ap.spec.clone());
    trial.spec.margin_top_pt = template_ap.band_top_pt;
    trial.band_top_pt = template_ap.band_top_pt;
    trial.cursor_y = template_ap.band_top_pt;
    trial.cur_col_idx = start_col;
    trial.spec.margin_bottom_pt = (trial.spec.height_pt - cap_bottom_pt).max(0.0);
    trial.col_bottom_limits.fill(cap_bottom_pt);

    let mut pages = vec![trial];
    let mut dummy_sec_page = template_ap.section_page_index;
    let mut dummy_page_num = template_ap.display_page_number;
    let mut dummy_settlement = FieldSettlementState::default();

    for (idx, slice) in slices.iter().enumerate() {
        match slice {
            BandSliceItem::Paragraph { para: p } => {
                let next_p = slices.get(idx + 1).and_then(|n| match n {
                    BandSliceItem::Paragraph { para } => Some(para.as_ref()),
                    BandSliceItem::Table(_) | BandSliceItem::SubDocument(_) => None,
                });
                let cursor = PaginationCursor {
                    sec_spec: &template_ap.raw_spec,
                    sec_idx: template_ap.active_band_section_index,
                    sec_page_idx: &mut dummy_sec_page,
                    page_num_counter: &mut dummy_page_num,
                    fixed_spacing: pack_ctx.fixed_spacing,
                    collect_tc: pack_ctx.collect_tc,
                    oracle: None,
                    virtual_unbounded: false,
                };
                if place_paragraph_across_pages(
                    &mut pages,
                    cursor,
                    p,
                    next_p,
                    false,
                    &mut dummy_settlement,
                )
                .is_err()
                {
                    return None;
                }
            }
            BandSliceItem::Table(tbl) => {
                let cursor = PaginationCursor {
                    sec_spec: &template_ap.raw_spec,
                    sec_idx: template_ap.active_band_section_index,
                    sec_page_idx: &mut dummy_sec_page,
                    page_num_counter: &mut dummy_page_num,
                    fixed_spacing: pack_ctx.fixed_spacing,
                    collect_tc: pack_ctx.collect_tc,
                    oracle: None,
                    virtual_unbounded: false,
                };
                if paginate_table_across_pages(
                    &mut pages,
                    cursor,
                    tbl,
                    pack_ctx.compat,
                    &mut dummy_settlement,
                )
                .is_err()
                {
                    return None;
                }
            }
            BandSliceItem::SubDocument(subdoc) => {
                let cursor = PaginationCursor {
                    sec_spec: &template_ap.raw_spec,
                    sec_idx: template_ap.active_band_section_index,
                    sec_page_idx: &mut dummy_sec_page,
                    page_num_counter: &mut dummy_page_num,
                    fixed_spacing: pack_ctx.fixed_spacing,
                    collect_tc: pack_ctx.collect_tc,
                    oracle: None,
                    virtual_unbounded: false,
                };
                if paginate_subdocument_item(&mut pages, cursor, subdoc, pack_ctx.compat).is_err() {
                    return None;
                }
            }
        }
        if pages.len() > 1 {
            return None;
        }
    }
    pages.into_iter().next().map(|ap| ap.col_blocks)
}

pub(super) fn binary_search_band_cap(
    slices: &[BandSliceItem<'_>],
    ap: &ActiveColumnPage,
    start_col: usize,
    low_init: f64,
    high_init: f64,
    pack_ctx: BandPackCtx<'_>,
) -> Option<(f64, Vec<Vec<BlockBox>>)> {
    let mut low = low_init;
    let mut high = high_init;
    let mut best_blocks = try_pack_band_columns(slices, ap, start_col, high, pack_ctx)?;
    let mut best_cap = high;

    for _ in 0..MAX_COLUMN_BALANCE_STEPS {
        if high - low <= 0.25 {
            break;
        }
        let mid = (low + high) * 0.5;
        if let Some(cols) = try_pack_band_columns(slices, ap, start_col, mid, pack_ctx) {
            best_cap = mid;
            best_blocks = cols;
            high = mid;
        } else {
            low = mid;
        }
    }
    Some((best_cap, best_blocks))
}
