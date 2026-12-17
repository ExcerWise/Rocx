use super::{
    Arc, BTreeMap, BTreeSet, CachedPrewalkEntry, CachedSharedCatalogs, CompatibilityProfile,
    ConvergedLayoutState, Digest, EnvDigestInputs, EnvDigests, FieldSettlementState,
    FootnoteNegotiationState, IncrementalLayoutCache, IncrementalLayoutStats, InitPassState,
    LayoutPassContext, MAX_ELEMENT_DIGEST_CACHE, MAX_PREWALK_CACHE, MarkupViewMode,
    MarkupWalkOptions, NodeId, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, PageLayout, PartId,
    PendingSectionItem, PrewalkResult, PrewalkedBlock, PrewalkedParagraph, PrewalkedSection,
    PrewalkedSubDocument, ProofChunkSpec, ResolvedNoteMarks, SectionBreakType, SectionSpec, Sha256,
    StoryBlock, StyleRefTargetSet, UnsplicedPruneContext, collect_para_boxes_in_block,
    effective_p_pr_for_mode, element_digest_cached, extract_outline_level, find_wml_child,
    hash_bibliography, hash_bytes, hash_hyphenation_settings, hash_layout_options,
    hash_measurer_probe, hash_metadata, hash_ooxml_subtree, hash_para_enclosing_context,
    hash_relationship, hash_section_spec_with_hyphenation, hash_str, hash_style_meta,
    is_layout_neutral_rel_type, is_layout_neutral_sidecar_part, is_section_continuous_balanced,
    prewalk_sig_digest, prewalk_table_sig_digest, resolve_subdoc_target_from_pkg,
    walk_paragraph_inlines_for_story, wml_attr,
};

pub(super) fn init_incremental_pass_state(
    prev_snapshot: Option<&ConvergedLayoutState>,
    notes_reset: bool,
    allow_splicing: bool,
    curr_prewalk_sigs: &[(usize, NodeId, [u8; 32])],
    curr_sec_digests: &[[u8; 32]],
    section_specs: &[SectionSpec],
    compat: &CompatibilityProfile,
) -> InitPassState {
    let Some(prev) = prev_snapshot else {
        return InitPassState {
            note_marks: ResolvedNoteMarks::default(),
            fn_negotiation: FootnoteNegotiationState::default(),
            prev_sec_page_counts: BTreeMap::new(),
            prev_settlement: FieldSettlementState {
                total_pages: 1,
                ..FieldSettlementState::default()
            },
            prev_hf_sig: Vec::new(),
            warm_start: false,
        };
    };
    if notes_reset {
        return InitPassState {
            note_marks: ResolvedNoteMarks::default(),
            fn_negotiation: FootnoteNegotiationState::default(),
            prev_sec_page_counts: prev.section_page_counts.clone(),
            prev_settlement: prev.settlement.clone(),
            prev_hf_sig: prev.hf_heights_sig.clone(),
            warm_start: true,
        };
    }
    let safe_fn_prefix = if allow_splicing {
        compute_safe_fn_prefix_page(
            prev,
            curr_prewalk_sigs,
            curr_sec_digests,
            section_specs,
            compat,
        )
    } else {
        0
    };
    let mut fn_neg = prev.fn_negotiation.clone();
    fn_neg
        .page_reserves_pt
        .retain(|&page_idx, _| page_idx < safe_fn_prefix);
    fn_neg
        .page_max_body_y_pt
        .retain(|&page_idx, _| page_idx < safe_fn_prefix);
    fn_neg
        .col_reserves_pt
        .retain(|&(page_idx, _), _| page_idx < safe_fn_prefix);
    fn_neg
        .col_max_body_y_pt
        .retain(|&(page_idx, _), _| page_idx < safe_fn_prefix);
    fn_neg.warm_inherited_pages = fn_neg
        .page_reserves_pt
        .keys()
        .chain(fn_neg.page_max_body_y_pt.keys())
        .copied()
        .chain(fn_neg.col_reserves_pt.keys().map(|(p, _)| *p))
        .chain(fn_neg.col_max_body_y_pt.keys().map(|(p, _)| *p))
        .collect();
    InitPassState {
        note_marks: prev.note_marks.clone(),
        fn_negotiation: fn_neg,
        prev_sec_page_counts: prev.section_page_counts.clone(),
        prev_settlement: prev.settlement.clone(),
        prev_hf_sig: prev.hf_heights_sig.clone(),
        warm_start: true,
    }
}

pub(super) fn remove_fn_neg_page(fn_neg: &mut FootnoteNegotiationState, page_idx: usize) {
    fn_neg.page_reserves_pt.remove(&page_idx);
    fn_neg.page_max_body_y_pt.remove(&page_idx);
    fn_neg.col_reserves_pt.retain(|&(p, _), _| p != page_idx);
    fn_neg.col_max_body_y_pt.retain(|&(p, _), _| p != page_idx);
    fn_neg.warm_inherited_pages.remove(&page_idx);
}

pub(super) fn prune_fn_negotiation_for_unspliced_pass(
    ctx: &UnsplicedPruneContext<'_>,
    fn_neg: &mut FootnoteNegotiationState,
) {
    for &p_idx in ctx
        .splice_restored_fn_pages
        .iter()
        .chain(ctx.invalidated_spliced_pages.iter())
    {
        if p_idx >= ctx.pre_reused {
            remove_fn_neg_page(fn_neg, p_idx);
        }
    }
    let total_changed = ctx.settled.total_pages != ctx.prev.settlement.total_pages;
    let dyn_changed = ctx.settled.toc_entries != ctx.prev.settlement.toc_entries
        || ctx.settled.caption_entries != ctx.prev.settlement.caption_entries
        || ctx.settled.bookmarks != ctx.prev.settlement.bookmarks
        || ctx.settled.index_entries != ctx.prev.settlement.index_entries
        || ctx.settled.cited_tags != ctx.prev.settlement.cited_tags
        || !ctx
            .styleref_targets
            .matches(&ctx.prev.settlement, ctx.settled);
    let mut first_bad_prefix = None;
    for p_idx in 0..ctx.pre_reused {
        let Some(pr) = ctx.prev.page_records.get(p_idx) else {
            first_bad_prefix = Some(p_idx);
            break;
        };
        let sec_changed = ctx
            .sec_page_counts
            .get(&pr.section_index)
            .copied()
            .unwrap_or(1)
            != ctx
                .prev
                .section_page_counts
                .get(&pr.section_index)
                .copied()
                .unwrap_or(1);
        let hf_changed = ctx.hf_sig.get(p_idx) != Some(&pr.hf_sig);
        let page_invalid = ctx.invalidated_spliced_pages.contains(&p_idx)
            || hf_changed
            || (total_changed && pr.hf_depends_on_total_pages)
            || (sec_changed && pr.hf_depends_on_section_pages)
            || (dyn_changed && pr.hf_depends_on_dynamic_refs);
        if page_invalid {
            first_bad_prefix = Some(p_idx);
            break;
        }
    }
    if let Some(cutoff) = first_bad_prefix {
        fn_neg.page_reserves_pt.retain(|&p, _| p < cutoff);
        fn_neg.page_max_body_y_pt.retain(|&p, _| p < cutoff);
        fn_neg.col_reserves_pt.retain(|&(p, _), _| p < cutoff);
        fn_neg.col_max_body_y_pt.retain(|&(p, _), _| p < cutoff);
        fn_neg.warm_inherited_pages.retain(|&p| p < cutoff);
    }
}

pub(super) fn compute_safe_fn_prefix_page(
    prev: &ConvergedLayoutState,
    curr_prewalk_sigs: &[(usize, NodeId, [u8; 32])],
    curr_sec_digests: &[[u8; 32]],
    section_specs: &[SectionSpec],
    compat: &CompatibilityProfile,
) -> usize {
    if prev.page_records.is_empty() || curr_sec_digests != prev.sec_spec_digests {
        return 0;
    }
    let min_blks = curr_prewalk_sigs.len().min(prev.prewalk_sigs.len());
    let mut first_blk_diff = min_blks;
    for idx in 0..min_blks {
        if curr_prewalk_sigs[idx] != prev.prewalk_sigs[idx] {
            first_blk_diff = idx;
            break;
        }
    }
    if first_blk_diff == 0 {
        return 0;
    }
    if first_blk_diff == curr_prewalk_sigs.len()
        && curr_prewalk_sigs.len() == prev.prewalk_sigs.len()
    {
        return prev.page_records.len();
    }
    let eff_blk = first_blk_diff.saturating_sub(1);
    let Some(&(_, target_nid, _)) = prev.prewalk_sigs.get(eff_blk) else {
        return 0;
    };
    let Some(first_dirty_item) = prev.item_sigs.iter().position(|s| s.node_id == target_nid) else {
        return 0;
    };
    let mut p = 0usize;
    for (idx, rec) in prev.page_records.iter().enumerate() {
        if rec.first_item_idx.is_some_and(|fi| fi <= first_dirty_item) {
            p = idx;
        }
    }
    if p > 0
        && let Some(rec) = prev.page_records.get(p)
        && rec.first_item_idx == Some(first_dirty_item)
        && prev.page_records.get(p - 1).is_some_and(|prev_rec| {
            !prev_rec.ended_by_explicit_break && prev_rec.section_index == rec.section_index
        })
    {
        p -= 1;
    }
    while p > 0 {
        let rec = &prev.page_records[p];
        let safe = rec.first_item_idx.is_some()
            && !rec.starts_mid_item
            && !rec.starts_on_toc_synth
            && !rec.has_committed_bands
            && !rec.is_blank_filler
            && rec.wrap_obstacles_entry_empty
            && !rec.receives_fn_overflow_from_prev
            && (!rec.is_continuous_balanced_section || rec.is_first_page_of_section)
            && !is_section_continuous_balanced(rec.section_index, section_specs, compat);
        if safe {
            break;
        }
        p -= 1;
    }
    p
}

pub(super) fn collect_spliced_para_ids_on_page(pg: &PageLayout, out: &mut BTreeSet<NodeId>) {
    let mut paras = Vec::new();
    for col in pg.columns.iter() {
        for blk in col.blocks.iter() {
            collect_para_boxes_in_block(blk, &mut paras);
        }
    }
    for anchor in pg.floating_anchors.iter() {
        if let Some(db) = &anchor.drawing {
            for blk in db.textbox_blocks.iter() {
                collect_para_boxes_in_block(blk, &mut paras);
            }
        }
    }
    for blk in pg.footnotes.iter().chain(pg.endnotes.iter()) {
        collect_para_boxes_in_block(blk, &mut paras);
    }
    for p in paras {
        out.insert(p.paragraph_id);
    }
}

pub(super) fn collect_para_proof_chunks(
    all_chunks: &[(NodeId, Vec<ProofChunkSpec>)],
    pages: &[Arc<PageLayout>],
) -> BTreeMap<NodeId, Vec<ProofChunkSpec>> {
    let mut para_ids = BTreeSet::new();
    for pg in pages {
        collect_spliced_para_ids_on_page(pg, &mut para_ids);
    }
    let mut out = BTreeMap::new();
    for (nid, chunks) in all_chunks {
        if !chunks.is_empty() && para_ids.contains(nid) {
            out.insert(*nid, chunks.clone());
        }
    }
    out
}

pub(super) fn advance_endnote_sections(
    cur_sec: &mut usize,
    target_sec: usize,
    pass: &LayoutPassContext<'_>,
    pending: &mut Vec<i32>,
) {
    while *cur_sec < target_sec {
        let s_idx = *cur_sec;
        if let Some(sec) = pass.sections.get(s_idx)
            && !(sec.is_trailing_empty && sec.spec.break_type == SectionBreakType::Continuous)
        {
            let en_props = pass.note_catalog.resolve_endnote_props(&sec.spec);
            if en_props.pos == crate::notes::EndnotePos::SectEnd && !sec.spec.no_endnote {
                pending.clear();
            }
        }
        *cur_sec += 1;
    }
}

pub(super) fn consume_page_endnote_sites(
    sites: &[(usize, i32)],
    cur_sec: &mut usize,
    pass: &LayoutPassContext<'_>,
    seen: &mut BTreeSet<i32>,
    pending: &mut Vec<i32>,
) {
    for &(site_sec, note_id) in sites {
        advance_endnote_sections(cur_sec, site_sec, pass, pending);
        if seen.insert(note_id) {
            pending.push(note_id);
        }
    }
}

pub(super) fn item_has_floating_anchors(item: &PendingSectionItem) -> bool {
    match item {
        PendingSectionItem::Paragraph { para, .. } => !para.floating_anchors.is_empty(),
        PendingSectionItem::Table { .. } | PendingSectionItem::SubDocument { .. } => false,
    }
}

pub(super) fn collect_element_node_ids(el: &OoxmlElement, out: &mut BTreeSet<NodeId>) {
    out.insert(el.id);
    for child in &el.children {
        if let OoxmlNode::Element(sub) = child {
            collect_element_node_ids(sub, out);
        }
    }
}

pub(super) fn compute_env_digests(inp: EnvDigestInputs<'_>) -> EnvDigests {
    let mut h_shape = Sha256::new();
    h_shape.update(inp.cascade.cache_token());
    h_shape.update(inp.compat.stable_bits().to_le_bytes());
    inp.theme.update_hash(&mut h_shape);
    hash_style_meta(&mut h_shape, inp.style_meta);
    hash_metadata(&mut h_shape, inp.metadata);
    hash_bibliography(&mut h_shape, inp.bibliography);
    hash_layout_options(&mut h_shape, inp.options);
    h_shape.update(inp.markup_catalog.digest.to_le_bytes());
    hash_hyphenation_settings(&mut h_shape, inp.hyphenation);
    hash_measurer_probe(&mut h_shape, inp.measurer);

    let mut h_main_rels = Sha256::new();
    let mut h_hf = Sha256::new();
    let mut h_notes = Sha256::new();

    h_hf.update([u8::from(inp.hf_catalog.even_and_odd_headers)]);
    for rel in inp.pkg.relationships().all() {
        if is_layout_neutral_rel_type(&rel.rel_type) {
            continue;
        }
        let is_hf_rel = rel.owner.as_ref().is_some_and(is_hf_part_id);
        let is_note_rel = rel.owner.as_ref().is_some_and(is_notes_part_id);
        let is_main_rel = rel.owner.as_ref() == Some(inp.main_part_id);
        let target_h = if is_hf_rel {
            &mut h_hf
        } else if is_note_rel {
            &mut h_notes
        } else {
            &mut h_shape
        };
        hash_relationship(target_h, rel);
        if is_main_rel {
            hash_relationship(&mut h_main_rels, rel);
        }
    }

    for (pid, part) in inp.pkg.parts() {
        if pid == inp.main_part_id || is_layout_neutral_sidecar_part(pid) {
            continue;
        }
        let target_h = if is_hf_part_id(pid) {
            &mut h_hf
        } else if is_notes_part_id(pid) {
            &mut h_notes
        } else {
            &mut h_shape
        };
        hash_str(target_h, pid.as_str());
        hash_ooxml_subtree(&part.root, target_h);
    }

    for (pid, bytes) in inp.pkg.raw_parts() {
        hash_str(&mut h_shape, pid.as_str());
        hash_bytes(&mut h_shape, bytes);
    }

    for &cm in inp.custom_mark_refs {
        h_notes.update([u8::from(cm.0)]);
        h_notes.update(cm.1.to_le_bytes());
    }

    let sec_spec_digests = inp
        .section_specs
        .iter()
        .map(|s| hash_section_spec_with_hyphenation(s, inp.hyphenation))
        .collect();
    let mut hf_dep_flags_by_part = BTreeMap::new();
    let mut styleref_targets = StyleRefTargetSet::default();
    for (pid, part) in &inp.hf_catalog.parts {
        let mut flags = (false, false, false);
        for blk in &part.flow_blocks {
            match blk {
                StoryBlock::Paragraph(sp) => scan_hf_elem_deps(
                    &sp.element,
                    &mut flags,
                    &inp.style_meta.aliases,
                    &mut styleref_targets,
                ),
                StoryBlock::Table(tb) => scan_hf_elem_deps(
                    &tb.element,
                    &mut flags,
                    &inp.style_meta.aliases,
                    &mut styleref_targets,
                ),
                StoryBlock::SubDocument { .. } => {}
            }
        }
        hf_dep_flags_by_part.insert(pid.clone(), flags);
    }

    EnvDigests {
        shaping_env_digest: h_shape.finalize().into(),
        hf_parts_digest: h_hf.finalize().into(),
        notes_parts_digest: h_notes.finalize().into(),
        main_rels_digest: h_main_rels.finalize().into(),
        sec_spec_digests,
        section_specs: inp.section_specs.to_vec(),
        hf_dep_flags_by_part,
        styleref_targets,
        hyphenation: inp.hyphenation,
        locked_subdoc_rel_ids: inp.options.locked_subdoc_rel_ids.clone(),
    }
}

pub(super) fn is_hf_part_id(pid: &PartId) -> bool {
    let s = pid.as_str();
    s.contains("/header") || s.contains("/footer")
}

pub(super) fn is_notes_part_id(pid: &PartId) -> bool {
    let s = pid.as_str();
    s.ends_with("/footnotes.xml") || s.ends_with("/endnotes.xml")
}

pub(super) fn record_styleref_instr(
    raw: &str,
    aliases: &BTreeMap<String, String>,
    targets: &mut StyleRefTargetSet,
) {
    if let crate::fields::FieldKind::StyleRef { style_name, .. } =
        crate::fields::parse_field_instruction(raw)
    {
        let key = style_name.trim().to_ascii_lowercase();
        let lookup = if matches!(
            key.as_str(),
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"
        ) {
            format!("heading {key}")
        } else {
            key.clone()
        };
        if let Some(canon) = aliases
            .get(&lookup)
            .or_else(|| aliases.get(&format!("heading{key}")))
        {
            targets.keys.insert(canon.to_ascii_lowercase());
        }
        targets.keys.insert(lookup);
        targets.keys.insert(key);
    } else if raw.to_ascii_uppercase().contains("STYLEREF") {
        targets.opaque = true;
    }
}

pub(super) fn collect_styleref_targets_in_el(
    el: &OoxmlElement,
    aliases: &BTreeMap<String, String>,
    targets: &mut StyleRefTargetSet,
) {
    if el.kind == NodeKind::InstrText {
        record_styleref_instr(&collect_plain_text(el), aliases, targets);
    } else if el.kind == NodeKind::FldSimple
        && let Some(instr) = el.wml_attr("instr")
    {
        record_styleref_instr(instr, aliases, targets);
    }
    for child in &el.children {
        if let OoxmlNode::Element(sub) = child {
            collect_styleref_targets_in_el(sub, aliases, targets);
        }
    }
}

pub(super) fn hf_instr_depends_on_dynamic_refs(upper_instr: &str) -> bool {
    upper_instr.contains("REF")
        || upper_instr.contains("PAGEREF")
        || upper_instr.contains("STYLEREF")
        || upper_instr.contains("TOC")
        || upper_instr.contains("INDEX")
        || upper_instr.contains("CITATION")
}

pub(super) fn scan_hf_instr_deps(
    raw: &str,
    flags: &mut (bool, bool, bool),
    aliases: &BTreeMap<String, String>,
    styleref_targets: &mut StyleRefTargetSet,
) {
    let up = raw.to_ascii_uppercase();
    if up.contains("NUMPAGES") {
        flags.0 = true;
    }
    if up.contains("SECTIONPAGES") {
        flags.1 = true;
    }
    if hf_instr_depends_on_dynamic_refs(&up) {
        flags.2 = true;
    }
    if up.contains("STYLEREF") {
        record_styleref_instr(raw, aliases, styleref_targets);
    }
}

pub(super) fn scan_hf_elem_deps(
    el: &OoxmlElement,
    flags: &mut (bool, bool, bool),
    aliases: &BTreeMap<String, String>,
    styleref_targets: &mut StyleRefTargetSet,
) {
    if matches!(el.kind, NodeKind::InstrText | NodeKind::FldSimple) {
        let raw = collect_plain_text(el);
        scan_hf_instr_deps(&raw, flags, aliases, styleref_targets);
    }
    if el.kind == NodeKind::FldSimple
        && let Some(instr) = el.wml_attr("instr")
    {
        scan_hf_instr_deps(instr, flags, aliases, styleref_targets);
    }
    for child in &el.children {
        if let OoxmlNode::Element(sub) = child {
            scan_hf_elem_deps(sub, flags, aliases, styleref_targets);
        }
    }
}

pub(super) fn collect_plain_text(el: &OoxmlElement) -> String {
    let mut out = String::new();
    for ch in &el.children {
        match ch {
            OoxmlNode::Text(t) => out.push_str(&t.value),
            OoxmlNode::Element(sub) => out.push_str(&collect_plain_text(sub)),
        }
    }
    out
}

pub(super) fn prewalk_with_cache(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    shared: &CachedSharedCatalogs,
    sections: &[crate::section::SectionStorySlice<'_>],
    env: &EnvDigests,
    cache: &mut IncrementalLayoutCache,
    stats: &mut IncrementalLayoutStats,
) -> PrewalkResult {
    let cascade = &shared.cascade;
    let mode = shared.markup_mode;
    let track_comments = matches!(
        mode,
        MarkupViewMode::AllMarkup | MarkupViewMode::SimpleMarkup
    ) && shared.markup_filter.show_comments
        && !shared.markup_catalog.comment_authors.is_empty();
    let mut para_env_h = Sha256::new();
    para_env_h.update(cascade.cache_token());
    para_env_h.update(env.main_rels_digest);
    para_env_h.update([mode as u8]);
    para_env_h.update(shared.markup_filter.fingerprint().to_le_bytes());
    para_env_h.update(shared.markup_catalog.digest.to_le_bytes());
    hash_hyphenation_settings(&mut para_env_h, shared.hyphenation);
    let para_env_digest: [u8; 32] = para_env_h.finalize().into();

    let mut note_ref_blocks = BTreeMap::new();
    let mut dynamic_para_ids = BTreeSet::new();
    let mut doc_styleref_targets = StyleRefTargetSet::default();
    let mut out_sections = Vec::with_capacity(sections.len());
    let mut seen_elem_ids = BTreeSet::new();
    let mut pruned_prewalk_cache = false;
    let mut prewalk_sigs = Vec::new();
    let mut open_comments: Vec<String> = Vec::new();

    for (sec_idx, slice) in sections.iter().enumerate() {
        let mut pre_blocks = Vec::with_capacity(slice.blocks.len());
        for blk in slice.blocks {
            stats.total_blocks += 1;
            match blk {
                StoryBlock::Paragraph(sp) => {
                    seen_elem_ids.insert(sp.element.id);
                    let (ed, fl) = element_digest_cached(&mut cache.element_digests, &sp.element);
                    if fl.has_note_refs {
                        note_ref_blocks.insert(sp.element.id, ed);
                    }
                    if fl.has_dynamic_fields {
                        dynamic_para_ids.insert(sp.element.id);
                    }
                    if fl.has_styleref {
                        collect_styleref_targets_in_el(
                            &sp.element,
                            &shared.style_meta.aliases,
                            &mut doc_styleref_targets,
                        );
                    }
                    let extra_d = hash_para_enclosing_context(sp, &[]);
                    let cached_hit = cache.prewalk_cache.get(&sp.element.id).filter(|entry| {
                        (Arc::ptr_eq(&entry.element, &sp.element) || entry.subtree_digest == ed)
                            && entry.enclosing_sdts_digest == extra_d
                            && entry.para_env_digest == para_env_digest
                            && entry.incoming_open_comments == open_comments
                    });
                    if let Some(entry) = cached_hit {
                        stats.reused_prewalk_blocks += 1;
                        if track_comments {
                            open_comments = entry.outgoing_open_comments.clone();
                        }
                        let sig_d =
                            prewalk_sig_digest(ed, sp, &entry.prewalked.walked.comment_spans);
                        prewalk_sigs.push((sec_idx, sp.element.id, sig_d));
                        pre_blocks.push(PrewalkedBlock::Paragraph(Arc::clone(&entry.prewalked)));
                        continue;
                    }
                    stats.rebuilt_prewalk_blocks += 1;
                    let incoming_snap = if track_comments {
                        open_comments.clone()
                    } else {
                        Vec::new()
                    };
                    let effective_p_pr = effective_p_pr_for_mode(sp.p_pr.as_deref(), mode);
                    let style_id = effective_p_pr
                        .and_then(|p| find_wml_child(p, "pStyle"))
                        .and_then(|s| wml_attr(s, "val"));
                    let para_style = cascade.resolve_paragraph_for_markup_mode(
                        style_id,
                        sp.p_pr.as_deref(),
                        None,
                        mode,
                    );
                    let enclosing_block_rev = sp
                        .enclosing_block_rev
                        .as_ref()
                        .map(|(k, a)| (*k, a.as_deref()));
                    let walked = walk_paragraph_inlines_for_story(
                        pkg,
                        cascade,
                        &para_style,
                        sp,
                        MarkupWalkOptions {
                            mode,
                            filter: &shared.markup_filter,
                            catalog: Some(&shared.markup_catalog),
                            enclosing_block_rev,
                            block_allow_del_text: sp.block_allow_del_text,
                        },
                        &mut open_comments,
                    );
                    let outgoing_snap = if track_comments {
                        open_comments.clone()
                    } else {
                        Vec::new()
                    };
                    let outline_level = extract_outline_level(effective_p_pr);
                    let sig_d = prewalk_sig_digest(ed, sp, &walked.comment_spans);
                    prewalk_sigs.push((sec_idx, sp.element.id, sig_d));
                    let pre = Arc::new(PrewalkedParagraph {
                        story: sp.clone(),
                        para_style,
                        walked,
                        outline_level,
                    });
                    if cache.prewalk_cache.len() >= MAX_PREWALK_CACHE && !pruned_prewalk_cache {
                        pruned_prewalk_cache = true;
                        cache.prewalk_cache.retain(|k, _| seen_elem_ids.contains(k));
                    }
                    if cache.prewalk_cache.len() < MAX_PREWALK_CACHE
                        || cache.prewalk_cache.contains_key(&sp.element.id)
                    {
                        cache.prewalk_cache.insert(
                            sp.element.id,
                            CachedPrewalkEntry {
                                element: Arc::clone(&sp.element),
                                subtree_digest: ed,
                                enclosing_sdts_digest: extra_d,
                                para_env_digest,
                                incoming_open_comments: incoming_snap,
                                outgoing_open_comments: outgoing_snap,
                                prewalked: Arc::clone(&pre),
                            },
                        );
                    }
                    pre_blocks.push(PrewalkedBlock::Paragraph(pre));
                }
                StoryBlock::Table(tbl) => {
                    seen_elem_ids.insert(tbl.element.id);
                    let (ed, fl) = element_digest_cached(&mut cache.element_digests, &tbl.element);
                    let sig_d = prewalk_table_sig_digest(ed, tbl);
                    prewalk_sigs.push((sec_idx, tbl.element.id, sig_d));
                    if fl.has_note_refs {
                        note_ref_blocks.insert(tbl.element.id, ed);
                    }
                    if fl.has_dynamic_fields {
                        collect_element_node_ids(&tbl.element, &mut dynamic_para_ids);
                    }
                    if fl.has_styleref {
                        collect_styleref_targets_in_el(
                            &tbl.element,
                            &shared.style_meta.aliases,
                            &mut doc_styleref_targets,
                        );
                    }
                    pre_blocks.push(PrewalkedBlock::Table(tbl.clone()));
                }
                StoryBlock::SubDocument {
                    node_id,
                    rel_id,
                    target_path,
                } => {
                    seen_elem_ids.insert(*node_id);
                    let resolved_target = if target_path.is_empty() {
                        resolve_subdoc_target_from_pkg(pkg, part_id, rel_id)
                    } else {
                        target_path.clone()
                    };
                    let locked = env.locked_subdoc_rel_ids.contains(rel_id.as_str());
                    let mut h_sig = Sha256::new();
                    hash_str(&mut h_sig, rel_id);
                    hash_str(&mut h_sig, &resolved_target);
                    h_sig.update([u8::from(locked)]);
                    prewalk_sigs.push((sec_idx, *node_id, h_sig.finalize().into()));
                    pre_blocks.push(PrewalkedBlock::SubDocument(Arc::new(
                        PrewalkedSubDocument {
                            part_id: part_id.clone(),
                            node_id: *node_id,
                            rel_id: rel_id.clone(),
                            target_path: resolved_target,
                            locked,
                        },
                    )));
                }
            }
        }
        out_sections.push(PrewalkedSection {
            section_index: sec_idx,
            spec: slice.spec.clone(),
            is_trailing_empty: slice.is_trailing_empty,
            blocks: pre_blocks,
        });
    }

    if !pruned_prewalk_cache && cache.prewalk_cache.len() >= MAX_PREWALK_CACHE {
        cache.prewalk_cache.retain(|k, _| seen_elem_ids.contains(k));
    }
    if cache.element_digests.len() >= MAX_ELEMENT_DIGEST_CACHE {
        cache
            .element_digests
            .retain(|k, _| seen_elem_ids.contains(k));
    }
    PrewalkResult {
        sections: out_sections,
        note_ref_blocks,
        dynamic_para_ids,
        doc_styleref_targets,
        prewalk_sigs,
    }
}
