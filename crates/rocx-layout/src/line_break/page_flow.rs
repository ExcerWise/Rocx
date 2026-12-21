use super::{
    AnchorPlacement, Arc, BTreeMap, BTreeSet, BlockBox, BorderBox, BuiltParagraphLines,
    CompatibilityRule, EndnoteFlushCursor, EndnotePos, EndnoteTracking, FieldEvalRuntime,
    FieldSettlementState, FlowReadEnv, FootnoteNegotiationState, HeaderFooterCatalog,
    HfLayoutCache, LayoutError, LayoutOptions, LayoutPassContext, LayoutPassResult, NodeId,
    PaginationCursor, ParagraphPageInfo, PassFinalizeOutputs, PassSideOutputs, PendingSectionItem,
    ProofChunkSpec, ResolvePageHfArgs, ResolvedNoteMarks, SectionBreakType, SectionPaginateEnv,
    SectionSpec, ThemeCatalog, WrapObstacle, append_unique_cited_tags, at_column_top,
    balance_continuous_section_band, collect_endnotes_from_pages,
    compute_items_word_and_char_counts, finalize_pages_hf_and_borders, flush_pending_endnotes,
    format_page_number_with_chapter, init_continuous_first_spec, initial_vertical_col_x,
    initial_vertical_x_for_mode, is_continuous_stream_mode, is_section_continuous_balanced,
    negotiate_and_place_footnotes, paginate_section_items, parse_section_spec,
    partition_items_by_section, prewarm_static_hf_cache, resolve_page_header_footer,
    start_new_page_with_oracle, transition_continuous_stream_section, transition_section_page,
};

/// Completed continuous-section column band living above the active band on the same sheet.
pub(crate) struct CommittedColumnBand {
    pub(crate) section_index: usize,
    pub(crate) col_section_indices: Vec<usize>,
    pub(crate) spec: SectionSpec,
    pub(crate) top_y_pt: f64,
    pub(crate) max_bottom_pt: f64,
    pub(crate) col_blocks: Vec<Vec<BlockBox>>,
}

/// Read-only margin & header/footer resolver evaluated whenever a page opens.
#[derive(Clone, Copy)]
pub(crate) struct PageMarginOracle<'a> {
    pub(crate) read: FlowReadEnv<'a>,
    pub(crate) hf_catalog: &'a HeaderFooterCatalog,
    pub(crate) hf_cache: &'a HfLayoutCache,
    pub(crate) fn_negotiation: &'a FootnoteNegotiationState,
    pub(crate) prev_settlement: &'a FieldSettlementState,
    pub(crate) sec_page_counts_hint: &'a BTreeMap<usize, usize>,
    pub(crate) note_marks: &'a ResolvedNoteMarks,
    pub(crate) is_pass_two: bool,
}

pub(crate) struct OpenMarginResolution {
    pub(crate) margin_left_pt: f64,
    pub(crate) margin_right_pt: f64,
    pub(crate) effective_top_pt: f64,
    pub(crate) effective_bottom_pt: f64,
    pub(crate) body_bottom_pt: f64,
    pub(crate) col_bottom_limits: Vec<f64>,
    pub(crate) wrap_obstacles: Vec<WrapObstacle>,
}

impl PageMarginOracle<'_> {
    pub(crate) fn resolve_open_margins(
        self,
        raw_spec: &SectionSpec,
        section_index: usize,
        page_index: usize,
        section_page_index: usize,
        display_page_number: u32,
        is_blank_filler: bool,
    ) -> Result<OpenMarginResolution, LayoutError> {
        let sec_count = self
            .sec_page_counts_hint
            .get(&section_index)
            .copied()
            .unwrap_or(1);
        let (formatted_page_number, chapter_prefix) = format_page_number_with_chapter(
            display_page_number,
            raw_spec,
            page_index,
            self.prev_settlement,
            &self.read.style_meta.aliases,
        );
        let page_info = ParagraphPageInfo {
            page_index,
            display_page_number,
            formatted_page_number,
            section_index,
            section_page_count: sec_count,
            page_number_format: raw_spec.pg_num_fmt,
            chapter_prefix,
        };
        let hf_out = resolve_page_header_footer(
            ResolvePageHfArgs {
                catalog: self.hf_catalog,
                cache: crate::header_footer::HfCacheAccess::ReadOnly(self.hf_cache),
                section_index,
                spec: raw_spec,
                section_page_index,
                page_info: &page_info,
                settlement: self.prev_settlement,
                is_pass_two: self.is_pass_two,
                is_blank_filler,
            },
            self.read,
            None,
        )?;
        let min_bottom = hf_out.effective_top_pt + 18.0;
        let eff_body_bottom = self
            .fn_negotiation
            .effective_body_bottom(page_index, hf_out.effective_bottom_pt)
            .max(min_bottom);
        let num_cols = raw_spec.columns.len().max(1);
        let col_bottom_limits = (0..num_cols)
            .map(|c_idx| {
                self.fn_negotiation
                    .effective_col_bottom(page_index, c_idx, hf_out.effective_bottom_pt)
                    .max(min_bottom)
            })
            .collect();
        Ok(OpenMarginResolution {
            margin_left_pt: hf_out.margin_left_pt,
            margin_right_pt: hf_out.margin_right_pt,
            effective_top_pt: hf_out.effective_top_pt,
            effective_bottom_pt: hf_out.effective_bottom_pt,
            body_bottom_pt: eff_body_bottom,
            col_bottom_limits,
            wrap_obstacles: hf_out.wrap_obstacles,
        })
    }
}

pub(crate) struct ActiveColumnPage {
    pub(crate) page_index: usize,
    pub(crate) display_page_number: u32,
    pub(crate) formatted_page_number: Arc<str>,
    pub(crate) section_index: usize,
    pub(crate) active_band_section_index: usize,
    pub(crate) col_section_indices: Vec<usize>,
    pub(crate) section_page_index: usize,
    pub(crate) spec: SectionSpec,
    pub(crate) raw_spec: SectionSpec,
    pub(crate) band_top_pt: f64,
    pub(crate) raw_eff_top_pt: f64,
    pub(crate) raw_eff_bottom_pt: f64,
    pub(crate) col_bottom_limits: Vec<f64>,
    pub(crate) is_blank_filler: bool,
    pub(crate) is_virtual: bool,
    pub(crate) cur_col_idx: usize,
    pub(crate) cursor_y: f64,
    pub(crate) cursor_v_x: f64,
    pub(crate) v_band_top_pt: f64,
    pub(crate) v_band_bottom_pt: f64,
    pub(crate) last_flow_vertical: bool,
    pub(crate) last_vert_stacks_rl: bool,
    pub(crate) col_blocks: Vec<Vec<BlockBox>>,
    pub(crate) committed_bands: Vec<CommittedColumnBand>,
    pub(crate) last_para_in_col: Option<Arc<BuiltParagraphLines>>,
    pub(crate) continued_border_para: Option<Arc<BuiltParagraphLines>>,
    pub(crate) footnotes: Vec<BlockBox>,
    pub(crate) endnotes: Vec<BlockBox>,
    pub(crate) note_separators: Vec<BorderBox>,
    pub(crate) note_separator_blocks: Vec<BlockBox>,
    pub(crate) floating_anchors: Vec<AnchorPlacement>,
    pub(crate) wrap_obstacles: Vec<WrapObstacle>,
    pub(crate) receives_fn_overflow_from_prev: bool,
    pub(crate) drop_cap_min_clear_y: Option<f64>,
    pub(crate) drop_cap_pair_active: bool,
    pub(crate) after_explicit_page_break: bool,
}

impl ActiveColumnPage {
    pub(crate) fn col_top_pt(&self) -> f64 {
        self.band_top_pt
    }

    pub(crate) fn col_bottom_pt(&self) -> f64 {
        let spec_bottom = self.spec.height_pt - self.spec.margin_bottom_pt;
        self.col_bottom_limits
            .get(self.cur_col_idx)
            .copied()
            .map_or(spec_bottom, |c| c.min(spec_bottom))
    }

    pub(crate) fn sync_for_horizontal_flow(&mut self) {
        if self.last_flow_vertical {
            self.cursor_y = self.cursor_y.max(self.v_band_bottom_pt);
            self.v_band_top_pt = self.cursor_y;
            self.v_band_bottom_pt = self.cursor_y;
            self.cursor_v_x = initial_vertical_col_x(&self.spec, self.cur_col_idx);
            self.last_flow_vertical = false;
            self.last_vert_stacks_rl = self.spec.text_direction.stacks_right_to_left();
        }
    }

    pub(crate) fn sync_for_vertical_flow(&mut self, stacks_rl: bool) {
        let at_top = at_column_top(Some(self));
        if at_top {
            self.v_band_top_pt = self.band_top_pt;
            self.v_band_bottom_pt = self.band_top_pt;
            self.cursor_v_x = initial_vertical_x_for_mode(&self.spec, self.cur_col_idx, stacks_rl);
        } else if !self.last_flow_vertical {
            self.v_band_top_pt = self.cursor_y;
            self.v_band_bottom_pt = self.cursor_y;
            self.cursor_v_x = initial_vertical_x_for_mode(&self.spec, self.cur_col_idx, stacks_rl);
        } else if self.last_vert_stacks_rl != stacks_rl {
            self.v_band_top_pt = self.v_band_bottom_pt;
            self.cursor_v_x = initial_vertical_x_for_mode(&self.spec, self.cur_col_idx, stacks_rl);
        }
        self.last_flow_vertical = true;
        self.last_vert_stacks_rl = stacks_rl;
    }

    pub(crate) fn new_virtual(spec: SectionSpec) -> Self {
        let top = spec.margin_top_pt;
        let bottom = (spec.height_pt - spec.margin_bottom_pt).max(top + 18.0);
        let num_cols = spec.columns.len().max(1);
        let col_blocks = vec![Vec::new(); num_cols];
        let cursor_v_x = initial_vertical_col_x(&spec, 0);
        let last_vert_stacks_rl = spec.text_direction.stacks_right_to_left();
        Self {
            page_index: 0,
            display_page_number: 1,
            formatted_page_number: Arc::from("1"),
            section_index: 0,
            active_band_section_index: 0,
            col_section_indices: vec![0; num_cols],
            section_page_index: 0,
            raw_spec: spec.clone(),
            spec,
            band_top_pt: top,
            raw_eff_top_pt: top,
            raw_eff_bottom_pt: bottom,
            col_bottom_limits: vec![bottom; num_cols],
            is_blank_filler: false,
            is_virtual: true,
            cur_col_idx: 0,
            cursor_y: top,
            cursor_v_x,
            v_band_top_pt: top,
            v_band_bottom_pt: top,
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
            wrap_obstacles: Vec::new(),
            receives_fn_overflow_from_prev: false,
            drop_cap_min_clear_y: None,
            drop_cap_pair_active: false,
            after_explicit_page_break: false,
        }
    }
}

pub(super) fn paginate_and_settle(
    pass: &mut LayoutPassContext<'_>,
    items: Vec<PendingSectionItem>,
    seq_counters: BTreeMap<String, u32>,
    field_runtime: FieldEvalRuntime,
    mut proof_chunks: Vec<(NodeId, Vec<ProofChunkSpec>)>,
    mut hooks: Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> Result<LayoutPassResult, LayoutError> {
    let is_continuous = is_continuous_stream_mode(pass.read.options.view_mode);
    if !is_continuous {
        prewarm_static_hf_cache(pass)?;
    }

    let mut pass_comment_spans = BTreeMap::new();
    let collect_comments = pass.read.collect_comments_active();
    if collect_comments {
        for item in &items {
            match item {
                PendingSectionItem::Paragraph { para, .. } => {
                    para.collect_comment_spans(&mut pass_comment_spans);
                }
                PendingSectionItem::Table { table, .. } => {
                    table.collect_comment_spans(&mut pass_comment_spans);
                }
                PendingSectionItem::SubDocument { .. } => {}
            }
        }
    }

    let fixed_spacing = pass
        .read
        .compat
        .applies(CompatibilityRule::FixedParagraphSpacing);
    let pg_brk_next = pass
        .read
        .compat
        .applies(CompatibilityRule::PageBreakMarkOnNextPage);

    let oracle = PageMarginOracle {
        read: pass.read,
        hf_catalog: pass.hf_catalog,
        hf_cache: pass.hf_cache,
        fn_negotiation: pass.fn_negotiation,
        prev_settlement: pass.prev_settlement,
        sec_page_counts_hint: pass.prev_sec_page_counts,
        note_marks: pass.note_marks,
        is_pass_two: pass.is_pass_two,
    };

    let first_spec = pass.sections.first().map_or_else(
        || {
            parse_section_spec(
                None,
                false,
                false,
                &ThemeCatalog::default(),
                &LayoutOptions::default(),
            )
        },
        |s| s.spec.clone(),
    );

    let sec_ranges = partition_items_by_section(pass.sections.len(), &items);

    let prefix_plan = hooks
        .as_deref_mut()
        .map(|h| h.prepare_pagination(pass, &items, &sec_ranges, oracle))
        .transpose()?
        .flatten();

    let (
        mut pages_in_prog,
        mut settlement,
        mut endnotes,
        mut page_num_counter,
        mut sec_page_idx,
        resume_sec_idx,
        resume_sec_item_offset,
        mut last_content_sec_idx,
        start_page,
    ) = if let Some(plan) = prefix_plan {
        proof_chunks.extend(plan.prefix_proof_chunks);
        (
            plan.prefix_pages,
            plan.settlement,
            EndnoteTracking {
                pending: plan.pending_endnotes,
                seen: plan.seen_endnotes,
            },
            plan.page_num_counter,
            plan.sec_page_idx,
            plan.resume_sec_idx,
            plan.resume_sec_item_offset,
            plan.last_content_sec_idx,
            plan.start_page,
        )
    } else {
        let mut init_pages = Vec::new();
        let stream_first =
            init_continuous_first_spec(&first_spec, pass.section_specs, is_continuous);
        let init_page_num = stream_first.pg_num_start.unwrap_or(1);
        start_new_page_with_oracle(
            &mut init_pages,
            &stream_first,
            0,
            0,
            init_page_num,
            false,
            (!is_continuous).then_some(oracle),
        )?;
        (
            init_pages,
            FieldSettlementState {
                seq_counters,
                blocked_ref_bookmarks: pass.prev_settlement.blocked_ref_bookmarks.clone(),
                ..FieldSettlementState::default()
            },
            EndnoteTracking {
                pending: Vec::new(),
                seen: BTreeSet::new(),
            },
            init_page_num,
            0usize,
            0usize,
            0usize,
            0usize,
            0usize,
        )
    };
    settlement.blocked_ref_bookmarks = pass.prev_settlement.blocked_ref_bookmarks.clone();
    settlement.set_variables = field_runtime.set_variables;
    settlement.mail_merge_skipped = field_runtime.mail_merge_skipped;
    let (doc_words, doc_chars) = compute_items_word_and_char_counts(&items);
    settlement.total_words = doc_words;
    settlement.total_chars = doc_chars;

    let any_toc_includes_tc = pass.toc_regions.iter().any(|(_, r)| r.spec.include_tc);
    let has_any_toc = !pass.toc_regions.is_empty();
    let collect_tc = any_toc_includes_tc || !has_any_toc;
    let mut spliced_trailing = false;

    for sec_idx in resume_sec_idx..pass.sections.len() {
        let sec = &pass.sections[sec_idx];
        let sec_spec = &sec.spec;
        let range = sec_ranges[sec_idx].clone();
        let sec_item_start = if sec_idx == resume_sec_idx {
            resume_sec_item_offset
        } else {
            0
        };
        let base_global_idx = range.start + sec_item_start;
        let sec_items = &items[base_global_idx..range.end];

        if sec.is_trailing_empty
            && (is_continuous || sec_spec.break_type == SectionBreakType::Continuous)
        {
            continue;
        }
        last_content_sec_idx = sec_idx;

        if (sec_idx > resume_sec_idx || (start_page == 0 && sec_idx > 0)) && sec_idx > 0 {
            let prev_idx = sec_idx - 1;
            let prev_spec = &pass.sections[prev_idx].spec;
            if is_continuous {
                transition_continuous_stream_section(&mut pages_in_prog, sec_spec, sec_idx);
            } else {
                let prev_en = pass.note_catalog.resolve_endnote_props(prev_spec);
                if prev_en.pos == EndnotePos::SectEnd
                    && !prev_spec.no_endnote
                    && !endnotes.pending.is_empty()
                {
                    let mut sect_outputs = PassSideOutputs {
                        proof_chunks: &mut proof_chunks,
                        comment_spans: collect_comments.then_some(&mut pass_comment_spans),
                        settlement: &mut settlement,
                    };
                    let _ = flush_pending_endnotes(
                        pass,
                        &mut pages_in_prog,
                        &mut endnotes.pending,
                        EndnoteFlushCursor {
                            sec_idx: prev_idx,
                            sec_page_idx: &mut sec_page_idx,
                            page_num_counter: &mut page_num_counter,
                            oracle,
                        },
                        &mut sect_outputs,
                    )?;
                }

                transition_section_page(
                    &mut pages_in_prog,
                    prev_spec,
                    sec_spec,
                    sec_idx,
                    &mut sec_page_idx,
                    &mut page_num_counter,
                    oracle,
                )?;
            }
        }

        let start_page_before_sec = pages_in_prog.len().saturating_sub(1);
        let next_section_starts_new_page = pass.sections.get(sec_idx + 1).is_some_and(|next_s| {
            !next_s.is_trailing_empty
                && !is_continuous
                && (next_s.spec.break_type != SectionBreakType::Continuous
                    || (next_s.spec.width_pt - sec_spec.width_pt).abs() > 1.0
                    || (next_s.spec.height_pt - sec_spec.height_pt).abs() > 1.0)
        });
        let spliced = paginate_section_items(
            &mut pages_in_prog,
            SectionPaginateEnv {
                sec_items,
                base_global_idx,
                start_page_for_sec: start_page_before_sec,
                pg_brk_next,
                next_section_starts_new_page,
                compat: pass.read.compat,
                custom_mark_refs: pass.custom_mark_refs,
            },
            PaginationCursor {
                sec_spec,
                sec_idx,
                sec_page_idx: &mut sec_page_idx,
                page_num_counter: &mut page_num_counter,
                fixed_spacing,
                collect_tc,
                oracle: (!is_continuous).then_some(oracle),
                virtual_unbounded: is_continuous,
            },
            &mut settlement,
            &mut endnotes,
            hooks.as_deref_mut(),
        )?;

        if spliced {
            spliced_trailing = true;
            if let Some(h) = hooks.as_deref() {
                last_content_sec_idx = h.spliced_last_content_sec_idx();
                proof_chunks.extend(h.spliced_suffix_proof_chunks());
            }
            break;
        }

        if is_section_continuous_balanced(sec_idx, pass.section_specs, pass.read.compat)
            && !sec_items.is_empty()
        {
            balance_continuous_section_band(
                &mut pages_in_prog,
                &items[range],
                pass.read.compat,
                fixed_spacing,
                collect_tc,
            )?;
        }

        collect_endnotes_from_pages(
            &pages_in_prog[start_page_before_sec..],
            sec_idx,
            pass.custom_mark_refs,
            &mut endnotes.seen,
            &mut endnotes.pending,
        );
    }

    if let Some(h) = hooks.as_deref_mut()
        && !spliced_trailing
    {
        h.record_doc_end_before_footnotes(
            &endnotes.pending,
            last_content_sec_idx,
            &settlement.cited_tags,
        );
    }

    let mut side_outputs = PassSideOutputs {
        proof_chunks: &mut proof_chunks,
        comment_spans: collect_comments.then_some(&mut pass_comment_spans),
        settlement: &mut settlement,
    };
    let fn_outcome = negotiate_and_place_footnotes(
        pass,
        &mut pages_in_prog,
        &mut sec_page_idx,
        &mut page_num_counter,
        oracle,
        &mut side_outputs,
        hooks.as_deref_mut(),
    )?;

    if !endnotes.pending.is_empty() {
        let placed_en_tags = flush_pending_endnotes(
            pass,
            &mut pages_in_prog,
            &mut endnotes.pending,
            EndnoteFlushCursor {
                sec_idx: last_content_sec_idx,
                sec_page_idx: &mut sec_page_idx,
                page_num_counter: &mut page_num_counter,
                oracle,
            },
            &mut side_outputs,
        )?;
        if let Some(h) = hooks.as_deref_mut() {
            h.record_doc_end_en_cited_tags(&placed_en_tags);
        }
    } else if spliced_trailing && let Some(h) = hooks.as_deref() {
        append_unique_cited_tags(&mut settlement, h.spliced_doc_end_en_cited_tags());
    }

    if let Some(h) = hooks.as_deref_mut() {
        h.snapshot_pages_before_finalize(&pages_in_prog, pass);
    }

    finalize_pages_hf_and_borders(
        pass,
        pages_in_prog,
        &mut settlement,
        fn_outcome,
        PassFinalizeOutputs {
            proof_chunks,
            comment_spans: pass_comment_spans,
        },
        hooks,
    )
}
