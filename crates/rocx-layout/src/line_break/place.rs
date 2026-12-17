use super::{
    ActiveColumnPage, BENEATH_TEXT_GAP_PT, BTreeSet, CompatibilityRule, FnAreaTarget,
    FnEvictionBounds, FnKeyMapsMut, FnOverflowDrainCtx, FnPackTarget, FnReserveUpdate,
    FootnoteNegotiationState, FootnotePassOutcome, FootnotePos, LayoutError, LayoutPassContext,
    NoteCatalog, NoteRefSite, PageFnSiteInput, PageMarginOracle, ParagraphPageInfo,
    ParsedNoteEntry, PassSideOutputs, PendingNoteFrag, VecDeque, apply_resolved_note_separator,
    apply_warm_or_fresh_key_eviction, band_max_bottom, build_continuation_notice_layout,
    build_note_queue, clear_col_fn_state_for_page, clear_page_span_fn_state,
    clear_single_col_fn_state, clear_warm_page_fn_state, collect_all_body_note_sites,
    derive_note_marks, ensure_overflow_page_budget, first_note_unit_height,
    is_continuous_stream_mode, pack_page_footnotes_and_record_tags,
    place_continuous_stream_footnotes, prune_stale_warm_fn_pages, resolve_note_separator_layout,
    shift_blocks_xy, start_new_page_with_oracle, total_note_queue_height, update_key_fn_reserve,
};

pub(super) fn drain_overflow_footnote_pages(
    pass: &LayoutPassContext<'_>,
    pages_in_prog: &mut Vec<ActiveColumnPage>,
    overflow_queue: &mut VecDeque<PendingNoteFrag>,
    drain: FnOverflowDrainCtx<'_>,
    outputs: &mut PassSideOutputs<'_>,
    hooks: &mut Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> Result<(), LayoutError> {
    let mut drain_pages = 0usize;
    while !overflow_queue.is_empty() {
        ensure_overflow_page_budget(drain_pages)?;
        drain_pages += 1;
        *drain.page_num_counter += 1;
        *drain.sec_page_idx += 1;
        let drain_spec = pass.sections[drain.last_fn_sec_idx].spec.clone();
        start_new_page_with_oracle(
            pages_in_prog,
            &drain_spec,
            drain.last_fn_sec_idx,
            *drain.sec_page_idx,
            *drain.page_num_counter,
            false,
            Some(drain.oracle),
        )?;
        let drain_p_idx = pages_in_prog.len().saturating_sub(1);
        let (eff_top, raw_bottom, fn_props, page_info, num_cols, per_col_mode, cols) = {
            let ap_mut = pages_in_prog.last_mut().expect("drain page");
            ap_mut.receives_fn_overflow_from_prev = true;
            let num_cols = ap_mut.spec.columns.len().max(1);
            let per_col_mode = num_cols > 1
                && !pass
                    .read
                    .compat
                    .applies(CompatibilityRule::FootnoteLayoutLikeWW8);
            let cols: Vec<(f64, f64)> = if per_col_mode {
                ap_mut
                    .spec
                    .columns
                    .iter()
                    .map(|c| {
                        (
                            ap_mut.spec.margin_left_pt + c.x_offset_pt,
                            c.width_pt.max(18.0),
                        )
                    })
                    .collect()
            } else {
                let eff_l = ap_mut.spec.margin_left_pt;
                let cw = (ap_mut.spec.width_pt - eff_l - ap_mut.spec.margin_right_pt).max(36.0);
                vec![(eff_l, cw)]
            };
            let page_info = ParagraphPageInfo {
                page_index: ap_mut.page_index,
                display_page_number: ap_mut.display_page_number,
                formatted_page_number: ap_mut.formatted_page_number.to_string(),
                section_index: ap_mut.active_band_section_index,
                section_page_count: 1,
                page_number_format: ap_mut.raw_spec.pg_num_fmt,
                chapter_prefix: None,
            };
            (
                ap_mut.raw_eff_top_pt,
                ap_mut.raw_eff_bottom_pt,
                pass.note_catalog.resolve_footnote_props(&ap_mut.raw_spec),
                page_info,
                num_cols,
                per_col_mode,
                cols,
            )
        };
        let _ = (num_cols, per_col_mode);
        let fixed_spacing = pass
            .read
            .compat
            .applies(CompatibilityRule::FixedParagraphSpacing);
        let mut any_placed = false;
        for (eff_l, content_w) in cols {
            if overflow_queue.is_empty() {
                break;
            }
            let sep = resolve_note_separator_layout(
                true, true, pass, eff_l, content_w, &page_info, outputs,
            )?;
            let (mut notice_blocks, notice_h) = build_continuation_notice_layout(
                true, pass, eff_l, content_w, &page_info, outputs,
            )?;
            let raw_avail = (raw_bottom - eff_top - sep.height_pt).max(18.0);
            let will_overflow = notice_h > 0.0
                && total_note_queue_height(overflow_queue, fixed_spacing) > raw_avail + 0.5;
            let avail_h = if will_overflow {
                (raw_avail - notice_h).max(18.0)
            } else {
                raw_avail
            };
            let (mut placed, mut used_h) = pack_page_footnotes_and_record_tags(
                overflow_queue,
                FnPackTarget {
                    p_idx: drain_p_idx,
                    avail_h,
                    eff_l,
                    content_w,
                    force_one: true,
                    compat: pass.read.compat,
                },
                outputs.settlement,
                hooks,
            );
            if placed.is_empty() {
                break;
            }
            any_placed = true;
            if !overflow_queue.is_empty() && !notice_blocks.is_empty() {
                shift_blocks_xy(&mut notice_blocks, 0.0, used_h);
                placed.extend(notice_blocks);
                used_h += notice_h;
            }
            let area_top = match fn_props.pos {
                FootnotePos::BeneathText => eff_top,
                _ => (raw_bottom - sep.height_pt - used_h).max(eff_top),
            };
            let ap_mut = pages_in_prog.last_mut().expect("drain page");
            let sep_h = apply_resolved_note_separator(ap_mut, sep, area_top);
            shift_blocks_xy(&mut placed, 0.0, area_top + sep_h);
            ap_mut.footnotes.extend(placed);
        }
        if !any_placed {
            break;
        }
    }
    Ok(())
}

pub(super) fn negotiate_and_place_footnotes(
    pass: &LayoutPassContext<'_>,
    pages_in_prog: &mut Vec<ActiveColumnPage>,
    sec_page_idx: &mut usize,
    page_num_counter: &mut u32,
    oracle: PageMarginOracle<'_>,
    outputs: &mut PassSideOutputs<'_>,
    mut hooks: Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> Result<FootnotePassOutcome, LayoutError> {
    let body_sites =
        collect_all_body_note_sites(pages_in_prog, pass.custom_mark_refs, hooks.as_deref());
    let next_note_marks = derive_note_marks(pass.note_catalog, pass.section_specs, &body_sites);
    if is_continuous_stream_mode(pass.read.options.view_mode) {
        return place_continuous_stream_footnotes(
            pass,
            pages_in_prog,
            &body_sites,
            next_note_marks,
            outputs,
        );
    }
    let mut next_fn_neg = pass.fn_negotiation.clone();
    let mut needs_note_reflow = false;

    if pass.note_catalog.footnotes.is_empty() {
        let cleared_any = !next_fn_neg.page_reserves_pt.is_empty()
            || !next_fn_neg.page_max_body_y_pt.is_empty()
            || !next_fn_neg.col_reserves_pt.is_empty()
            || !next_fn_neg.col_max_body_y_pt.is_empty()
            || !next_fn_neg.warm_inherited_pages.is_empty();
        next_fn_neg.page_reserves_pt.clear();
        next_fn_neg.page_max_body_y_pt.clear();
        next_fn_neg.col_reserves_pt.clear();
        next_fn_neg.col_max_body_y_pt.clear();
        next_fn_neg.warm_inherited_pages.clear();
        return Ok(FootnotePassOutcome {
            next_note_marks,
            next_fn_negotiation: next_fn_neg,
            needs_note_reflow: cleared_any,
        });
    }

    let mut overflow_queue: VecDeque<PendingNoteFrag> = VecDeque::new();
    let mut last_fn_sec_idx = 0usize;
    let body_page_count = pages_in_prog.len();

    for (p_idx, ap_mut) in pages_in_prog.iter_mut().enumerate().take(body_page_count) {
        let had_overflow_in = !overflow_queue.is_empty();
        let mut page_sites_ordered: Vec<(usize, &NoteRefSite)> = body_sites
            .iter()
            .enumerate()
            .filter(|(_, s)| s.is_footnote && s.page_index == p_idx)
            .collect();
        page_sites_ordered.sort_by_key(|(seq, s)| (*seq, s.line_y0.to_bits(), s.note_id));
        let page_sites: Vec<&NoteRefSite> =
            page_sites_ordered.into_iter().map(|(_, s)| s).collect();

        if let Some(h) = hooks.as_deref_mut()
            && h.spliced_page(p_idx).is_some()
        {
            if !had_overflow_in && next_note_marks == *pass.note_marks {
                if let Some(last_s) = page_sites.last() {
                    last_fn_sec_idx = last_s.section_index;
                }
                h.restore_spliced_fn_negotiation(p_idx, &mut next_fn_neg, outputs.settlement);
                continue;
            }
            h.mark_spliced_page_invalidated(p_idx);
        }

        let was_warm_inherited = next_fn_neg.warm_inherited_pages.remove(&p_idx);
        ap_mut.receives_fn_overflow_from_prev = had_overflow_in;
        if !had_overflow_in && page_sites.is_empty() {
            if was_warm_inherited && clear_warm_page_fn_state(&mut next_fn_neg, p_idx) {
                needs_note_reflow = true;
            }
            continue;
        }
        last_fn_sec_idx = page_sites
            .last()
            .map_or(ap_mut.active_band_section_index, |s| s.section_index);
        let per_col_mode = ap_mut.spec.columns.len() > 1
            && !pass
                .read
                .compat
                .applies(CompatibilityRule::FootnoteLayoutLikeWW8)
            && ap_mut.committed_bands.is_empty();
        let site_input = PageFnSiteInput {
            p_idx,
            page_sites: &page_sites,
            was_warm_inherited,
        };
        let reflowed = if per_col_mode {
            if was_warm_inherited {
                if clear_page_span_fn_state(&mut next_fn_neg, p_idx) {
                    needs_note_reflow = true;
                }
                let num_cols = ap_mut.spec.columns.len().max(1);
                if clear_col_fn_state_for_page(&mut next_fn_neg, p_idx, num_cols) {
                    needs_note_reflow = true;
                }
            }
            place_multicolumn_page_footnotes(
                site_input,
                ap_mut,
                pass,
                &mut overflow_queue,
                &mut next_fn_neg,
                outputs,
                &mut hooks,
            )?
        } else {
            if was_warm_inherited && clear_col_fn_state_for_page(&mut next_fn_neg, p_idx, 0) {
                needs_note_reflow = true;
            }
            place_single_span_page_footnotes(
                site_input,
                ap_mut,
                pass,
                &mut overflow_queue,
                &mut next_fn_neg,
                outputs,
                &mut hooks,
            )?
        };
        if reflowed {
            needs_note_reflow = true;
        }
    }
    prune_stale_warm_fn_pages(&mut next_fn_neg, body_page_count);
    drain_overflow_footnote_pages(
        pass,
        pages_in_prog,
        &mut overflow_queue,
        FnOverflowDrainCtx {
            sec_page_idx,
            page_num_counter,
            last_fn_sec_idx,
            oracle,
        },
        outputs,
        &mut hooks,
    )?;

    Ok(FootnotePassOutcome {
        next_note_marks,
        next_fn_negotiation: next_fn_neg,
        needs_note_reflow,
    })
}

pub(super) fn collect_unique_site_entries<'a>(
    sites: &[&NoteRefSite],
    catalog: &'a NoteCatalog,
) -> Vec<&'a ParsedNoteEntry> {
    let mut seen_ids = BTreeSet::new();
    let mut entries = Vec::new();
    for s in sites {
        if seen_ids.insert(s.note_id)
            && let Some(entry) = catalog.footnotes.get(&s.note_id)
        {
            entries.push(entry);
        }
    }
    entries
}

pub(super) fn make_fn_page_info(
    ap_mut: &ActiveColumnPage,
    section_index: usize,
) -> ParagraphPageInfo {
    ParagraphPageInfo {
        page_index: ap_mut.page_index,
        display_page_number: ap_mut.display_page_number,
        formatted_page_number: ap_mut.formatted_page_number.to_string(),
        section_index,
        section_page_count: 1,
        page_number_format: ap_mut.raw_spec.pg_num_fmt,
        chapter_prefix: None,
    }
}

pub(super) fn compute_footnote_pack_budget(
    avail_with_gap: f64,
    sep_height: f64,
    notice_h: f64,
    empty_area: bool,
    had_overflow_in: bool,
    overflow_queue: &VecDeque<PendingNoteFrag>,
    fixed_spacing: bool,
) -> f64 {
    let avail_fn_h = (avail_with_gap - sep_height).max(0.0);
    let min_overflow_h = if empty_area && had_overflow_in {
        first_note_unit_height(overflow_queue)
    } else {
        0.0
    };
    let raw_budget = avail_fn_h.max(min_overflow_h);
    let will_overflow =
        notice_h > 0.0 && total_note_queue_height(overflow_queue, fixed_spacing) > raw_budget + 0.5;
    if will_overflow {
        (raw_budget - notice_h).max(min_overflow_h)
    } else {
        raw_budget
    }
}

pub(super) fn compute_footnote_area_top(
    fn_pos: FootnotePos,
    empty_area: bool,
    occupied_bottom: f64,
    eff_top: f64,
    raw_bottom: f64,
    total_fn_h: f64,
) -> f64 {
    if fn_pos == FootnotePos::BeneathText {
        if empty_area {
            eff_top
        } else {
            (occupied_bottom + BENEATH_TEXT_GAP_PT)
                .min(raw_bottom - total_fn_h)
                .max(occupied_bottom)
        }
    } else {
        (raw_bottom - total_fn_h).max(occupied_bottom)
    }
}

pub(super) fn place_footnote_area_for_target<K: Ord + Copy>(
    target: FnAreaTarget<'_, K>,
    ap_mut: &mut ActiveColumnPage,
    pass: &LayoutPassContext<'_>,
    overflow_queue: &mut VecDeque<PendingNoteFrag>,
    maps: FnKeyMapsMut<'_, K>,
    outputs: &mut PassSideOutputs<'_>,
    hooks: &mut Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> Result<bool, LayoutError> {
    let eff_top = ap_mut.raw_eff_top_pt;
    let raw_bottom = ap_mut.raw_eff_bottom_pt;
    let fixed_spacing = pass
        .read
        .compat
        .applies(CompatibilityRule::FixedParagraphSpacing);
    let sep = resolve_note_separator_layout(
        true,
        target.had_overflow_in,
        pass,
        target.x0,
        target.width,
        target.page_info,
        outputs,
    )?;
    let (mut notice_blocks, notice_h) = build_continuation_notice_layout(
        true,
        pass,
        target.x0,
        target.width,
        target.page_info,
        outputs,
    )?;
    let first_unit_h = sep.height_pt + first_note_unit_height(overflow_queue);
    let total_needed_h = sep.height_pt + total_note_queue_height(overflow_queue, fixed_spacing);

    if !target.had_overflow_in
        && let Some(lowest_site) = target
            .sites
            .iter()
            .copied()
            .max_by_key(|s| (s.line_y1.to_bits(), s.note_id))
        && raw_bottom - lowest_site.line_y1 < first_unit_h - 0.5
        && !lowest_site.at_column_top
    {
        return Ok(apply_warm_or_fresh_key_eviction(
            target.key,
            target.was_warm_inherited,
            FnEvictionBounds {
                eff_top,
                raw_bottom,
                line_y0: lowest_site.line_y0,
            },
            maps,
        ));
    }

    let first_ref_y1 = if target.sites.is_empty() {
        eff_top
    } else {
        target
            .sites
            .iter()
            .map(|s| s.line_y1)
            .fold(f64::INFINITY, f64::min)
    };
    let desired_reserve = total_needed_h.min((raw_bottom - first_ref_y1).max(0.0));
    let empty_area = target.occupied_bottom <= eff_top + 0.5;
    let beneath_gap = if target.fn_pos == FootnotePos::BeneathText && !empty_area {
        BENEATH_TEXT_GAP_PT
    } else {
        0.0
    };
    let space_below_body = (raw_bottom - target.occupied_bottom).max(0.0);
    let avail_with_gap = (space_below_body - beneath_gap).max(0.0);
    let force_one = avail_with_gap + 0.5 >= first_unit_h || (target.had_overflow_in && empty_area);
    let pack_budget = compute_footnote_pack_budget(
        avail_with_gap,
        sep.height_pt,
        notice_h,
        empty_area,
        target.had_overflow_in,
        overflow_queue,
        fixed_spacing,
    );
    let (mut placed, mut used_h) = pack_page_footnotes_and_record_tags(
        overflow_queue,
        FnPackTarget {
            p_idx: target.p_idx,
            avail_h: pack_budget,
            eff_l: target.x0,
            content_w: target.width,
            force_one,
            compat: pass.read.compat,
        },
        outputs.settlement,
        hooks,
    );
    let actual_reserve = if placed.is_empty() {
        0.0
    } else {
        if !overflow_queue.is_empty() && !notice_blocks.is_empty() {
            shift_blocks_xy(&mut notice_blocks, 0.0, used_h);
            placed.extend(notice_blocks);
            used_h += notice_h;
        }
        let area_top = compute_footnote_area_top(
            target.fn_pos,
            empty_area,
            target.occupied_bottom,
            eff_top,
            raw_bottom,
            sep.height_pt + used_h,
        );
        let applied_h = apply_resolved_note_separator(ap_mut, sep, area_top);
        shift_blocks_xy(&mut placed, 0.0, area_top + applied_h);
        ap_mut.footnotes.extend(placed);
        applied_h + used_h
    };
    Ok(update_key_fn_reserve(
        target.key,
        &FnReserveUpdate {
            was_warm_inherited: target.was_warm_inherited,
            existing_reserve: target.existing_reserve,
            desired_reserve,
            actual_reserve,
            occupied_bottom: target.occupied_bottom,
            raw_bottom,
        },
        maps,
    ))
}

pub(super) fn place_single_span_page_footnotes(
    site: PageFnSiteInput<'_>,
    ap_mut: &mut ActiveColumnPage,
    pass: &LayoutPassContext<'_>,
    overflow_queue: &mut VecDeque<PendingNoteFrag>,
    next_fn_neg: &mut FootnoteNegotiationState,
    outputs: &mut PassSideOutputs<'_>,
    hooks: &mut Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> Result<bool, LayoutError> {
    let PageFnSiteInput {
        p_idx,
        page_sites,
        was_warm_inherited,
    } = site;
    let had_overflow_in = !overflow_queue.is_empty();
    let eff_l = ap_mut.spec.margin_left_pt;
    let content_w = (ap_mut.spec.width_pt - eff_l - ap_mut.spec.margin_right_pt).max(36.0);
    let fn_sec_idx = page_sites
        .first()
        .map_or(ap_mut.active_band_section_index, |s| s.section_index);
    let last_fn_sec_idx = page_sites
        .last()
        .map_or(ap_mut.active_band_section_index, |s| s.section_index);
    let fn_spec = pass
        .section_specs
        .get(fn_sec_idx)
        .unwrap_or(&ap_mut.raw_spec);
    let fn_props = pass.note_catalog.resolve_footnote_props(fn_spec);
    let page_info = make_fn_page_info(ap_mut, last_fn_sec_idx);

    let new_entries = collect_unique_site_entries(page_sites, pass.note_catalog);
    let added_queue = build_note_queue(&new_entries, true, pass, content_w, &page_info, outputs)?;
    overflow_queue.extend(added_queue);
    if overflow_queue.is_empty() {
        return Ok(was_warm_inherited && clear_warm_page_fn_state(next_fn_neg, p_idx));
    }

    let eff_top = ap_mut.raw_eff_top_pt;
    let committed_max = ap_mut
        .committed_bands
        .iter()
        .map(|b| b.max_bottom_pt)
        .fold(eff_top, f64::max);
    let body_bottom = band_max_bottom(ap_mut).max(committed_max);
    let endnotes_bottom = ap_mut
        .endnotes
        .iter()
        .map(|b| b.rect().y1)
        .fold(eff_top, f64::max);
    let occupied_bottom = body_bottom.max(endnotes_bottom);
    let existing_reserve = pass
        .fn_negotiation
        .page_reserves_pt
        .get(&p_idx)
        .copied()
        .unwrap_or(0.0);

    place_footnote_area_for_target(
        FnAreaTarget {
            key: p_idx,
            p_idx,
            was_warm_inherited,
            had_overflow_in,
            sites: page_sites,
            x0: eff_l,
            width: content_w,
            occupied_bottom,
            existing_reserve,
            fn_pos: fn_props.pos,
            page_info: &page_info,
        },
        ap_mut,
        pass,
        overflow_queue,
        FnKeyMapsMut {
            reserves: &mut next_fn_neg.page_reserves_pt,
            max_body_y: &mut next_fn_neg.page_max_body_y_pt,
        },
        outputs,
        hooks,
    )
}

pub(super) fn place_multicolumn_page_footnotes(
    site: PageFnSiteInput<'_>,
    ap_mut: &mut ActiveColumnPage,
    pass: &LayoutPassContext<'_>,
    overflow_queue: &mut VecDeque<PendingNoteFrag>,
    next_fn_neg: &mut FootnoteNegotiationState,
    outputs: &mut PassSideOutputs<'_>,
    hooks: &mut Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> Result<bool, LayoutError> {
    let PageFnSiteInput {
        p_idx,
        page_sites,
        was_warm_inherited,
    } = site;
    let num_cols = ap_mut.spec.columns.len().max(1);
    let eff_top = ap_mut.raw_eff_top_pt;
    let mut needs_reflow = false;

    for col_idx in 0..num_cols {
        let key = (p_idx, col_idx);
        let had_overflow_in = !overflow_queue.is_empty();
        let col_sites: Vec<&NoteRefSite> = page_sites
            .iter()
            .copied()
            .filter(|s| s.col_index == col_idx)
            .collect();
        if !had_overflow_in && col_sites.is_empty() {
            if was_warm_inherited && clear_single_col_fn_state(next_fn_neg, key) {
                needs_reflow = true;
            }
            continue;
        }
        let col_spec = ap_mut.spec.columns[col_idx].clone();
        let col_x0 = ap_mut.spec.margin_left_pt + col_spec.x_offset_pt;
        let col_w = col_spec.width_pt.max(18.0);
        let fn_sec_idx = col_sites
            .first()
            .map_or(ap_mut.active_band_section_index, |s| s.section_index);
        let fn_spec = pass
            .section_specs
            .get(fn_sec_idx)
            .unwrap_or(&ap_mut.raw_spec);
        let fn_props = pass.note_catalog.resolve_footnote_props(fn_spec);
        let page_info = make_fn_page_info(ap_mut, fn_sec_idx);
        let new_entries = collect_unique_site_entries(&col_sites, pass.note_catalog);
        let added_queue = build_note_queue(&new_entries, true, pass, col_w, &page_info, outputs)?;
        overflow_queue.extend(added_queue);
        if overflow_queue.is_empty() {
            if was_warm_inherited && clear_single_col_fn_state(next_fn_neg, key) {
                needs_reflow = true;
            }
            continue;
        }
        let col_body_bottom = ap_mut.col_blocks.get(col_idx).map_or(eff_top, |blks| {
            blks.iter().map(|b| b.rect().y1).fold(eff_top, f64::max)
        });
        let endnotes_bottom = ap_mut
            .endnotes
            .iter()
            .map(|b| b.rect().y1)
            .fold(eff_top, f64::max);
        let occupied_bottom = col_body_bottom.max(endnotes_bottom);
        let existing_reserve = pass
            .fn_negotiation
            .col_reserves_pt
            .get(&key)
            .copied()
            .unwrap_or(0.0);

        if place_footnote_area_for_target(
            FnAreaTarget {
                key,
                p_idx,
                was_warm_inherited,
                had_overflow_in,
                sites: &col_sites,
                x0: col_x0,
                width: col_w,
                occupied_bottom,
                existing_reserve,
                fn_pos: fn_props.pos,
                page_info: &page_info,
            },
            ap_mut,
            pass,
            overflow_queue,
            FnKeyMapsMut {
                reserves: &mut next_fn_neg.col_reserves_pt,
                max_body_y: &mut next_fn_neg.col_max_body_y_pt,
            },
            outputs,
            hooks,
        )? {
            needs_reflow = true;
        }
    }
    Ok(needs_reflow)
}
