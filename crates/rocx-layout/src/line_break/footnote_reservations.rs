use super::{
    ActiveColumnPage, Arc, BTreeMap, BTreeSet, DocumentProtectionEdit, FieldSettlementState,
    FieldShiftCheck, FnEvictionBounds, FnKeyMapsMut, FnReserveUpdate, FootnoteNegotiationState,
    FootnotePassOutcome, HfProofSink, LayoutError, LayoutPassContext, LayoutPassResult,
    LineNumberCounterState, LineNumberPassCfg, LineNumberRestart, MIN_CONTINUOUS_SHEET_HEIGHT_PT,
    MarkupViewMode, NodeId, PageBordersZOrder, PageLayout, ParagraphPageInfo, PassFinalizeOutputs,
    PrewalkedBlock, PrewalkedSection, Rect, ResolvePageHfArgs, SectionColumnBox, SectionSpec,
    StyleCascade, apply_band_vertical_alignment, collect_columns_line_numbers,
    continuous_content_bottom, emit_column_separators, emit_page_borders,
    format_page_number_with_chapter, is_continuous_stream_mode, populate_page_comment_balloons,
    populate_page_markup, read_document_protection, resolve_page_header_footer,
    settle_linked_textboxes_in_pages,
};

pub(super) fn apply_warm_or_fresh_key_eviction<K: Ord + Copy>(
    key: K,
    was_warm_inherited: bool,
    bounds: FnEvictionBounds,
    maps: FnKeyMapsMut<'_, K>,
) -> bool {
    if was_warm_inherited {
        let removed_res = maps.reserves.remove(&key).is_some();
        let prev_cap = maps.max_body_y.get(&key).copied();
        let new_cap = (bounds.line_y0 - 0.5).max(bounds.eff_top);
        maps.max_body_y.insert(key, new_cap);
        return removed_res || prev_cap.is_none_or(|c| (new_cap - c).abs() > 0.5);
    }
    let prev_cap = maps
        .max_body_y
        .get(&key)
        .copied()
        .unwrap_or(bounds.raw_bottom);
    let new_cap = (bounds.line_y0 - 0.5).max(bounds.eff_top).min(prev_cap);
    if new_cap < prev_cap - 0.5 {
        maps.max_body_y.insert(key, new_cap);
        return true;
    }
    false
}

pub(super) fn update_key_fn_reserve<K: Ord + Copy>(
    key: K,
    u: &FnReserveUpdate,
    maps: FnKeyMapsMut<'_, K>,
) -> bool {
    if !u.was_warm_inherited {
        let mut reflow = false;
        if u.desired_reserve > u.existing_reserve + 0.5
            && u.occupied_bottom > u.raw_bottom - u.desired_reserve + 0.5
        {
            maps.reserves.insert(key, u.desired_reserve);
            reflow = true;
        }
        if u.actual_reserve > 0.0 {
            maps.reserves
                .entry(key)
                .and_modify(|v| *v = (*v).max(u.actual_reserve))
                .or_insert(u.actual_reserve);
        }
        return reflow;
    }
    let removed_cap = maps.max_body_y.remove(&key).is_some();
    let body_needs_desired = u.desired_reserve > u.actual_reserve + 0.5
        && u.occupied_bottom > u.raw_bottom - u.desired_reserve + 0.5;
    let fresh_need = if body_needs_desired {
        u.desired_reserve
    } else {
        u.actual_reserve
    };
    if fresh_need > u.existing_reserve + 0.5 {
        maps.reserves.insert(key, fresh_need);
        return removed_cap || u.occupied_bottom > u.raw_bottom - fresh_need + 0.5;
    }
    let shrank =
        fresh_need + 1e-4 < u.existing_reserve || (fresh_need == 0.0 && u.existing_reserve > 0.0);
    if shrank || removed_cap {
        maps.reserves.remove(&key);
        return true;
    }
    if u.actual_reserve > 0.0 {
        maps.reserves
            .entry(key)
            .and_modify(|v| *v = (*v).max(u.actual_reserve))
            .or_insert(u.actual_reserve);
    }
    false
}

pub(crate) fn should_reconcile_fn_after_field_shift(
    pass_idx: usize,
    c: &FieldShiftCheck<'_>,
) -> bool {
    if pass_idx >= 4 {
        return false;
    }
    c.prev.toc_entries != c.curr.toc_entries
        || c.prev.caption_entries != c.curr.caption_entries
        || c.prev.bookmarks != c.curr.bookmarks
        || c.prev.index_entries != c.curr.index_entries
        || c.prev.ta_entries != c.curr.ta_entries
        || c.prev.set_variables != c.curr.set_variables
        || c.prev.cited_tags != c.curr.cited_tags
        || c.prev.style_occurrences != c.curr.style_occurrences
        || c.prev.style_number_occurrences != c.curr.style_number_occurrences
        || c.prev.total_pages != c.curr.total_pages
        || (!c.prev_sec_counts.is_empty() && c.prev_sec_counts != c.curr_sec_counts)
        || (!c.prev_hf_sig.is_empty() && c.prev_hf_sig != c.curr_hf_sig)
}

pub(super) fn clear_page_span_fn_state(
    next_fn_neg: &mut FootnoteNegotiationState,
    p_idx: usize,
) -> bool {
    let removed_res = next_fn_neg.page_reserves_pt.remove(&p_idx).is_some();
    let removed_cap = next_fn_neg.page_max_body_y_pt.remove(&p_idx).is_some();
    removed_res || removed_cap
}

pub(super) fn clear_single_col_fn_state(
    next_fn_neg: &mut FootnoteNegotiationState,
    key: (usize, usize),
) -> bool {
    let removed_res = next_fn_neg.col_reserves_pt.remove(&key).is_some();
    let removed_cap = next_fn_neg.col_max_body_y_pt.remove(&key).is_some();
    removed_res || removed_cap
}

pub(super) fn clear_col_fn_state_for_page(
    next_fn_neg: &mut FootnoteNegotiationState,
    p_idx: usize,
    min_col_idx: usize,
) -> bool {
    let col_res_before = next_fn_neg.col_reserves_pt.len();
    next_fn_neg
        .col_reserves_pt
        .retain(|&(p, col), _| p != p_idx || col < min_col_idx);
    let col_cap_before = next_fn_neg.col_max_body_y_pt.len();
    next_fn_neg
        .col_max_body_y_pt
        .retain(|&(p, col), _| p != p_idx || col < min_col_idx);
    next_fn_neg.col_reserves_pt.len() < col_res_before
        || next_fn_neg.col_max_body_y_pt.len() < col_cap_before
}

pub(super) fn clear_warm_page_fn_state(
    next_fn_neg: &mut FootnoteNegotiationState,
    p_idx: usize,
) -> bool {
    let span_cleared = clear_page_span_fn_state(next_fn_neg, p_idx);
    let col_cleared = clear_col_fn_state_for_page(next_fn_neg, p_idx, 0);
    span_cleared || col_cleared
}

pub(super) fn prune_stale_warm_fn_pages(
    next_fn_neg: &mut FootnoteNegotiationState,
    body_page_count: usize,
) {
    next_fn_neg
        .warm_inherited_pages
        .retain(|&p| p < body_page_count);
    next_fn_neg
        .page_reserves_pt
        .retain(|&p, _| p < body_page_count);
    next_fn_neg
        .page_max_body_y_pt
        .retain(|&p, _| p < body_page_count);
    next_fn_neg
        .col_reserves_pt
        .retain(|&(p, _), _| p < body_page_count);
    next_fn_neg
        .col_max_body_y_pt
        .retain(|&(p, _), _| p < body_page_count);
}

pub(super) fn compute_continuous_sheet_height(ap: &ActiveColumnPage) -> f64 {
    let (content_max_y, _) = continuous_content_bottom(ap);
    let max_y = content_max_y.max(ap.raw_eff_top_pt + 18.0);
    (max_y + ap.raw_spec.margin_bottom_pt).max(MIN_CONTINUOUS_SHEET_HEIGHT_PT)
}

pub(super) fn settle_chapter_page_numbers(
    settlement: &mut FieldSettlementState,
    page_fmt_map: &BTreeMap<usize, (String, Option<String>)>,
) {
    for info in settlement.paragraph_pages.values_mut() {
        if let Some((fmt, prefix)) = page_fmt_map.get(&info.page_index) {
            info.formatted_page_number = fmt.clone();
            info.chapter_prefix = prefix.clone();
        }
    }
    for bm in settlement.bookmarks.values_mut() {
        if let Some((fmt, _)) = page_fmt_map.get(&bm.page_index) {
            bm.display_page_number = fmt.clone();
        }
        if let Some((fmt, _)) = page_fmt_map.get(&bm.end_page_index) {
            bm.end_display_page_number = fmt.clone();
        }
    }
    for entry in &mut settlement.toc_entries {
        if let Some((fmt, _)) = page_fmt_map.get(&entry.page_index) {
            entry.page_number = fmt.clone();
        }
    }
    for cap in &mut settlement.caption_entries {
        if let Some((fmt, _)) = page_fmt_map.get(&cap.page_index) {
            cap.page_number = fmt.clone();
        }
    }
    for idx_entry in &mut settlement.index_entries {
        if let Some((fmt, _)) = page_fmt_map.get(&idx_entry.page_index) {
            idx_entry.page_number = fmt.clone();
        }
    }
    for ta_entry in &mut settlement.ta_entries {
        if let Some((fmt, _)) = page_fmt_map.get(&ta_entry.page_index) {
            ta_entry.page_number = fmt.clone();
        }
    }
}

pub(super) fn finalize_pages_hf_and_borders(
    pass: &mut LayoutPassContext<'_>,
    mut pages_in_prog: Vec<ActiveColumnPage>,
    settlement: &mut FieldSettlementState,
    fn_outcome: FootnotePassOutcome,
    mut final_out: PassFinalizeOutputs,
    mut hooks: Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> Result<LayoutPassResult, LayoutError> {
    let is_continuous = is_continuous_stream_mode(pass.read.options.view_mode);
    let proof_chunks = &mut final_out.proof_chunks;
    let mut section_page_counts: BTreeMap<usize, usize> = BTreeMap::new();
    for ap in &pages_in_prog {
        *section_page_counts.entry(ap.section_index).or_insert(0) += 1;
    }
    settlement.total_pages = pages_in_prog.len();
    for info in settlement.paragraph_pages.values_mut() {
        info.section_page_count = section_page_counts
            .get(&info.section_index)
            .copied()
            .unwrap_or(1);
    }

    let mut hf_heights_sig = Vec::with_capacity(pages_in_prog.len());
    let mut pages: Vec<Arc<PageLayout>> = Vec::with_capacity(pages_in_prog.len());
    let mut emitted_static_hf = BTreeSet::new();
    let mut spliced_invalidated = hooks.as_deref().is_some_and(|h| h.spliced_invalidated());
    let any_line_numbering = pass
        .section_specs
        .iter()
        .any(|s| s.line_numbering.is_some());
    let suppressed_para_ids = collect_suppressed_line_para_ids(pass.sections, pass.section_specs);
    let ln_style = if any_line_numbering {
        resolve_line_number_font(pass.read.cascade)
    } else {
        (Arc::from("Calibri"), 9.0)
    };
    let mut ln_state = LineNumberCounterState::default();
    let comments_by_id: BTreeMap<String, rocx_store::CommentSummary> =
        if pass.read.options.markup_mode == MarkupViewMode::AllMarkup
            && pass.read.options.markup_filter.show_comments
            && !pass.read.markup_catalog.comment_authors.is_empty()
        {
            rocx_store::list_comments(pass.read.pkg)
                .into_iter()
                .map(|c| (c.id.clone(), c))
                .collect()
        } else {
            BTreeMap::new()
        };

    let doc_prot = read_document_protection(pass.read.pkg);
    let doc_forms_enforced = doc_prot.enforced && doc_prot.edit == DocumentProtectionEdit::Forms;
    let mut page_chapter_prefixes: BTreeMap<usize, Option<String>> = BTreeMap::new();
    if pass
        .section_specs
        .iter()
        .any(|s| s.pg_num_chap_style.is_some())
    {
        let mut page_fmt_map: BTreeMap<usize, (String, Option<String>)> = BTreeMap::new();
        for ap in &mut pages_in_prog {
            let (formatted, prefix) = format_page_number_with_chapter(
                ap.display_page_number,
                &ap.raw_spec,
                ap.page_index,
                settlement,
                &pass.read.style_meta.aliases,
            );
            ap.formatted_page_number = Arc::from(formatted.as_str());
            page_chapter_prefixes.insert(ap.page_index, prefix.clone());
            page_fmt_map.insert(ap.page_index, (formatted, prefix));
        }
        settle_chapter_page_numbers(settlement, &page_fmt_map);
    }

    for (p_idx, mut ap) in pages_in_prog.drain(..).enumerate() {
        let sec_count = section_page_counts
            .get(&ap.section_index)
            .copied()
            .unwrap_or(1);
        let entry_ln_state = if !any_line_numbering {
            LineNumberCounterState::default()
        } else if ap.is_blank_filler {
            ln_state
        } else {
            let (enter_sec_idx, enter_sec_spec) =
                entering_section_for_page(&ap, pass.section_specs);
            effective_counter_entering_page(ln_state, enter_sec_idx, enter_sec_spec)
        };
        if let Some(h) = hooks.as_deref_mut()
            && let Some(reused) = h.try_finalize_spliced_page(
                p_idx,
                &ap,
                &crate::incremental::SplicedPageFinalizeCtx {
                    sec_count,
                    entry_ln_state,
                    settlement,
                    section_page_counts: &section_page_counts,
                    next_note_marks: &fn_outcome.next_note_marks,
                },
            )
        {
            ln_state = reused.exit_line_counter;
            hf_heights_sig.push(reused.hf_sig);
            pages.push(reused.page);
            continue;
        } else if let Some(h) = hooks.as_deref_mut()
            && h.spliced_page(p_idx).is_some()
        {
            h.mark_spliced_page_invalidated(p_idx);
            spliced_invalidated = true;
        }

        let page_info = ParagraphPageInfo {
            page_index: ap.page_index,
            display_page_number: ap.display_page_number,
            formatted_page_number: ap.formatted_page_number.to_string(),
            section_index: ap.section_index,
            section_page_count: sec_count,
            page_number_format: ap.raw_spec.pg_num_fmt,
            chapter_prefix: page_chapter_prefixes.get(&ap.page_index).cloned().flatten(),
        };
        let chunks_before = proof_chunks.len();
        let mut hf_proof = HfProofSink {
            chunks: proof_chunks,
            emitted_static: &mut emitted_static_hf,
        };
        let hf_out = resolve_page_header_footer(
            ResolvePageHfArgs {
                catalog: pass.hf_catalog,
                cache: crate::header_footer::HfCacheAccess::Mutable(pass.hf_cache),
                section_index: ap.section_index,
                spec: &ap.raw_spec,
                section_page_index: ap.section_page_index,
                page_info: &page_info,
                settlement,
                is_pass_two: true,
                is_blank_filler: ap.is_blank_filler,
            },
            pass.read,
            Some(&mut hf_proof),
        )?;
        let top_q = (hf_out.effective_top_pt * 100.0).round() as u64;
        let bot_q = (hf_out.effective_bottom_pt * 100.0).round() as u64;
        hf_heights_sig.push((top_q, bot_q));
        if let Some(h) = hooks.as_deref_mut() {
            h.record_page_hf(p_idx, (top_q, bot_q), &proof_chunks[chunks_before..]);
        }

        let body_bottom_limit = ap
            .footnotes
            .first()
            .map_or(hf_out.effective_bottom_pt, |b| {
                b.rect().y0.min(hf_out.effective_bottom_pt)
            });
        if ap.committed_bands.is_empty() && !ap.is_blank_filler {
            apply_band_vertical_alignment(
                &mut ap.col_blocks,
                ap.raw_spec.v_align,
                hf_out.effective_top_pt,
                body_bottom_limit,
            );
        }

        let sheet_height_pt = if is_continuous {
            compute_continuous_sheet_height(&ap)
        } else {
            ap.spec.height_pt
        };
        let eff_bottom_pt = if is_continuous {
            (sheet_height_pt - ap.raw_spec.margin_bottom_pt).max(hf_out.effective_top_pt + 18.0)
        } else {
            hf_out.effective_bottom_pt
        };
        let content_rect = Rect::new(
            hf_out.margin_left_pt,
            hf_out.effective_top_pt,
            (ap.spec.width_pt - hf_out.margin_right_pt).max(hf_out.margin_left_pt + 18.0),
            eff_bottom_pt.max(hf_out.effective_top_pt + 18.0),
        );

        let mut all_columns = Vec::new();
        let mut all_col_seps = Vec::new();
        let mut col_sections = Vec::new();

        for band in ap.committed_bands {
            let mut band_cols = Vec::with_capacity(band.spec.columns.len());
            for (c_idx, col_spec) in band.spec.columns.iter().enumerate() {
                let cx0 = band.spec.margin_left_pt + col_spec.x_offset_pt;
                let cx1 = cx0 + col_spec.width_pt;
                let blocks = band.col_blocks.get(c_idx).cloned().unwrap_or_default();
                band_cols.push(SectionColumnBox {
                    column_index: c_idx,
                    rect: Rect::new(
                        cx0,
                        band.top_y_pt,
                        cx1,
                        band.max_bottom_pt.max(band.top_y_pt),
                    ),
                    blocks: Arc::from(blocks),
                });
                col_sections.push(
                    band.col_section_indices
                        .get(c_idx)
                        .copied()
                        .unwrap_or(band.section_index),
                );
            }
            all_col_seps.extend(emit_column_separators(
                &band.spec,
                &band_cols,
                band.top_y_pt,
            ));
            all_columns.extend(band_cols);
        }

        let mut tail_cols = Vec::with_capacity(ap.spec.columns.len());
        for (c_idx, col_spec) in ap.spec.columns.iter().enumerate() {
            let cx0 = ap.spec.margin_left_pt + col_spec.x_offset_pt;
            let cx1 = cx0 + col_spec.width_pt;
            let blocks = ap.col_blocks.get(c_idx).cloned().unwrap_or_default();
            tail_cols.push(SectionColumnBox {
                column_index: c_idx,
                rect: Rect::new(
                    cx0,
                    ap.band_top_pt,
                    cx1,
                    content_rect.y1.max(ap.band_top_pt),
                ),
                blocks: Arc::from(blocks),
            });
            col_sections.push(
                ap.col_section_indices
                    .get(c_idx)
                    .copied()
                    .unwrap_or(ap.section_index),
            );
        }
        all_col_seps.extend(emit_column_separators(&ap.spec, &tail_cols, ap.band_top_pt));
        all_columns.extend(tail_cols);

        let line_numbers = if any_line_numbering && !ap.is_blank_filler {
            collect_columns_line_numbers(
                &mut ln_state,
                &all_columns,
                &col_sections,
                &LineNumberPassCfg {
                    section_specs: pass.section_specs,
                    suppressed: &suppressed_para_ids,
                    page_width_pt: ap.spec.width_pt,
                    font_family: &ln_style.0,
                    font_size_pt: ln_style.1,
                    measurer: pass.read.measurer,
                },
            )
        } else {
            Vec::new()
        };
        if let Some(h) = hooks.as_deref_mut() {
            let exit_ln_state = if any_line_numbering {
                ln_state
            } else {
                LineNumberCounterState::default()
            };
            h.record_page_ln_state(p_idx, entry_ln_state, exit_ln_state);
        }

        let page_borders = if ap.is_blank_filler || is_continuous {
            Vec::new()
        } else {
            emit_page_borders(
                &ap.raw_spec,
                content_rect,
                ap.section_page_index,
                ap.display_page_number,
            )
        };
        let page_borders_in_front = ap
            .raw_spec
            .page_borders
            .as_ref()
            .is_none_or(|pb| pb.z_order == PageBordersZOrder::Front);

        let mut combined_anchors = hf_out.watermark_anchors;
        combined_anchors.extend(ap.floating_anchors);

        let paper_tray_id = ap.raw_spec.paper_src.and_then(|ps| {
            if ap.section_page_index == 0 {
                ps.first_page_tray
            } else {
                ps.other_pages_tray
            }
        });
        let forms_protected = doc_forms_enforced && ap.raw_spec.form_prot != Some(false);

        let mut page = PageLayout {
            page_index: ap.page_index,
            display_page_number: ap.display_page_number,
            formatted_page_number: ap.formatted_page_number,
            section_index: ap.section_index,
            section_page_index: ap.section_page_index,
            section_page_count: sec_count,
            width_pt: ap.spec.width_pt,
            height_pt: sheet_height_pt,
            content_rect,
            is_blank_filler: ap.is_blank_filler,
            columns: Arc::from(all_columns),
            column_separators: Arc::from(all_col_seps),
            headers: Arc::from(hf_out.headers),
            footers: Arc::from(hf_out.footers),
            watermarks: Arc::from(hf_out.watermarks),
            footnotes: Arc::from(ap.footnotes),
            endnotes: Arc::from(ap.endnotes),
            note_separators: Arc::from(ap.note_separators),
            note_separator_blocks: Arc::from(ap.note_separator_blocks),
            page_borders: Arc::from(page_borders),
            page_borders_in_front,
            paper_tray_id,
            forms_protected,
            floating_anchors: Arc::from(combined_anchors),
            comment_highlights: Vec::new(),
            comment_anchors: Vec::new(),
            comment_balloons: Vec::new(),
            author_colors: BTreeMap::new(),
            line_numbers: Arc::from(line_numbers),
            text_direction: ap.spec.text_direction,
        };
        populate_page_markup(
            &mut page,
            pass.read.options.markup_mode,
            pass.read.options.markup_filter.show_comments,
            pass.read.markup_catalog,
            &final_out.comment_spans,
            &hf_out.comment_spans,
        );
        populate_page_comment_balloons(
            &mut page,
            pass.read.options.markup_mode,
            pass.read.markup_catalog,
            &comments_by_id,
            pass.read.measurer,
        );
        pages.push(Arc::new(page));
    }

    settle_linked_textboxes_in_pages(pass, &mut pages)?;

    Ok(LayoutPassResult {
        pages,
        settlement: settlement.clone(),
        proof_chunks: final_out.proof_chunks,
        section_page_counts,
        next_note_marks: fn_outcome.next_note_marks,
        next_fn_negotiation: fn_outcome.next_fn_negotiation,
        needs_note_reflow: fn_outcome.needs_note_reflow,
        hf_heights_sig,
        spliced_invalidated,
    })
}

pub(crate) fn collect_suppressed_line_para_ids(
    sections: &[PrewalkedSection],
    specs: &[SectionSpec],
) -> BTreeSet<NodeId> {
    if specs.iter().all(|s| s.line_numbering.is_none()) {
        return BTreeSet::new();
    }
    let mut out = BTreeSet::new();
    for sec in sections {
        for blk in &sec.blocks {
            if let PrewalkedBlock::Paragraph(p) = blk
                && p.para_style.suppress_line_numbers()
            {
                out.insert(p.story.element.id);
            }
        }
    }
    out
}

pub(super) fn resolve_line_number_font(cascade: &StyleCascade) -> (Arc<str>, f32) {
    if let Some(style) = cascade.resolve_line_number_character_style() {
        return (
            style.font_family.unwrap_or_else(|| Arc::from("Calibri")),
            style.font_size_pt.max(1.0),
        );
    }
    let def = cascade.doc_defaults_run_style();
    (
        def.font_family
            .clone()
            .unwrap_or_else(|| Arc::from("Calibri")),
        9.0,
    )
}

pub(super) fn entering_section_for_page<'a>(
    ap: &'a ActiveColumnPage,
    section_specs: &'a [SectionSpec],
) -> (usize, &'a SectionSpec) {
    if let Some(first_band) = ap.committed_bands.first() {
        let sec_idx = first_band
            .col_section_indices
            .first()
            .copied()
            .unwrap_or(first_band.section_index);
        return (
            sec_idx,
            section_specs.get(sec_idx).unwrap_or(&first_band.spec),
        );
    }
    let sec_idx = ap
        .col_section_indices
        .first()
        .copied()
        .unwrap_or(ap.section_index);
    (sec_idx, section_specs.get(sec_idx).unwrap_or(&ap.raw_spec))
}

pub(crate) fn effective_counter_entering_page(
    state: LineNumberCounterState,
    page_sec_idx: usize,
    page_sec_spec: &SectionSpec,
) -> LineNumberCounterState {
    let Some(ln) = page_sec_spec.line_numbering else {
        return LineNumberCounterState {
            next_num: 0,
            has_active_run: false,
            last_sec_idx: Some(page_sec_idx),
        };
    };
    let next_num = if state.last_sec_idx != Some(page_sec_idx) {
        match ln.restart {
            LineNumberRestart::NewPage | LineNumberRestart::NewSection => ln.start,
            LineNumberRestart::Continuous => {
                if state.has_active_run {
                    state.next_num
                } else {
                    ln.start
                }
            }
        }
    } else if ln.restart == LineNumberRestart::NewPage {
        ln.start
    } else {
        state.next_num
    };
    LineNumberCounterState {
        next_num,
        has_active_run: true,
        last_sec_idx: Some(page_sec_idx),
    }
}

pub(super) fn enter_column_section(
    state: &mut LineNumberCounterState,
    page_seen_secs: &mut BTreeSet<usize>,
    sec_idx: usize,
    sec_spec: &SectionSpec,
) {
    let first_on_page = page_seen_secs.insert(sec_idx);
    let Some(ln) = sec_spec.line_numbering else {
        state.has_active_run = false;
        state.last_sec_idx = Some(sec_idx);
        return;
    };
    if state.last_sec_idx != Some(sec_idx) {
        state.next_num = match ln.restart {
            LineNumberRestart::NewPage | LineNumberRestart::NewSection => ln.start,
            LineNumberRestart::Continuous => {
                if state.has_active_run {
                    state.next_num
                } else {
                    ln.start
                }
            }
        };
        state.has_active_run = true;
        state.last_sec_idx = Some(sec_idx);
    } else if first_on_page && ln.restart == LineNumberRestart::NewPage {
        state.next_num = ln.start;
        state.has_active_run = true;
    }
}
