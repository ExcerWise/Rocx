use super::{
    Arc, BTreeMap, BTreeSet, BlockScanFlags, BuiltItemCacheEntry, BuiltItemQueryArgs,
    BuiltItemRecordArgs, BuiltItemReuse, ConvergedLayoutState, Digest, DocGridType, DraftPageState,
    EnvDigests, FieldSettlementState, FootnoteNegotiationState, IncrementalLayoutCache,
    IncrementalLayoutStats, IncrementalRunHooks, ItemSigRecord, LayoutError, LayoutPassContext,
    MAX_BUILT_ITEM_CACHE, NodeId, PageLayout, PageMarginOracle, PendingSectionItem,
    PrefixResumePlan, PrewalkedBlock, ProofChunkSpec, Sha256, TextDirection, TocSynthRecordArgs,
    VerticalLayoutMode, append_unique_cited_tags, choose_safe_prefix_skip_page,
    collect_spliced_para_ids_on_page, collect_suppressed_line_para_ids, compute_dirty_item_bounds,
    compute_item_neighbor_sig, compute_para_neighbor_sig, element_digest_cached,
    hash_caption_entry, hash_hyphenation_settings, hash_note_marks, hash_opt_f64, hash_opt_str,
    hash_para_enclosing_context, hash_seq_counters, hash_settlement_for_block, hash_str,
    hash_table_enclosing_context, hash_toc_entry, hash_toc_spec, item_section_index,
    make_fresh_entry_active_page, make_stub_active_page, push_unique_tags,
    table_uses_vertical_flow,
};

impl<'a> IncrementalRunHooks<'a> {
    pub(super) fn new(
        cache: &'a mut IncrementalLayoutCache,
        prev_state: Option<&'a ConvergedLayoutState>,
        env: &'a EnvDigests,
        allow_splicing: bool,
        stats: &'a mut IncrementalLayoutStats,
    ) -> Self {
        Self {
            element_digests: &mut cache.element_digests,
            built_items: &mut cache.built_items,
            prev_state,
            env,
            allow_splicing,
            stats,
            curr_item_sigs: Vec::new(),
            curr_item_checkpoints: Vec::new(),
            curr_page_records: Vec::new(),
            draft_pages: BTreeMap::new(),
            running_fn_count: 0,
            running_en_count: 0,
            first_dirty_item: usize::MAX,
            last_dirty_item: 0,
            trailing_match: Vec::new(),
            spliced_pages: BTreeMap::new(),
            spliced_hf_sigs: BTreeMap::new(),
            spliced_suffix_chunks: Vec::new(),
            spliced_last_content_sec: None,
            spliced_invalidated: false,
            splice_restored_fn_pages: BTreeSet::new(),
            invalidated_spliced_pages: BTreeSet::new(),
            prefix_reused_count: 0,
            suffix_reused_count: 0,
            doc_end_pending_endnotes: Vec::new(),
            last_content_sec_idx: 0,
            seen_build_keys: BTreeSet::new(),
            pruned_built_items: false,
            curr_body_cited_tags: Vec::new(),
            curr_fn_cited_tags_by_page: BTreeMap::new(),
            curr_doc_end_en_cited_tags: Vec::new(),
            any_line_numbering: false,
            suppressed_para_ids: BTreeSet::new(),
        }
    }

    pub(crate) fn spliced_page(&self, page_index: usize) -> Option<&Arc<PageLayout>> {
        self.spliced_pages.get(&page_index)
    }

    pub(crate) fn restore_spliced_fn_negotiation(
        &mut self,
        p_idx: usize,
        next_fn_neg: &mut FootnoteNegotiationState,
        settlement: &mut FieldSettlementState,
    ) {
        if let Some(prev) = self.prev_state {
            let mut has_entry = false;
            if let Some(&res) = prev.fn_negotiation.page_reserves_pt.get(&p_idx) {
                next_fn_neg.page_reserves_pt.entry(p_idx).or_insert(res);
                has_entry = true;
            }
            if let Some(&cap) = prev.fn_negotiation.page_max_body_y_pt.get(&p_idx) {
                next_fn_neg.page_max_body_y_pt.entry(p_idx).or_insert(cap);
                has_entry = true;
            }
            for (&(pg, col), &res) in &prev.fn_negotiation.col_reserves_pt {
                if pg == p_idx {
                    next_fn_neg.col_reserves_pt.entry((pg, col)).or_insert(res);
                    has_entry = true;
                }
            }
            for (&(pg, col), &cap) in &prev.fn_negotiation.col_max_body_y_pt {
                if pg == p_idx {
                    next_fn_neg
                        .col_max_body_y_pt
                        .entry((pg, col))
                        .or_insert(cap);
                    has_entry = true;
                }
            }
            if has_entry {
                next_fn_neg.warm_inherited_pages.insert(p_idx);
                self.splice_restored_fn_pages.insert(p_idx);
            }
            if let Some(rec) = prev.page_records.get(p_idx)
                && !rec.fn_cited_tags.is_empty()
            {
                append_unique_cited_tags(settlement, &rec.fn_cited_tags);
                self.record_page_fn_cited_tags(p_idx, rec.fn_cited_tags.clone());
            }
        }
    }

    pub(crate) fn record_page_fn_cited_tags(&mut self, p_idx: usize, tags: Vec<String>) {
        if tags.is_empty() {
            return;
        }
        let dst = self.curr_fn_cited_tags_by_page.entry(p_idx).or_default();
        push_unique_tags(dst, &tags);
    }

    pub(crate) fn mark_spliced_page_invalidated(&mut self, p_idx: usize) {
        self.spliced_invalidated = true;
        self.invalidated_spliced_pages.insert(p_idx);
    }

    pub(crate) const fn spliced_invalidated(&self) -> bool {
        self.spliced_invalidated
    }

    pub(crate) fn spliced_last_content_sec_idx(&self) -> usize {
        self.spliced_last_content_sec.unwrap_or(0)
    }

    pub(crate) fn spliced_suffix_proof_chunks(&self) -> Vec<(NodeId, Vec<ProofChunkSpec>)> {
        self.spliced_suffix_chunks.clone()
    }

    pub(crate) fn record_doc_end_before_footnotes(
        &mut self,
        pending_endnotes: &[i32],
        last_sec: usize,
        body_cited_tags: &[String],
    ) {
        self.doc_end_pending_endnotes = pending_endnotes.to_vec();
        self.last_content_sec_idx = last_sec;
        self.curr_body_cited_tags = body_cited_tags.to_vec();
    }

    pub(crate) fn record_doc_end_en_cited_tags(&mut self, tags: &[String]) {
        self.curr_doc_end_en_cited_tags = tags.to_vec();
    }

    pub(crate) fn spliced_doc_end_en_cited_tags(&self) -> &[String] {
        &self.curr_doc_end_en_cited_tags
    }

    pub(crate) fn record_toc_synth_item(&mut self, args: TocSynthRecordArgs<'_>) {
        let TocSynthRecordArgs {
            section_index,
            col_width,
            grid_pitch_pt,
            anchor_para,
            cached_styles,
            toc_spec,
            pass,
            built,
        } = args;
        let (anchor_digest, _) =
            element_digest_cached(self.element_digests, &anchor_para.story.element);
        let mut h = Sha256::new();
        h.update(b"toc_synth_v3");
        h.update(anchor_digest);
        h.update((cached_styles.len() as u64).to_le_bytes());
        for (sid, ov) in cached_styles {
            hash_str(&mut h, sid);
            match ov.tab_stops.as_deref() {
                Some(stops) => {
                    h.update([1]);
                    h.update((stops.len() as u64).to_le_bytes());
                    for stop in stops {
                        h.update(stop.position_pt.to_bits().to_le_bytes());
                        h.update([stop.alignment as u8, stop.leader as u8]);
                    }
                }
                None => h.update([0]),
            }
            h.update(ov.default_run_style.font_size_pt.to_bits().to_le_bytes());
            let style_bits = u8::from(ov.default_run_style.is_bold())
                | (u8::from(ov.default_run_style.is_italic()) << 1)
                | (u8::from(ov.default_run_style.is_caps()) << 2)
                | (u8::from(ov.default_run_style.is_small_caps()) << 3);
            h.update([style_bits]);
            hash_opt_str(&mut h, ov.default_run_style.font_family.as_deref());
            hash_opt_str(
                &mut h,
                ov.default_run_style.font_family_east_asia.as_deref(),
            );
            hash_opt_str(&mut h, ov.default_run_style.font_family_cs());
        }
        hash_toc_spec(&mut h, toc_spec);
        h.update(col_width.to_bits().to_le_bytes());
        hash_opt_f64(&mut h, grid_pitch_pt);
        h.update(self.env.shaping_env_digest);
        h.update((pass.prev_settlement.toc_entries.len() as u64).to_le_bytes());
        for e in &pass.prev_settlement.toc_entries {
            hash_toc_entry(&mut h, e);
        }
        h.update((pass.prev_settlement.caption_entries.len() as u64).to_le_bytes());
        for c in &pass.prev_settlement.caption_entries {
            hash_caption_entry(&mut h, c);
        }
        let key: [u8; 32] = h.finalize().into();
        let sec_spec_digest = self
            .env
            .sec_spec_digests
            .get(section_index)
            .copied()
            .unwrap_or([0; 32]);
        self.curr_item_sigs.push(ItemSigRecord {
            node_id: built.paragraph_id,
            section_index,
            sec_spec_digest,
            is_toc_synthesized: true,
            block_build_key: key,
            flags: BlockScanFlags::default(),
            neighbor_sig: compute_para_neighbor_sig(built),
        });
    }

    pub(crate) fn try_reuse_built_item(
        &mut self,
        args: BuiltItemQueryArgs<'_>,
    ) -> Option<BuiltItemReuse> {
        let (build_key, flags, node_id, needs_num, has_dyn) = self.compute_block_build_key(&args);
        let BuiltItemQueryArgs {
            section_index,
            col_width: _,
            grid_pitch_pt: _,
            blk,
            numbering: _,
            seq_counters: _,
            field_runtime: _,
            pass: _,
        } = args;
        self.seen_build_keys.insert(build_key);
        if matches!(
            blk,
            PrewalkedBlock::Paragraph(p) if p.para_style.drop_cap.is_some()
        ) {
            return None;
        }
        let entry = self.built_items.get(&build_key)?.clone();
        self.stats.reused_built_items += 1;
        let item = match &entry.item {
            PendingSectionItem::Paragraph { para, .. } => PendingSectionItem::Paragraph {
                section_index,
                para: Arc::clone(para),
            },
            PendingSectionItem::Table { table, .. } => PendingSectionItem::Table {
                section_index,
                table: Arc::clone(table),
            },
            PendingSectionItem::SubDocument { subdoc, .. } => PendingSectionItem::SubDocument {
                section_index,
                subdoc: Arc::clone(subdoc),
            },
        };
        let sec_spec_digest = self
            .env
            .sec_spec_digests
            .get(section_index)
            .copied()
            .unwrap_or([0; 32]);
        let neighbor_sig = compute_item_neighbor_sig(&item);
        self.curr_item_sigs.push(ItemSigRecord {
            node_id,
            section_index,
            sec_spec_digest,
            is_toc_synthesized: false,
            block_build_key: build_key,
            flags,
            neighbor_sig,
        });
        Some(BuiltItemReuse {
            item,
            proof_chunks: entry.proof_chunks,
            post_numbering: if needs_num {
                entry.post_numbering
            } else {
                None
            },
            post_seq_counters: if has_dyn {
                entry.post_seq_counters
            } else {
                None
            },
            post_field_runtime: if has_dyn {
                entry.post_field_runtime
            } else {
                None
            },
        })
    }

    pub(crate) fn record_built_item(&mut self, args: BuiltItemRecordArgs<'_>) {
        let pre_num_hash = args.pre_numbering.stable_hash();
        let pre_seq_hash = hash_seq_counters(&args.pre_seq);
        let pre_rt_digest = args.pre_field_runtime.stable_digest();
        let (build_key, flags, node_id, needs_num, has_dyn) = self.compute_block_build_key_hashes(
            args.section_index,
            args.col_width,
            args.grid_pitch_pt,
            args.block,
            (pre_num_hash, pre_seq_hash, pre_rt_digest),
            args.pass,
        );
        self.seen_build_keys.insert(build_key);
        self.stats.rebuilt_built_items += 1;

        let sec_spec_digest = self
            .env
            .sec_spec_digests
            .get(args.section_index)
            .copied()
            .unwrap_or([0; 32]);
        let neighbor_sig = compute_item_neighbor_sig(args.item);
        self.curr_item_sigs.push(ItemSigRecord {
            node_id,
            section_index: args.section_index,
            sec_spec_digest,
            is_toc_synthesized: false,
            block_build_key: build_key,
            flags,
            neighbor_sig,
        });

        let cached_item = match args.item {
            PendingSectionItem::Paragraph {
                section_index,
                para,
            } => PendingSectionItem::Paragraph {
                section_index: *section_index,
                para: Arc::clone(para),
            },
            PendingSectionItem::Table {
                section_index,
                table,
            } => PendingSectionItem::Table {
                section_index: *section_index,
                table: Arc::clone(table),
            },
            PendingSectionItem::SubDocument {
                section_index,
                subdoc,
            } => PendingSectionItem::SubDocument {
                section_index: *section_index,
                subdoc: Arc::clone(subdoc),
            },
        };
        if self.built_items.len() >= MAX_BUILT_ITEM_CACHE && !self.pruned_built_items {
            self.pruned_built_items = true;
            let keep = &self.seen_build_keys;
            self.built_items.retain(|k, _| keep.contains(k));
        }
        if (self.built_items.len() < MAX_BUILT_ITEM_CACHE
            || self.built_items.contains_key(&build_key))
            && !matches!(
                args.block,
                PrewalkedBlock::Paragraph(p) if p.para_style.drop_cap.is_some()
            )
        {
            self.built_items.insert(
                build_key,
                BuiltItemCacheEntry {
                    item: cached_item,
                    proof_chunks: args.added_proof_chunks.to_vec(),
                    post_numbering: needs_num.then(|| args.post_numbering.snapshot()),
                    post_seq_counters: has_dyn.then(|| args.post_seq.clone()),
                    post_field_runtime: has_dyn.then(|| args.post_field_runtime.clone()),
                },
            );
        }
    }

    pub(super) fn compute_block_build_key(
        &mut self,
        args: &BuiltItemQueryArgs<'_>,
    ) -> ([u8; 32], BlockScanFlags, NodeId, bool, bool) {
        let blk = args.blk;
        let (needs_num, has_dyn) = match blk {
            PrewalkedBlock::Paragraph(pre) => {
                let (_, flags) = element_digest_cached(self.element_digests, &pre.story.element);
                (pre.para_style.num_id.is_some(), flags.has_dynamic_fields)
            }
            PrewalkedBlock::Table(tbl) => {
                let (_, flags) = element_digest_cached(self.element_digests, &tbl.element);
                (true, flags.has_dynamic_fields)
            }
            PrewalkedBlock::SubDocument(_) => (false, false),
        };
        let pre_num_hash = if needs_num {
            args.numbering.snapshot().stable_hash()
        } else {
            0
        };
        let (pre_seq_hash, pre_rt_digest) = if has_dyn {
            (
                hash_seq_counters(args.seq_counters),
                args.field_runtime.stable_digest(),
            )
        } else {
            (0, [0u8; 32])
        };
        self.compute_block_build_key_hashes(
            args.section_index,
            args.col_width,
            args.grid_pitch_pt,
            blk,
            (pre_num_hash, pre_seq_hash, pre_rt_digest),
            args.pass,
        )
    }

    pub(super) fn compute_block_build_key_hashes(
        &mut self,
        section_index: usize,
        col_width: f64,
        grid_pitch_pt: Option<f64>,
        blk: &PrewalkedBlock,
        (pre_num_hash, pre_seq_hash, pre_rt_digest): (u64, u64, [u8; 32]),
        pass: &LayoutPassContext<'_>,
    ) -> ([u8; 32], BlockScanFlags, NodeId, bool, bool) {
        let (kind_tag, part_id, node_id, elem_digest, flags, needs_num, extra_enclosing_digest) =
            match blk {
                PrewalkedBlock::Paragraph(pre) => {
                    let (ed, fl) = element_digest_cached(self.element_digests, &pre.story.element);
                    let extra_d =
                        hash_para_enclosing_context(&pre.story, &pre.walked.comment_spans);
                    (
                        0u8,
                        pre.story.part_id.as_str(),
                        pre.story.element.id,
                        ed,
                        fl,
                        pre.para_style.num_id.is_some(),
                        extra_d,
                    )
                }
                PrewalkedBlock::Table(tbl) => {
                    let (ed, fl) = element_digest_cached(self.element_digests, &tbl.element);
                    let extra_d = hash_table_enclosing_context(tbl);
                    (
                        1u8,
                        tbl.part_id.as_str(),
                        tbl.element.id,
                        ed,
                        fl,
                        true,
                        extra_d,
                    )
                }
                PrewalkedBlock::SubDocument(subdoc) => {
                    let mut h_sub = Sha256::new();
                    hash_str(&mut h_sub, &subdoc.rel_id);
                    hash_str(&mut h_sub, &subdoc.target_path);
                    h_sub.update([u8::from(subdoc.locked)]);
                    let ed: [u8; 32] = h_sub.finalize().into();
                    (
                        2u8,
                        subdoc.part_id.as_str(),
                        subdoc.node_id,
                        ed,
                        BlockScanFlags::default(),
                        false,
                        [0u8; 32],
                    )
                }
            };
        let mut h = Sha256::new();
        h.update([kind_tag]);
        hash_str(&mut h, part_id);
        h.update(elem_digest);
        h.update(extra_enclosing_digest);
        h.update(col_width.to_bits().to_le_bytes());
        hash_opt_f64(&mut h, grid_pitch_pt);
        h.update(self.env.shaping_env_digest);
        hash_hyphenation_settings(&mut h, self.env.hyphenation);
        if let Some(sec_spec) = pass.section_specs.get(section_index) {
            let mut needs_vert_height = sec_spec.text_direction != TextDirection::LrTb;
            if sec_spec.text_direction != TextDirection::LrTb {
                let mode: VerticalLayoutMode = sec_spec.text_direction.to_layout_mode();
                h.update([mode as u8]);
            }
            match blk {
                PrewalkedBlock::Paragraph(pre) if pre.para_style.has_explicit_text_direction() => {
                    let p_dir = pre.para_style.text_direction();
                    h.update([2u8, p_dir as u8]);
                    if p_dir.is_vertical_flow() {
                        needs_vert_height = true;
                    }
                }
                PrewalkedBlock::Table(tbl)
                    if !needs_vert_height
                        && table_uses_vertical_flow(&tbl.element, pass.read.cascade) =>
                {
                    needs_vert_height = true;
                }
                _ => {}
            }
            if needs_vert_height {
                h.update(sec_spec.content_height_pt().to_bits().to_le_bytes());
            }
            if sec_spec.doc_grid_type != DocGridType::Default {
                h.update([sec_spec.doc_grid_type as u8]);
            }
            if let Some(cs) = sec_spec.char_space_raw {
                h.update([1]);
                h.update(cs.to_le_bytes());
            }
        }
        if needs_num {
            h.update([1]);
            h.update(pre_num_hash.to_le_bytes());
        } else {
            h.update([0]);
        }
        if flags.has_dynamic_fields {
            h.update([1, u8::from(pass.is_pass_two)]);
            h.update(pre_seq_hash.to_le_bytes());
            h.update(pre_rt_digest);
            match pass.read.package_byte_size {
                Some(sz) => {
                    h.update([1]);
                    h.update(sz.to_le_bytes());
                }
                None => h.update([0]),
            }
            if flags.has_word_char_stats {
                h.update([1]);
                h.update(pass.prev_settlement.total_words.to_le_bytes());
                h.update(pass.prev_settlement.total_chars.to_le_bytes());
            } else {
                h.update([0]);
            }
            hash_settlement_for_block(&mut h, pass.prev_settlement);
        } else {
            h.update([0]);
        }
        if flags.has_note_refs {
            h.update([1]);
            hash_note_marks(&mut h, pass.note_marks);
        } else {
            h.update([0]);
        }
        (
            h.finalize().into(),
            flags,
            node_id,
            needs_num,
            flags.has_dynamic_fields,
        )
    }

    pub(crate) fn prepare_pagination(
        &mut self,
        pass: &LayoutPassContext<'_>,
        items: &[PendingSectionItem],
        sec_ranges: &[std::ops::Range<usize>],
        oracle: PageMarginOracle<'_>,
    ) -> Result<Option<PrefixResumePlan>, LayoutError> {
        self.any_line_numbering = pass
            .section_specs
            .iter()
            .any(|s| s.line_numbering.is_some());
        self.suppressed_para_ids =
            collect_suppressed_line_para_ids(pass.sections, pass.section_specs);
        let Some(prev) = self.prev_state else {
            return Ok(None);
        };
        let n = self.curr_item_sigs.len();
        let m = prev.item_sigs.len();

        let (first_diff, last_diff) =
            compute_dirty_item_bounds(&self.curr_item_sigs, &prev.item_sigs);
        self.first_dirty_item = first_diff;
        self.last_dirty_item = last_diff;

        // Precompute exact matching suffix mapping for trailing convergence splices.
        self.trailing_match = vec![None; n];
        if self.allow_splicing && n > 0 && m > 0 {
            let mut max_suf = 0usize;
            while max_suf < n && max_suf < m {
                let c_idx = n - 1 - max_suf;
                let o_idx = m - 1 - max_suf;
                if c_idx <= last_diff {
                    break;
                }
                if self.curr_item_sigs[c_idx] == prev.item_sigs[o_idx] {
                    self.trailing_match[c_idx] = Some(o_idx);
                    max_suf += 1;
                } else {
                    break;
                }
            }
        }

        if !self.allow_splicing || prev.page_records.is_empty() || first_diff == 0 {
            return Ok(None);
        }

        let start_page = choose_safe_prefix_skip_page(prev, first_diff, items, pass);
        if start_page == 0 {
            return Ok(None);
        }

        let target_rec = &prev.page_records[start_page];
        let Some(resume_global_idx) = target_rec.first_item_idx else {
            return Ok(None);
        };
        let resume_sec_idx = items.get(resume_global_idx).map_or(0, item_section_index);
        let Some(sec_range) = sec_ranges.get(resume_sec_idx) else {
            return Ok(None);
        };
        if resume_global_idx < sec_range.start || resume_global_idx > sec_range.end {
            return Ok(None);
        }
        let resume_sec_item_offset = resume_global_idx - sec_range.start;

        let mut prefix_pages = Vec::with_capacity(start_page + 1);
        let mut prefix_proof_chunks = Vec::new();
        let mut prefix_para_ids = BTreeSet::new();
        for p_idx in 0..start_page {
            let pr = &prev.page_records[p_idx];
            let pg = &prev.pages[p_idx];
            prefix_pages.push(make_stub_active_page(pr, pg, pass));
            self.spliced_pages.insert(p_idx, Arc::clone(pg));
            self.spliced_hf_sigs.insert(p_idx, pr.hf_sig);
            prefix_proof_chunks.extend(pr.extra_hf_proof_chunks.iter().cloned());
            collect_spliced_para_ids_on_page(pg, &mut prefix_para_ids);
        }
        for nid in prefix_para_ids {
            if let Some(chunks) = prev.para_proof_chunks.get(&nid) {
                prefix_proof_chunks.push((nid, chunks.clone()));
            }
        }
        prefix_pages.push(make_fresh_entry_active_page(target_rec, pass, oracle)?);

        self.running_fn_count = target_rec.entry_running_fn_count;
        self.running_en_count = target_rec.entry_running_en_count;
        self.prefix_reused_count = start_page;

        // Pre-populate item_checkpoints and page_records for skipped prefix 0..start_page & 0..resume_global_idx.
        for o_idx in 0..resume_global_idx {
            if let Some(ckpt) = prev.item_checkpoints.get(o_idx) {
                self.curr_item_checkpoints.push(ckpt.clone());
            }
        }
        self.curr_page_records
            .extend(prev.page_records.iter().take(start_page).cloned());
        self.draft_pages.insert(
            start_page,
            DraftPageState {
                first_item_idx: target_rec.first_item_idx,
                starts_mid_item: false,
                starts_on_toc_synth: false,
                ended_by_explicit_break: false,
                entry_after_explicit_page_break: target_rec.entry_after_explicit_page_break,
                wrap_obstacles_entry_empty: true,
                entry_pending_endnotes: target_rec.entry_pending_endnotes.clone(),
                entry_seen_endnotes: target_rec.entry_seen_endnotes.clone(),
                entry_running_fn_count: target_rec.entry_running_fn_count,
                entry_running_en_count: target_rec.entry_running_en_count,
                entry_settlement: target_rec.entry_settlement.clone(),
                body_depends_on_total_pages: false,
                body_depends_on_section_pages: false,
                body_depends_on_dynamic_refs: false,
            },
        );

        let last_content_sec_idx = resume_sec_idx;
        Ok(Some(PrefixResumePlan {
            start_page,
            prefix_pages,
            resume_sec_idx,
            resume_sec_item_offset,
            sec_page_idx: target_rec.section_page_index,
            page_num_counter: target_rec.display_page_number,
            pending_endnotes: target_rec.entry_pending_endnotes.clone(),
            seen_endnotes: target_rec.entry_seen_endnotes.clone(),
            last_content_sec_idx,
            settlement: target_rec.entry_settlement.clone(),
            prefix_proof_chunks,
        }))
    }
}
