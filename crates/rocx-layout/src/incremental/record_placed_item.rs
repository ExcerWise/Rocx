use super::{
    ActiveColumnPage, Arc, BTreeSet, BlockBox, BlockScanFlags, BuiltParagraphLines,
    ConvergedLayoutState, DraftPageState, EndnoteTracking, FieldSettlementState,
    FinalizedSplicedPage, IncrementalRunHooks, ItemPlacementRecord, LayoutPassContext,
    LineNumberCounterState, NodeId, PageRecord, PageVerticalAlign, PendingSectionItem,
    PreItemCheckpoint, ProofChunkSpec, SplicedPageFinalizeCtx, advance_active_page_line_counter,
    advance_endnote_sections, apply_single_block_settlement_delta, border_group_matches,
    build_single_block_reuse, collect_page_all_endnote_sites, collect_spliced_para_ids_on_page,
    compute_opt_para_sig, consume_page_endnote_sites, count_item_note_sites,
    effective_counter_entering_page, hash_active_wrap_and_drop_cap, hash_section_spec,
    is_ap_clean_fresh_page_top, is_section_continuous_balanced, item_has_bookmark_markers,
    item_has_floating_anchors, make_stub_active_page_from_record, merge_trailing_settlement,
    page_ends_with_explicit_break, page_hf_dep_flags, should_collapse_contextual,
};

impl<'a> IncrementalRunHooks<'a> {
    pub(crate) fn should_check_trailing_splice(
        &self,
        global_idx: usize,
        pages_in_prog: &[ActiveColumnPage],
    ) -> bool {
        if !self.allow_splicing {
            return false;
        }
        let Some(Some(old_idx)) = self.trailing_match.get(global_idx).copied() else {
            return false;
        };
        let Some(prev) = self.prev_state else {
            return false;
        };
        let Some(old_ck) = prev.item_checkpoints.get(old_idx) else {
            return false;
        };
        if !old_ck.entry_at_clean_fresh_page_top {
            return false;
        }
        pages_in_prog.last().is_some_and(is_ap_clean_fresh_page_top)
    }

    pub(crate) fn try_splice_trailing(
        &mut self,
        global_idx: usize,
        pages_in_prog: &mut Vec<ActiveColumnPage>,
        sec_page_idx: &mut usize,
        page_num_counter: &mut u32,
        endnotes: &mut EndnoteTracking,
        settlement: &mut FieldSettlementState,
    ) -> bool {
        let Some(prev) = self.prev_state else {
            return false;
        };
        let Some(Some(old_idx)) = self.trailing_match.get(global_idx).copied() else {
            return false;
        };
        let Some(old_ck) = prev.item_checkpoints.get(old_idx) else {
            return false;
        };
        if !old_ck.entry_at_clean_fresh_page_top {
            return false;
        }
        let old_q = old_ck.entry_page_idx;
        let Some(old_rec) = prev.page_records.get(old_q) else {
            return false;
        };
        let Some(ap) = pages_in_prog.last() else {
            return false;
        };
        if !is_ap_clean_fresh_page_top(ap) {
            return false;
        }
        let Some(curr_sec_spec_d) = self.env.sec_spec_digests.get(ap.section_index) else {
            return false;
        };
        let curr_entry_ln_state = self.compute_trailing_entry_ln_state(prev, pages_in_prog);

        let page_state_matches = ap.page_index == old_rec.page_index
            && ap.display_page_number == old_rec.display_page_number
            && ap.formatted_page_number == old_rec.formatted_page_number
            && ap.section_index == old_rec.section_index
            && ap.active_band_section_index == ap.section_index
            && ap.section_page_index == old_rec.section_page_index
            && ap.after_explicit_page_break == old_rec.entry_after_explicit_page_break
            && *curr_sec_spec_d == old_rec.sec_spec_digest
            && curr_entry_ln_state == old_rec.entry_line_counter
            && !old_rec.receives_fn_overflow_from_prev
            && !old_rec.has_committed_bands
            && (!old_rec.is_continuous_balanced_section || old_rec.is_first_page_of_section)
            && endnotes.pending == old_rec.entry_pending_endnotes
            && endnotes.seen == old_rec.entry_seen_endnotes
            && self.running_fn_count == old_rec.entry_running_fn_count
            && self.running_en_count == old_rec.entry_running_en_count
            && settlement.cited_tags == old_rec.entry_settlement.cited_tags
            && settlement.set_variables == old_rec.entry_settlement.set_variables;

        if !page_state_matches {
            return false;
        }

        // Trailing convergence achieved! Pop the empty entry page and splice `prev.pages[old_q..]`.
        pages_in_prog.pop();
        let mut suffix_para_ids = BTreeSet::new();
        for p_idx in old_q..prev.pages.len() {
            let pr = &prev.page_records[p_idx];
            let pg = &prev.pages[p_idx];
            pages_in_prog.push(make_stub_active_page_from_record(pr, pg));
            self.spliced_pages.insert(p_idx, Arc::clone(pg));
            self.spliced_hf_sigs.insert(p_idx, pr.hf_sig);
            self.spliced_suffix_chunks
                .extend(pr.extra_hf_proof_chunks.iter().cloned());
            collect_spliced_para_ids_on_page(pg, &mut suffix_para_ids);
            self.suffix_reused_count += 1;
        }
        merge_trailing_settlement(
            old_q,
            old_rec,
            &prev.settlement,
            &prev.body_cited_tags,
            settlement,
        );
        for nid in suffix_para_ids {
            if let Some(chunks) = prev.para_proof_chunks.get(&nid) {
                self.spliced_suffix_chunks.push((nid, chunks.clone()));
            }
        }

        if let Some(last_rec) = prev.page_records.last() {
            *sec_page_idx = last_rec.section_page_index;
            *page_num_counter = last_rec.display_page_number;
        }
        endnotes.pending.clear();
        self.spliced_last_content_sec = Some(prev.last_content_sec_idx);
        self.doc_end_pending_endnotes = prev.doc_end_pending_endnotes.clone();
        self.curr_body_cited_tags = settlement.cited_tags.clone();
        self.curr_doc_end_en_cited_tags = prev.doc_end_en_cited_tags.clone();

        self.curr_item_checkpoints
            .extend(prev.item_checkpoints.iter().skip(old_idx).cloned());
        true
    }

    pub(super) fn compute_trailing_entry_ln_state(
        &self,
        prev: &ConvergedLayoutState,
        pages_in_prog: &[ActiveColumnPage],
    ) -> LineNumberCounterState {
        if !self.any_line_numbering {
            return LineNumberCounterState::default();
        }
        let mut ln_state = if self.prefix_reused_count > 0 {
            prev.page_records
                .get(self.prefix_reused_count - 1)
                .map_or_else(LineNumberCounterState::default, |r| r.exit_line_counter)
        } else {
            LineNumberCounterState::default()
        };
        let tail_end = pages_in_prog.len().saturating_sub(1);
        for p in pages_in_prog
            .iter()
            .take(tail_end)
            .skip(self.prefix_reused_count)
        {
            advance_active_page_line_counter(
                &mut ln_state,
                p,
                &self.env.section_specs,
                &self.suppressed_para_ids,
            );
        }
        if let Some(ap) = pages_in_prog.last() {
            let sec_spec = self
                .env
                .section_specs
                .get(ap.section_index)
                .unwrap_or(&ap.raw_spec);
            effective_counter_entering_page(ln_state, ap.section_index, sec_spec)
        } else {
            LineNumberCounterState::default()
        }
    }

    pub(crate) fn try_reuse_single_block(
        &mut self,
        global_idx: usize,
        item: &PendingSectionItem,
        next_para_opt: Option<&BuiltParagraphLines>,
        pages_in_prog: &mut [ActiveColumnPage],
        settlement: &mut FieldSettlementState,
    ) -> bool {
        if !self.allow_splicing {
            return false;
        }
        let Some(prev) = self.prev_state else {
            return false;
        };
        let Some(curr_sig) = self.curr_item_sigs.get(global_idx) else {
            return false;
        };
        if curr_sig.flags.has_dynamic_fields || curr_sig.flags.has_note_refs {
            return false;
        }
        let Some(old_ckpt) = prev.item_checkpoints.get(global_idx) else {
            return false;
        };
        let Some(reuse) = old_ckpt.single_block_reuse.as_ref() else {
            return false;
        };
        if reuse.item_sig != *curr_sig {
            return false;
        }
        if let PendingSectionItem::Paragraph { para, .. } = item
            && (para.para_style.drop_cap.is_some()
                || para.para_style.frame_pr().is_some()
                || para.para_style.has_spec_vanish_mark()
                || para.run_in_from_prev_x.is_some())
        {
            return false;
        }
        if next_para_opt.is_some_and(|np| {
            np.para_style.drop_cap.is_some()
                || np.para_style.frame_pr().is_some()
                || np.para_style.has_spec_vanish_mark()
        }) {
            return false;
        }
        let Some(ap) = pages_in_prog.last_mut() else {
            return false;
        };
        if ap.drop_cap_min_clear_y.is_some() || ap.drop_cap_pair_active {
            return false;
        }
        if !ap.committed_bands.is_empty()
            || ap.is_blank_filler
            || ap.raw_spec.v_align != PageVerticalAlign::Top
            || ap.page_index != reuse.page_idx
            || ap.cur_col_idx != reuse.col_idx
            || ap.after_explicit_page_break != reuse.entry_after_explicit_page_break
            || ap.display_page_number.is_multiple_of(2) != reuse.entry_is_even_page
            || (ap.cursor_y - reuse.entry_cursor_y).abs() > 1e-9
            || !reuse.entry_vert.matches_page(ap)
        {
            return false;
        }
        let col_bottom = ap.spec.height_pt - ap.spec.margin_bottom_pt;
        if (col_bottom - reuse.col_bottom_pt).abs() > 1e-6 {
            return false;
        }
        let last_sig = compute_opt_para_sig(ap.last_para_in_col.as_deref());
        let next_sig = compute_opt_para_sig(next_para_opt);
        let wrap_sig = hash_active_wrap_and_drop_cap(ap);
        if last_sig != reuse.last_para_sig
            || next_sig != reuse.next_para_sig
            || wrap_sig != reuse.wrap_obstacles_sig
        {
            return false;
        }
        if ap.continued_border_para.is_some() {
            return false;
        }
        if let PendingSectionItem::Paragraph { para, .. } = item
            && let Some(prev_p) = ap.last_para_in_col.as_deref()
            && (should_collapse_contextual(prev_p, para) || border_group_matches(prev_p, para))
        {
            return false;
        }

        let col_idx = ap.cur_col_idx;
        ap.col_blocks[col_idx].push(reuse.block.clone());
        ap.cursor_y = reuse.post_cursor_y;
        reuse.post_vert.apply_to(ap);
        ap.continued_border_para = None;
        ap.after_explicit_page_break = false;
        ap.last_para_in_col = match item {
            PendingSectionItem::Paragraph { para, .. } => Some(Arc::clone(para)),
            PendingSectionItem::Table { .. } | PendingSectionItem::SubDocument { .. } => None,
        };
        apply_single_block_settlement_delta(&reuse.settlement_delta, settlement);
        self.stats.reused_body_blocks_on_dirty_pages += 1;
        true
    }

    pub(crate) fn record_placed_item(
        &mut self,
        global_idx: usize,
        item: &PendingSectionItem,
        next_para_opt: Option<&BuiltParagraphLines>,
        pages_in_prog: &[ActiveColumnPage],
        pre_ck: &PreItemCheckpoint,
        settlement: &FieldSettlementState,
    ) {
        let item_flags = self
            .curr_item_sigs
            .get(global_idx)
            .map_or(BlockScanFlags::default(), |s| s.flags);
        let is_toc_synth = self
            .curr_item_sigs
            .get(global_idx)
            .is_some_and(|s| s.is_toc_synthesized);

        let end_page = pages_in_prog.len().saturating_sub(1);
        let is_only_pg_brk = matches!(
            item,
            PendingSectionItem::Paragraph { para, .. } if para.only_page_break
        );
        let has_pg_brk_before = matches!(
            item,
            PendingSectionItem::Paragraph { para, .. } if para.para_style.page_break_before()
        );
        if is_only_pg_brk && end_page > pre_ck.page_idx {
            let entry = self
                .draft_pages
                .entry(pre_ck.page_idx)
                .or_insert_with(DraftPageState::empty);
            entry.ended_by_explicit_break = true;
        }
        if has_pg_brk_before && end_page > pre_ck.page_idx {
            let entry = self
                .draft_pages
                .entry(pre_ck.page_idx)
                .or_insert_with(DraftPageState::empty);
            entry.ended_by_explicit_break = true;
        }

        for p_idx in pre_ck.page_idx..=end_page {
            // Do not claim an untouched trailing page opened by `only_page_break` before any content landed on it.
            if p_idx > pre_ck.page_idx
                && pages_in_prog
                    .get(p_idx)
                    .is_some_and(is_ap_clean_fresh_page_top)
            {
                continue;
            }
            let is_pg_brk_before_landing =
                has_pg_brk_before && p_idx == pre_ck.page_idx + 1 && pre_ck.page_idx < end_page;
            let effective_first_page = if is_pg_brk_before_landing {
                p_idx
            } else {
                pre_ck.page_idx
            };
            let entry = self
                .draft_pages
                .entry(p_idx)
                .or_insert_with(DraftPageState::empty);
            if entry.first_item_idx.is_none() {
                entry.first_item_idx = Some(global_idx);
                entry.starts_mid_item = p_idx > effective_first_page;
                entry.starts_on_toc_synth = is_toc_synth;
                if (p_idx == pre_ck.page_idx && pre_ck.at_clean_fresh_page_top)
                    || is_pg_brk_before_landing
                {
                    entry.wrap_obstacles_entry_empty = if is_pg_brk_before_landing {
                        !item_has_floating_anchors(item)
                            && pages_in_prog.get(p_idx).is_some_and(|ap| {
                                ap.wrap_obstacles.is_empty()
                                    && ap.drop_cap_min_clear_y.is_none()
                                    && !ap.drop_cap_pair_active
                            })
                    } else {
                        pre_ck.wrap_obstacles_len == 0 && !pre_ck.drop_cap_state_active
                    };
                    entry.entry_after_explicit_page_break = if is_pg_brk_before_landing {
                        false
                    } else {
                        pre_ck.entry_after_explicit_page_break
                    };
                    entry.entry_pending_endnotes = pre_ck.pending_endnotes.clone();
                    entry.entry_seen_endnotes = pre_ck.seen_endnotes.clone();
                    entry.entry_running_fn_count = self.running_fn_count;
                    entry.entry_running_en_count = self.running_en_count;
                    if let Some(st) = pre_ck.fresh_page_settlement.as_ref() {
                        entry.entry_settlement = st.clone();
                    }
                }
            }
            if item_flags.has_dynamic_fields {
                entry.body_depends_on_total_pages = true;
                entry.body_depends_on_section_pages = true;
                entry.body_depends_on_dynamic_refs = true;
            }
        }

        // Update running footnote/endnote counts from newly added blocks on pre_ck.page_idx..=end_page.
        let mut added_blocks_for_single: Option<BlockBox> = None;
        let last_ap = pages_in_prog.get(end_page);
        if end_page == pre_ck.page_idx
            && let Some(ap) = last_ap
            && ap.cur_col_idx == pre_ck.col_idx
            && ap.col_blocks[pre_ck.col_idx].len() == pre_ck.col_blocks_len + 1
            && ap.floating_anchors.len() == pre_ck.floating_anchors_len
            && ap.wrap_obstacles.len() == pre_ck.wrap_obstacles_len
            && ap.footnotes.is_empty()
            && ap.endnotes.is_empty()
            && ap.committed_bands.is_empty()
            && !ap.is_blank_filler
            && ap.raw_spec.v_align == PageVerticalAlign::Top
            && !item_flags.has_dynamic_fields
            && !item_flags.has_note_refs
            && settlement.bookmarks.len() == pre_ck.pre_bm_len
            && !item_has_bookmark_markers(item)
        {
            added_blocks_for_single = ap.col_blocks[pre_ck.col_idx].last().cloned();
        }

        let single_reuse = added_blocks_for_single.and_then(|block| {
            build_single_block_reuse(
                self.curr_item_sigs.get(global_idx)?.clone(),
                item,
                next_para_opt,
                pages_in_prog.get(pre_ck.page_idx)?,
                pre_ck,
                block,
                settlement,
            )
        });

        // Count note sites newly emitted during this item.
        let (add_fn, add_en) = count_item_note_sites(item);
        self.running_fn_count += add_fn;
        self.running_en_count += add_en;

        while self.curr_item_checkpoints.len() < global_idx {
            self.curr_item_checkpoints.push(ItemPlacementRecord {
                entry_page_idx: pre_ck.page_idx,
                entry_at_clean_fresh_page_top: false,
                single_block_reuse: None,
            });
        }
        self.curr_item_checkpoints.push(ItemPlacementRecord {
            entry_page_idx: pre_ck.page_idx,
            entry_at_clean_fresh_page_top: pre_ck.at_clean_fresh_page_top,
            single_block_reuse: single_reuse,
        });
    }

    pub(crate) fn snapshot_pages_before_finalize(
        &mut self,
        pages_in_prog: &[ActiveColumnPage],
        pass: &LayoutPassContext<'_>,
    ) {
        self.curr_page_records.clear();
        let mut seen_sections = BTreeSet::new();
        let mut en_seen = BTreeSet::new();
        let mut en_pending = Vec::new();
        let mut en_cur_sec = 0usize;

        for (p_idx, ap) in pages_in_prog.iter().enumerate() {
            let is_first_of_sec = seen_sections.insert(ap.section_index);
            let entry_sec = ap
                .committed_bands
                .first()
                .map_or(ap.section_index, |b| b.section_index);
            advance_endnote_sections(&mut en_cur_sec, entry_sec, pass, &mut en_pending);
            let entry_pending = en_pending.clone();
            let entry_seen = en_seen.clone();

            if let Some(prev) = self.prev_state
                && self.spliced_pages.contains_key(&p_idx)
                && let Some(prev_rec) = prev.page_records.get(p_idx)
            {
                consume_page_endnote_sites(
                    &prev_rec.endnote_sites_on_page,
                    &mut en_cur_sec,
                    pass,
                    &mut en_seen,
                    &mut en_pending,
                );
                self.curr_page_records.push(prev_rec.clone());
                continue;
            }

            let draft = self.draft_pages.get(&p_idx);
            let ended_by_explicit_break = page_ends_with_explicit_break(ap)
                || draft.is_some_and(|d| d.ended_by_explicit_break);
            let sec_spec_digest = self
                .env
                .sec_spec_digests
                .get(ap.section_index)
                .copied()
                .unwrap_or_else(|| hash_section_spec(&ap.raw_spec));
            let is_cont_bal = is_section_continuous_balanced(
                ap.section_index,
                pass.section_specs,
                pass.read.compat,
            );
            let (hf_tot, hf_sec, hf_dyn) = page_hf_dep_flags(
                pass.hf_catalog,
                ap.section_index,
                &ap.raw_spec,
                ap.section_page_index,
                ap.display_page_number,
                &self.env.hf_dep_flags_by_part,
            );
            let endnote_sites_on_page = collect_page_all_endnote_sites(ap, pass.custom_mark_refs);
            consume_page_endnote_sites(
                &endnote_sites_on_page,
                &mut en_cur_sec,
                pass,
                &mut en_seen,
                &mut en_pending,
            );

            self.curr_page_records.push(PageRecord {
                page_index: ap.page_index,
                display_page_number: ap.display_page_number,
                formatted_page_number: Arc::clone(&ap.formatted_page_number),
                section_index: ap.section_index,
                active_band_section_index: ap.active_band_section_index,
                section_page_index: ap.section_page_index,
                sec_spec_digest,
                first_item_idx: draft.and_then(|d| d.first_item_idx),
                starts_mid_item: draft.is_none_or(|d| d.starts_mid_item),
                starts_on_toc_synth: draft.is_some_and(|d| d.starts_on_toc_synth),
                has_committed_bands: !ap.committed_bands.is_empty(),
                is_blank_filler: ap.is_blank_filler,
                is_continuous_balanced_section: is_cont_bal,
                is_first_page_of_section: is_first_of_sec,
                wrap_obstacles_entry_empty: draft.is_some_and(|d| d.wrap_obstacles_entry_empty),
                ended_by_explicit_break,
                entry_after_explicit_page_break: draft
                    .is_some_and(|d| d.entry_after_explicit_page_break),
                receives_fn_overflow_from_prev: ap.receives_fn_overflow_from_prev,
                endnote_sites_on_page,
                entry_pending_endnotes: entry_pending,
                entry_seen_endnotes: entry_seen,
                entry_running_fn_count: draft.map_or(0, |d| d.entry_running_fn_count),
                entry_running_en_count: draft.map_or(0, |d| d.entry_running_en_count),
                entry_settlement: draft
                    .map(|d| d.entry_settlement.clone())
                    .unwrap_or_default(),
                extra_hf_proof_chunks: Vec::new(),
                hf_sig: (0, 0),
                hf_depends_on_total_pages: hf_tot
                    || draft.is_some_and(|d| d.body_depends_on_total_pages),
                hf_depends_on_section_pages: hf_sec
                    || draft.is_some_and(|d| d.body_depends_on_section_pages),
                hf_depends_on_dynamic_refs: hf_dyn
                    || draft.is_some_and(|d| d.body_depends_on_dynamic_refs),
                entry_line_counter: LineNumberCounterState::default(),
                exit_line_counter: LineNumberCounterState::default(),
                fn_cited_tags: self
                    .curr_fn_cited_tags_by_page
                    .remove(&p_idx)
                    .unwrap_or_default(),
            });
        }
    }

    pub(crate) fn try_finalize_spliced_page(
        &mut self,
        p_idx: usize,
        ap: &ActiveColumnPage,
        ctx: &SplicedPageFinalizeCtx<'_>,
    ) -> Option<FinalizedSplicedPage> {
        if self.spliced_invalidated {
            return None;
        }
        let arc_page = self.spliced_pages.get(&p_idx)?;
        let prev = self.prev_state?;
        let pr = prev.page_records.get(p_idx)?;

        if arc_page.page_index != ap.page_index
            || arc_page.display_page_number != ap.display_page_number
            || arc_page.formatted_page_number != ap.formatted_page_number
            || arc_page.section_index != ap.section_index
            || arc_page.section_page_index != ap.section_page_index
            || arc_page.section_page_count != ctx.sec_count
            || ctx.entry_ln_state != pr.entry_line_counter
            || *ctx.next_note_marks != prev.note_marks
        {
            return None;
        }

        let total_changed = ctx.settlement.total_pages != prev.settlement.total_pages;
        let prev_sec_count = prev
            .section_page_counts
            .get(&ap.section_index)
            .copied()
            .unwrap_or(1);
        let sec_count_changed = ctx
            .section_page_counts
            .get(&ap.section_index)
            .copied()
            .unwrap_or(1)
            != prev_sec_count;
        let dyn_changed = ctx.settlement.toc_entries != prev.settlement.toc_entries
            || ctx.settlement.caption_entries != prev.settlement.caption_entries
            || ctx.settlement.bookmarks != prev.settlement.bookmarks
            || ctx.settlement.blocked_ref_bookmarks != prev.settlement.blocked_ref_bookmarks
            || ctx.settlement.index_entries != prev.settlement.index_entries
            || ctx.settlement.ta_entries != prev.settlement.ta_entries
            || ctx.settlement.set_variables != prev.settlement.set_variables
            || ctx.settlement.cited_tags != prev.settlement.cited_tags
            || (pr.hf_depends_on_dynamic_refs
                && !self
                    .env
                    .styleref_targets
                    .matches(&prev.settlement, ctx.settlement));

        if (total_changed && pr.hf_depends_on_total_pages)
            || (sec_count_changed && pr.hf_depends_on_section_pages)
            || (dyn_changed && pr.hf_depends_on_dynamic_refs)
        {
            return None;
        }

        let hf_sig = self
            .spliced_hf_sigs
            .get(&p_idx)
            .copied()
            .unwrap_or(pr.hf_sig);
        Some(FinalizedSplicedPage {
            page: Arc::clone(arc_page),
            hf_sig,
            exit_line_counter: pr.exit_line_counter,
        })
    }

    pub(crate) fn record_page_hf(
        &mut self,
        p_idx: usize,
        hf_sig: (u64, u64),
        chunks: &[(NodeId, Vec<ProofChunkSpec>)],
    ) {
        if let Some(rec) = self.curr_page_records.get_mut(p_idx) {
            rec.hf_sig = hf_sig;
            rec.extra_hf_proof_chunks = chunks.to_vec();
        }
    }

    pub(crate) fn record_page_ln_state(
        &mut self,
        p_idx: usize,
        entry: LineNumberCounterState,
        exit: LineNumberCounterState,
    ) {
        if let Some(rec) = self.curr_page_records.get_mut(p_idx) {
            rec.entry_line_counter = entry;
            rec.exit_line_counter = exit;
        }
    }
}
