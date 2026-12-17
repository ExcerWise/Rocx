use super::{
    ActiveColumnPage, Arc, BTreeMap, CachedSharedCatalogs, CompatibilityProfile,
    ConvergedLayoutState, Digest, DocumentLayout, EndnoteTracking, EnvDigestInputs, EnvDigests,
    FieldSettlementState, FlowReadEnv, HfLayoutCache, ImpactClass, IncrementalLayoutCache,
    IncrementalLayoutStats, IncrementalRunHooks, InitPassState, LayoutError, LayoutOptions,
    LayoutPassContext, MAX_NOTE_REFLOW_ATTEMPTS, MarkupCatalog, ModelChange, NodeId, NoteCatalog,
    OoxmlElement, OoxmlPackage, PackageMetadata, PageLayout, PartId, PendingSectionItem,
    PreItemCheckpoint, PreparedSections, ProofChunkSpec, ProofEngine, SectionBreakType,
    SectionSpec, Sha256, SharedCatalogInputs, StoryBlock, StyleCascade, TextMeasurer, ThemeCatalog,
    UnsplicedPruneContext, VerticalCursorState, attach_proofing_results, build_hf_catalog,
    bundled_hyphenator_registry, collect_blocked_ref_bookmarks_for_mode,
    collect_custom_mark_note_refs, collect_para_proof_chunks, collect_story_toa_regions,
    collect_story_toc_regions, collect_style_catalog_meta, compute_env_digests,
    compute_package_byte_size_for_deps, effective_viewport_width_pt, find_body_element,
    group_blocks_into_sections, hash_active_wrap_and_drop_cap, hash_layout_options,
    hash_measurer_probe, hash_section_spec_with_hyphenation, hash_wrap_obstacles,
    init_incremental_pass_state, is_ap_clean_fresh_page_top, prewalk_with_cache,
    prune_fn_negotiation_for_unspliced_pass, read_bibliography_from_package,
    read_hyphenation_settings, read_section_settings, run_layout_pass, scan_document_field_deps,
    settlement_converged_for_dynamic, walk_story_blocks_with_package_for_mode,
};

/// Captures pagination/settlement state immediately before placing an item.
pub(crate) fn capture_pre_item_checkpoint(
    pages_in_prog: &[ActiveColumnPage],
    endnotes: &EndnoteTracking,
    settlement: &FieldSettlementState,
    item: &PendingSectionItem,
) -> PreItemCheckpoint {
    let page_idx = pages_in_prog.len().saturating_sub(1);
    let (
        col_idx,
        cursor_y,
        vert,
        col_blocks_len,
        fa_len,
        wo_len,
        wo_sig,
        drop_cap_state_active,
        pre_last_para_in_col,
        pre_continued_border_para,
        fresh_top,
        after_explicit_pg_brk,
        entry_is_even_page,
    ) = if let Some(ap) = pages_in_prog.last() {
        let fresh = is_ap_clean_fresh_page_top(ap);
        (
            ap.cur_col_idx,
            ap.cursor_y,
            VerticalCursorState::from_page(ap),
            ap.col_blocks[ap.cur_col_idx].len(),
            ap.floating_anchors.len(),
            ap.wrap_obstacles.len(),
            hash_active_wrap_and_drop_cap(ap),
            ap.drop_cap_min_clear_y.is_some() || ap.drop_cap_pair_active,
            ap.last_para_in_col.clone(),
            ap.continued_border_para.clone(),
            fresh,
            ap.after_explicit_page_break,
            ap.display_page_number.is_multiple_of(2),
        )
    } else {
        (
            0,
            0.0,
            VerticalCursorState::empty(),
            0,
            0,
            0,
            hash_wrap_obstacles(&[]),
            false,
            None,
            None,
            false,
            false,
            false,
        )
    };
    let has_pg_brk_before = matches!(
        item,
        PendingSectionItem::Paragraph { para, .. } if para.para_style.page_break_before()
    );
    let need_entry_settlement = fresh_top || has_pg_brk_before;
    PreItemCheckpoint {
        page_idx,
        col_idx,
        cursor_y,
        vert,
        col_blocks_len,
        floating_anchors_len: fa_len,
        wrap_obstacles_len: wo_len,
        wrap_obstacles_sig: wo_sig,
        drop_cap_state_active,
        pre_last_para_in_col,
        pre_continued_border_para,
        at_clean_fresh_page_top: fresh_top,
        entry_after_explicit_page_break: after_explicit_pg_brk,
        entry_is_even_page,
        pending_endnotes: endnotes.pending.clone(),
        seen_endnotes: endnotes.seen.clone(),
        fresh_page_settlement: need_entry_settlement.then(|| settlement.clone()),
        pre_toc_len: settlement.toc_entries.len(),
        pre_caption_len: settlement.caption_entries.len(),
        pre_index_len: settlement.index_entries.len(),
        pre_cited_len: settlement.cited_tags.len(),
        pre_bm_len: settlement.bookmarks.len(),
        pre_style_occ_lens: settlement
            .style_occurrences
            .iter()
            .map(|(k, v)| (k.clone(), v.len()))
            .collect(),
        pre_style_num_occ_lens: settlement
            .style_number_occurrences
            .iter()
            .map(|(k, v)| (k.clone(), v.len()))
            .collect(),
    }
}

/// Performs incremental multi-pass Word-faithful layout using `cache` and optional `ModelChange`.
///
/// Guarantees bit-exact equivalence (`layout_hash()` and every coordinate) with
/// `layout_document_full`, while caching prewalks/shaping/table preparation and splicing
/// unchanged `Arc<PageLayout>` prefixes/suffixes and `Arc<BlockBox>` elements when converged.
pub fn layout_document_incremental(
    pkg: &OoxmlPackage,
    measurer: &dyn TextMeasurer,
    proof: Option<&mut ProofEngine>,
    options: &LayoutOptions<'_>,
    cache: &mut IncrementalLayoutCache,
    change: Option<&ModelChange>,
) -> Result<DocumentLayout, LayoutError> {
    let main_part_id = pkg.main_part_id().clone();
    let main_part = pkg.main_part();
    let has_proof = proof.is_some();
    let bundled_hyph_fp = bundled_hyphenator_registry().fingerprint();
    let hyphenator_fp = proof
        .as_ref()
        .map_or(bundled_hyph_fp, |e| e.hyphenators().fingerprint());
    let options_probe = compute_options_probe_digest(options, measurer, has_proof, hyphenator_fp);

    if let Some(cached_doc) = try_noop_cached_layout(
        pkg,
        &main_part.root,
        options_probe,
        options,
        has_proof,
        cache,
        change,
    ) {
        return Ok(cached_doc);
    }

    let body = find_body_element(&main_part.root).ok_or_else(|| {
        LayoutError::InvalidDefinition("missing <w:body> element in main document".to_owned())
    })?;
    let (blocks, trailing_sect_pr) = walk_story_blocks_with_package_for_mode(
        pkg,
        &main_part_id,
        body,
        options.markup_mode,
        &options.markup_filter,
    );
    let custom_mark_refs = collect_custom_mark_note_refs(&blocks);
    let (mirror_margins, gutter_at_top) = read_section_settings(pkg);

    let shared = resolve_shared_catalogs(
        SharedCatalogInputs {
            pkg,
            main_part_id: &main_part_id,
            blocks: &blocks,
            trailing_sect_pr: trailing_sect_pr.as_deref(),
            mirror_margins,
            gutter_at_top,
            custom_mark_refs: &custom_mark_refs,
            options,
            measurer,
            change,
        },
        cache,
    )?;
    let PreparedSections {
        sections,
        sec_spec_digests,
        mut env,
    } = build_sections_and_env(&shared, &blocks, trailing_sect_pr.as_deref(), options)?;
    if hyphenator_fp != bundled_hyph_fp {
        let mut h_mix = Sha256::new();
        h_mix.update(env.shaping_env_digest);
        h_mix.update(hyphenator_fp.to_le_bytes());
        env.shaping_env_digest = h_mix.finalize().into();
    }

    let mut stats = IncrementalLayoutStats::default();
    let prewalk_res = prewalk_with_cache(
        pkg,
        &main_part_id,
        &shared,
        &sections,
        &env,
        cache,
        &mut stats,
    );
    env.styleref_targets
        .extend_from(&prewalk_res.doc_styleref_targets);
    let toc_regions = collect_story_toc_regions(&prewalk_res.sections);
    let toa_regions = collect_story_toa_regions(&prewalk_res.sections);
    let field_deps = scan_document_field_deps(&prewalk_res.sections, &shared.hf_catalog);
    let package_byte_size = compute_package_byte_size_for_deps(pkg, field_deps);
    let blocked_ref_bookmarks = collect_blocked_ref_bookmarks_for_mode(
        &prewalk_res.sections,
        options.markup_mode,
        &options.markup_filter,
    );

    let prev_snapshot = cache.prev_state.take();
    let env_changed = prev_snapshot
        .as_ref()
        .is_some_and(|prev| prev.env_without_hf_notes != env.shaping_env_digest);
    let notes_reset = env_changed
        || prev_snapshot.as_ref().is_none_or(|prev| {
            prev.notes_parts_digest != env.notes_parts_digest
                || prev.custom_mark_refs != custom_mark_refs
                || prev.note_ref_blocks != prewalk_res.note_ref_blocks
        });
    let ref_cycles_changed = prev_snapshot
        .as_ref()
        .is_none_or(|prev| prev.settlement.blocked_ref_bookmarks != blocked_ref_bookmarks);
    let filesize_changed = field_deps.has_filesize
        && prev_snapshot
            .as_ref()
            .is_some_and(|prev| prev.package_byte_size != package_byte_size);
    let mut allow_splicing = !ref_cycles_changed
        && !env_changed
        && !filesize_changed
        && prev_snapshot.as_ref().is_some_and(|prev| {
            !notes_reset
                && prev.env_without_hf_notes == env.shaping_env_digest
                && prev.hf_parts_digest == env.hf_parts_digest
                && prev.had_proof == has_proof
        });

    let active_prev_snapshot = (!env_changed).then_some(prev_snapshot.as_ref()).flatten();
    let mut hf_cache = HfLayoutCache::default();
    let section_specs: Vec<SectionSpec> = sections.iter().map(|s| s.spec.clone()).collect();
    let InitPassState {
        mut note_marks,
        mut fn_negotiation,
        mut prev_sec_page_counts,
        mut prev_settlement,
        mut prev_hf_sig,
        warm_start,
    } = init_incremental_pass_state(
        active_prev_snapshot,
        notes_reset,
        allow_splicing,
        &prewalk_res.prewalk_sigs,
        &sec_spec_digests,
        &section_specs,
        &shared.compat,
    );
    prev_settlement.blocked_ref_bookmarks = blocked_ref_bookmarks;

    let mut final_pages: Vec<Arc<PageLayout>> = Vec::new();
    let mut final_proof_inputs: Vec<(NodeId, Vec<ProofChunkSpec>)> = Vec::new();
    let mut settled_state = prev_settlement.clone();
    let mut final_sec_page_counts = BTreeMap::new();
    let mut final_item_sigs = Vec::new();
    let mut final_item_checkpoints = Vec::new();
    let mut final_page_records = Vec::new();
    let mut final_doc_end_endnotes = Vec::new();
    let mut final_last_content_sec = 0usize;
    let mut final_body_cited_tags = Vec::new();
    let mut final_doc_end_en_cited_tags = Vec::new();
    let mut final_note_marks = note_marks.clone();
    let mut final_fn_neg = fn_negotiation.clone();
    let mut final_hf_sig = Vec::new();

    let hyphenators = match proof.as_ref() {
        Some(engine) => engine.hyphenators(),
        None => bundled_hyphenator_registry(),
    };
    for pass_idx in 0..MAX_NOTE_REFLOW_ATTEMPTS {
        stats.passes_executed += 1;
        let is_pass_two = warm_start || pass_idx > 0;
        let mut hooks = IncrementalRunHooks::new(
            cache,
            active_prev_snapshot,
            &env,
            allow_splicing,
            &mut stats,
        );
        let pass_res = run_layout_pass(
            LayoutPassContext {
                read: FlowReadEnv {
                    pkg,
                    compat: &shared.compat,
                    cascade: &shared.cascade,
                    metadata: &shared.metadata,
                    measurer,
                    options,
                    markup_catalog: &shared.markup_catalog,
                    style_meta: &shared.style_meta,
                    theme: &shared.theme,
                    bibliography: &shared.bibliography,
                    hyphenation: shared.hyphenation,
                    hyphenators,
                    package_byte_size,
                },
                sections: &prewalk_res.sections,
                section_specs: &section_specs,
                toc_regions: &toc_regions,
                toa_regions: &toa_regions,
                prev_settlement: &prev_settlement,
                prev_sec_page_counts: &prev_sec_page_counts,
                hf_catalog: &shared.hf_catalog,
                hf_cache: &mut hf_cache,
                note_catalog: &shared.note_catalog,
                note_marks: &note_marks,
                fn_negotiation: &fn_negotiation,
                custom_mark_refs: &custom_mark_refs,
                is_pass_two,
            },
            Some(&mut hooks),
        )?;

        let pre_reused = hooks.prefix_reused_count;
        let suf_reused = hooks.suffix_reused_count;
        let pass_spliced_invalid = pass_res.spliced_invalidated || hooks.spliced_invalidated;
        let splice_restored_fn_pages = hooks.splice_restored_fn_pages;
        let invalidated_spliced_pages = hooks.invalidated_spliced_pages;

        settled_state = pass_res.settlement;
        final_pages = pass_res.pages;
        final_proof_inputs = pass_res.proof_chunks;
        final_sec_page_counts = pass_res.section_page_counts;
        final_note_marks = pass_res.next_note_marks;
        final_fn_neg = pass_res.next_fn_negotiation;
        final_hf_sig = pass_res.hf_heights_sig;
        final_item_sigs = hooks.curr_item_sigs;
        final_item_checkpoints = hooks.curr_item_checkpoints;
        final_page_records = hooks.curr_page_records;
        final_doc_end_endnotes = hooks.doc_end_pending_endnotes;
        final_last_content_sec = hooks.last_content_sec_idx;
        final_body_cited_tags = hooks.curr_body_cited_tags;
        final_doc_end_en_cited_tags = hooks.curr_doc_end_en_cited_tags;

        let fields_ok = is_pass_two
            && settlement_converged_for_dynamic(
                &prev_settlement,
                &settled_state,
                &prewalk_res.dynamic_para_ids,
                field_deps,
            )
            && env
                .styleref_targets
                .matches(&prev_settlement, &settled_state)
            && final_sec_page_counts == prev_sec_page_counts;
        let marks_ok = final_note_marks == note_marks;
        let fn_ok = !pass_res.needs_note_reflow;
        let hf_ok = is_pass_two && final_hf_sig == prev_hf_sig;

        if fields_ok && marks_ok && fn_ok && hf_ok && !pass_spliced_invalid {
            stats.prefix_pages_reused = pre_reused;
            stats.suffix_pages_reused = suf_reused;
            break;
        }

        // Disable page splicing on subsequent reflow passes so back-edges re-evaluate cleanly.
        let was_splicing = allow_splicing;
        allow_splicing = false;
        stats.prefix_pages_reused = 0;
        stats.suffix_pages_reused = 0;
        let field_shift = crate::line_break::should_reconcile_fn_after_field_shift(
            pass_idx,
            &crate::line_break::FieldShiftCheck {
                prev: &prev_settlement,
                curr: &settled_state,
                prev_sec_counts: &prev_sec_page_counts,
                curr_sec_counts: &final_sec_page_counts,
                prev_hf_sig: &prev_hf_sig,
                curr_hf_sig: &final_hf_sig,
            },
        );
        prev_settlement = settled_state.clone();
        note_marks = final_note_marks.clone();
        fn_negotiation = final_fn_neg.clone();
        if was_splicing && let Some(prev) = prev_snapshot.as_ref() {
            prune_fn_negotiation_for_unspliced_pass(
                &UnsplicedPruneContext {
                    prev,
                    pre_reused,
                    splice_restored_fn_pages: &splice_restored_fn_pages,
                    invalidated_spliced_pages: &invalidated_spliced_pages,
                    settled: &settled_state,
                    sec_page_counts: &final_sec_page_counts,
                    hf_sig: &final_hf_sig,
                    styleref_targets: &env.styleref_targets,
                },
                &mut fn_negotiation,
            );
        }
        if field_shift {
            fn_negotiation.mark_all_warm_inherited();
        }
        prev_sec_page_counts = final_sec_page_counts.clone();
        prev_hf_sig = final_hf_sig.clone();
    }

    final_fn_neg.warm_inherited_pages.clear();

    if let Some(engine) = proof {
        attach_proofing_results(engine, &final_proof_inputs, &mut final_pages)?;
    }

    stats.total_pages = final_pages.len();
    let para_proof_chunks = collect_para_proof_chunks(&final_proof_inputs, &final_pages);
    let visible_section_count = sections
        .iter()
        .filter(|s| !(s.is_trailing_empty && s.spec.break_type == SectionBreakType::Continuous))
        .count()
        .max(1);
    cache.prev_state = Some(ConvergedLayoutState {
        revision: change.map(|mc| mc.to_revision),
        options_probe_digest: options_probe,
        main_part_root: Arc::clone(&main_part.root),
        pages: final_pages.clone(),
        env_without_hf_notes: env.shaping_env_digest,
        hf_parts_digest: env.hf_parts_digest,
        notes_parts_digest: env.notes_parts_digest,
        custom_mark_refs,
        had_proof: has_proof,
        package_byte_size,
        settlement: settled_state.clone(),
        section_page_counts: final_sec_page_counts,
        visible_section_count,
        note_marks: final_note_marks,
        fn_negotiation: final_fn_neg,
        hf_heights_sig: final_hf_sig,
        prewalk_sigs: prewalk_res.prewalk_sigs,
        sec_spec_digests,
        item_sigs: final_item_sigs,
        item_checkpoints: final_item_checkpoints,
        page_records: final_page_records,
        note_ref_blocks: prewalk_res.note_ref_blocks,
        para_proof_chunks,
        doc_end_pending_endnotes: final_doc_end_endnotes,
        last_content_sec_idx: final_last_content_sec,
        body_cited_tags: final_body_cited_tags,
        doc_end_en_cited_tags: final_doc_end_en_cited_tags,
    });
    cache.last_stats = Some(stats);

    Ok(DocumentLayout {
        pages: Arc::from(final_pages),
        bookmarks: settled_state.bookmarks,
        section_count: visible_section_count,
        style_cache_token: shared.cascade.cache_token(),
        compat_mode_class: shared.compat.mode_class(),
        toc_entries: Arc::from(settled_state.toc_entries),
        caption_entries: Arc::from(settled_state.caption_entries),
        index_entries: Arc::from(settled_state.index_entries),
        cited_tags: Arc::from(settled_state.cited_tags),
        markup_mode: options.markup_mode,
        markup_filter: options.markup_filter.clone(),
        view_mode: options.view_mode,
        viewport_width_pt: effective_viewport_width_pt(options),
        paragraph_composer: options
            .paragraph_composer
            .unwrap_or_else(|| shared.compat.paragraph_composer()),
        page_background: crate::section::parse_page_background(pkg),
        mail_merge_skipped: settled_state.mail_merge_skipped,
        query_index: crate::model::LayoutQueryIndex::default(),
    })
}

pub(super) fn compute_options_probe_digest(
    options: &LayoutOptions<'_>,
    measurer: &dyn TextMeasurer,
    has_proof: bool,
    hyphenator_fingerprint: u64,
) -> [u8; 32] {
    let mut h = Sha256::new();
    hash_layout_options(&mut h, options);
    hash_measurer_probe(&mut h, measurer);
    h.update([u8::from(has_proof)]);
    h.update(hyphenator_fingerprint.to_le_bytes());
    h.finalize().into()
}

pub(super) fn try_noop_cached_layout(
    pkg: &OoxmlPackage,
    main_root: &Arc<OoxmlElement>,
    options_probe: [u8; 32],
    options: &LayoutOptions<'_>,
    has_proof: bool,
    cache: &mut IncrementalLayoutCache,
    change: Option<&ModelChange>,
) -> Option<DocumentLayout> {
    let mc = change?;
    if has_proof
        || mc.from_revision != mc.to_revision
        || !mc.dirty_nodes.is_empty()
        || !mc.created_nodes.is_empty()
        || !mc.deleted_nodes.is_empty()
        || !mc.touched_parts.is_empty()
    {
        return None;
    }
    let prev = cache.prev_state.as_ref()?;
    let shared = cache.shared_catalogs.as_ref()?;
    if prev.revision != Some(mc.to_revision)
        || prev.options_probe_digest != options_probe
        || !Arc::ptr_eq(&prev.main_part_root, main_root)
        || !shared_parts_unchanged(pkg, &shared.main_part_id, shared)
    {
        return None;
    }
    let total_blks = prev.prewalk_sigs.len();
    let total_pgs = prev.pages.len();
    cache.last_stats = Some(IncrementalLayoutStats {
        total_blocks: total_blks,
        reused_prewalk_blocks: total_blks,
        rebuilt_prewalk_blocks: 0,
        reused_built_items: prev.item_sigs.len(),
        rebuilt_built_items: 0,
        prefix_pages_reused: total_pgs,
        suffix_pages_reused: 0,
        reused_body_blocks_on_dirty_pages: 0,
        total_pages: total_pgs,
        passes_executed: 0,
    });
    Some(DocumentLayout {
        pages: Arc::from(prev.pages.clone()),
        bookmarks: prev.settlement.bookmarks.clone(),
        section_count: prev.visible_section_count,
        style_cache_token: shared.cascade.cache_token(),
        compat_mode_class: shared.compat.mode_class(),
        toc_entries: Arc::from(prev.settlement.toc_entries.clone()),
        caption_entries: Arc::from(prev.settlement.caption_entries.clone()),
        index_entries: Arc::from(prev.settlement.index_entries.clone()),
        cited_tags: Arc::from(prev.settlement.cited_tags.clone()),
        markup_mode: options.markup_mode,
        markup_filter: options.markup_filter.clone(),
        view_mode: options.view_mode,
        viewport_width_pt: effective_viewport_width_pt(options),
        paragraph_composer: options
            .paragraph_composer
            .unwrap_or_else(|| shared.compat.paragraph_composer()),
        page_background: crate::section::parse_page_background(pkg),
        mail_merge_skipped: prev.settlement.mail_merge_skipped,
        query_index: crate::model::LayoutQueryIndex::default(),
    })
}

pub(super) fn is_layout_neutral_sidecar_part(pid: &PartId) -> bool {
    let key = rocx_store::part_name_key(pid.as_str());
    key.ends_with(".rels") || key == "word/people.xml"
}

pub(super) fn is_layout_neutral_rel_type(rel_type: &str) -> bool {
    rel_type == rocx_store::REL_TYPE_PEOPLE
}

pub(super) fn count_layout_relevant_rels(pkg: &OoxmlPackage) -> usize {
    pkg.relationships()
        .all()
        .filter(|r| !is_layout_neutral_rel_type(&r.rel_type))
        .count()
}

pub(super) fn shared_parts_unchanged(
    pkg: &OoxmlPackage,
    main_part_id: &PartId,
    shared: &CachedSharedCatalogs,
) -> bool {
    if shared.main_part_id != *main_part_id
        || pkg.raw_parts().len() != shared.raw_parts_len
        || count_layout_relevant_rels(pkg) != shared.rels_len
    {
        return false;
    }
    let non_main_count = pkg
        .parts()
        .keys()
        .filter(|k| *k != main_part_id && !is_layout_neutral_sidecar_part(k))
        .count();
    if non_main_count != shared.non_main_xml_roots.len() {
        return false;
    }
    for (pid, cached_root) in &shared.non_main_xml_roots {
        let Some(part) = pkg.parts().get(pid) else {
            return false;
        };
        if !Arc::ptr_eq(&part.root, cached_root) {
            return false;
        }
    }
    true
}

pub(super) fn resolve_shared_catalogs(
    inp: SharedCatalogInputs<'_>,
    cache: &mut IncrementalLayoutCache,
) -> Result<Arc<CachedSharedCatalogs>, LayoutError> {
    let SharedCatalogInputs {
        pkg,
        main_part_id,
        blocks,
        trailing_sect_pr,
        mirror_margins,
        gutter_at_top,
        custom_mark_refs,
        options,
        measurer,
        change,
    } = inp;
    let main_only_change = change.is_some_and(|mc| {
        mc.impact < ImpactClass::Global
            && !mc.touched_parts.is_empty()
            && mc
                .touched_parts
                .iter()
                .all(|p| p == main_part_id || is_layout_neutral_sidecar_part(p))
    });
    let options_base_digest = compute_options_probe_digest(
        options,
        measurer,
        false,
        bundled_hyphenator_registry().fingerprint(),
    );
    let hyphenation = read_hyphenation_settings(pkg);
    let markup_catalog = MarkupCatalog::from_package_for_mode(pkg, options.markup_mode);
    if main_only_change
        && let Some(shared) = cache.shared_catalogs.as_ref()
        && shared.mirror_margins == mirror_margins
        && shared.gutter_at_top == gutter_at_top
        && shared.options_base_digest == options_base_digest
        && shared.custom_mark_refs == *custom_mark_refs
        && shared.markup_catalog == markup_catalog
        && shared.hyphenation == hyphenation
        && shared_parts_unchanged(pkg, main_part_id, shared)
    {
        let probe_sections = group_blocks_into_sections(
            blocks,
            trailing_sect_pr,
            mirror_margins,
            gutter_at_top,
            &shared.theme,
            options,
        )?;
        let sec_digests: Vec<[u8; 32]> = probe_sections
            .iter()
            .map(|s| hash_section_spec_with_hyphenation(&s.spec, hyphenation))
            .collect();
        if sec_digests == shared.sec_spec_digests {
            return Ok(Arc::clone(shared));
        }
    }

    let compat = CompatibilityProfile::from_package(pkg);
    let theme = ThemeCatalog::from_package(pkg);
    let cascade = StyleCascade::from_package(pkg, &theme, &compat);
    let metadata = PackageMetadata::from_package(pkg);
    let bibliography = read_bibliography_from_package(pkg);
    let sections = group_blocks_into_sections(
        blocks,
        trailing_sect_pr,
        mirror_margins,
        gutter_at_top,
        &theme,
        options,
    )?;
    let section_specs: Vec<SectionSpec> = sections.iter().map(|s| s.spec.clone()).collect();
    let hf_catalog = build_hf_catalog(pkg, &section_specs, &theme, options)?;
    let note_catalog = NoteCatalog::from_package(pkg, options.markup_mode, &options.markup_filter)?;
    let style_meta = collect_style_catalog_meta(pkg);
    let env = compute_env_digests(EnvDigestInputs {
        pkg,
        main_part_id,
        compat: &compat,
        theme: &theme,
        cascade: &cascade,
        metadata: &metadata,
        bibliography: &bibliography,
        measurer,
        options,
        markup_catalog: &markup_catalog,
        hyphenation,
        style_meta: &style_meta,
        section_specs: &section_specs,
        hf_catalog: &hf_catalog,
        custom_mark_refs,
    });
    let mut non_main_xml_roots = BTreeMap::new();
    for (pid, part) in pkg.parts() {
        if pid != main_part_id && !is_layout_neutral_sidecar_part(pid) {
            non_main_xml_roots.insert(pid.clone(), Arc::clone(&part.root));
        }
    }
    let built = Arc::new(CachedSharedCatalogs {
        main_part_id: main_part_id.clone(),
        non_main_xml_roots,
        raw_parts_len: pkg.raw_parts().len(),
        rels_len: count_layout_relevant_rels(pkg),
        mirror_margins,
        gutter_at_top,
        options_base_digest,
        compat,
        theme,
        cascade,
        metadata,
        bibliography,
        note_catalog,
        style_meta,
        hf_catalog,
        markup_mode: options.markup_mode,
        markup_filter: options.markup_filter.clone(),
        markup_catalog,
        hyphenation,
        sec_spec_digests: env.sec_spec_digests,
        shaping_env_digest: env.shaping_env_digest,
        hf_parts_digest: env.hf_parts_digest,
        notes_parts_digest: env.notes_parts_digest,
        main_rels_digest: env.main_rels_digest,
        hf_dep_flags_by_part: env.hf_dep_flags_by_part,
        hf_styleref_targets: env.styleref_targets,
        custom_mark_refs: custom_mark_refs.clone(),
    });
    cache.shared_catalogs = Some(Arc::clone(&built));
    Ok(built)
}

pub(super) fn build_sections_and_env<'a>(
    shared: &CachedSharedCatalogs,
    blocks: &'a [StoryBlock],
    trailing_sect_pr: Option<&'a OoxmlElement>,
    options: &LayoutOptions<'a>,
) -> Result<PreparedSections<'a>, LayoutError> {
    let sections = group_blocks_into_sections(
        blocks,
        trailing_sect_pr,
        shared.mirror_margins,
        shared.gutter_at_top,
        &shared.theme,
        options,
    )?;
    let sec_spec_digests: Vec<[u8; 32]> = sections
        .iter()
        .map(|s| hash_section_spec_with_hyphenation(&s.spec, shared.hyphenation))
        .collect();
    let env = EnvDigests {
        shaping_env_digest: shared.shaping_env_digest,
        hf_parts_digest: shared.hf_parts_digest,
        notes_parts_digest: shared.notes_parts_digest,
        main_rels_digest: shared.main_rels_digest,
        hyphenation: shared.hyphenation,
        sec_spec_digests: sec_spec_digests.clone(),
        section_specs: sections.iter().map(|s| s.spec.clone()).collect(),
        hf_dep_flags_by_part: shared.hf_dep_flags_by_part.clone(),
        styleref_targets: shared.hf_styleref_targets.clone(),
        locked_subdoc_rel_ids: options.locked_subdoc_rel_ids.clone(),
    };
    Ok(PreparedSections {
        sections,
        sec_spec_digests,
        env,
    })
}
