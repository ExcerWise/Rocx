use super::{
    ActiveColumnPage, Arc, BTreeMap, BTreeSet, BlockBox, BlockScanFlags, BuiltParagraphLines,
    CachedElementDigest, ConvergedLayoutState, Digest, DocumentFieldDeps, FieldSettlementState,
    InlineSpacerKind, ItemSigRecord, LayoutError, LayoutPassContext, NodeId, NodeKind,
    OoxmlElement, OoxmlNode, PageLayout, PageMarginOracle, PageRecord, ParagraphBox,
    PendingSectionItem, PreItemCheckpoint, SdtKind, SdtMetadata, SectionSpec, Sha256,
    SingleBlockReuseRecord, SingleBlockSettlementDelta, VerticalCursorState,
    append_unique_cited_tags, border_group_matches, collect_plain_text, compute_opt_para_sig,
    hash_opt_str, hash_str, initial_vertical_col_x, is_section_continuous_balanced,
    should_collapse_contextual,
};

pub(super) fn dynamic_relative_order_converged(
    prev: &FieldSettlementState,
    curr: &FieldSettlementState,
    dynamic_para_ids: &BTreeSet<NodeId>,
) -> bool {
    if prev.paragraph_order == curr.paragraph_order || curr.bookmarks.is_empty() {
        return true;
    }
    for dyn_id in dynamic_para_ids {
        let Some(&curr_dyn_ord) = curr.paragraph_order.get(dyn_id) else {
            continue;
        };
        let Some(&prev_dyn_ord) = prev.paragraph_order.get(dyn_id) else {
            return false;
        };
        for bm in curr.bookmarks.values() {
            let Some(&curr_bm_ord) = curr.paragraph_order.get(&bm.paragraph_id) else {
                continue;
            };
            let Some(&prev_bm_ord) = prev.paragraph_order.get(&bm.paragraph_id) else {
                return false;
            };
            if prev_bm_ord.cmp(&prev_dyn_ord) != curr_bm_ord.cmp(&curr_dyn_ord) {
                return false;
            }
        }
    }
    true
}

pub(super) fn settlement_converged_for_dynamic(
    prev: &FieldSettlementState,
    curr: &FieldSettlementState,
    dynamic_para_ids: &BTreeSet<NodeId>,
    deps: DocumentFieldDeps,
) -> bool {
    prev.total_pages == curr.total_pages
        && prev.bookmarks == curr.bookmarks
        && prev.blocked_ref_bookmarks == curr.blocked_ref_bookmarks
        && prev.toc_entries == curr.toc_entries
        && prev.caption_entries == curr.caption_entries
        && prev.index_entries == curr.index_entries
        && (!deps.has_toa || prev.ta_entries == curr.ta_entries)
        && prev.set_variables == curr.set_variables
        && (!deps.has_word_char_stats
            || (prev.total_words == curr.total_words && prev.total_chars == curr.total_chars))
        && prev.cited_tags == curr.cited_tags
        && dynamic_para_ids
            .iter()
            .all(|nid| prev.paragraph_pages.get(nid) == curr.paragraph_pages.get(nid))
        && dynamic_relative_order_converged(prev, curr, dynamic_para_ids)
}

pub(super) fn element_digest_cached(
    cache: &mut BTreeMap<NodeId, CachedElementDigest>,
    el: &Arc<OoxmlElement>,
) -> ([u8; 32], BlockScanFlags) {
    if let Some(entry) = cache.get(&el.id)
        && Arc::ptr_eq(&entry.element, el)
    {
        return (entry.digest, entry.flags);
    }
    let mut h = Sha256::new();
    let flags = hash_ooxml_subtree(el, &mut h);
    let digest: [u8; 32] = h.finalize().into();
    cache.insert(
        el.id,
        CachedElementDigest {
            element: Arc::clone(el),
            digest,
            flags,
        },
    );
    (digest, flags)
}

pub(super) fn hash_ooxml_subtree(el: &OoxmlElement, h: &mut Sha256) -> BlockScanFlags {
    let mut flags = BlockScanFlags::default();
    if matches!(
        el.kind,
        NodeKind::FldChar | NodeKind::FldSimple | NodeKind::InstrText
    ) {
        flags.has_dynamic_fields = true;
        if let Some(instr_upper) = el
            .wml_attr("instr")
            .map(str::to_ascii_uppercase)
            .or_else(|| {
                let t = collect_plain_text(el);
                (!t.is_empty()).then(|| t.to_ascii_uppercase())
            })
        {
            if instr_upper.contains("STYLEREF") {
                flags.has_styleref = true;
            }
            if instr_upper.contains("NUMWORDS") || instr_upper.contains("NUMCHARS") {
                flags.has_word_char_stats = true;
            }
        }
    }
    if matches!(el.kind, NodeKind::NoteReference | NodeKind::NoteRef) {
        flags.has_note_refs = true;
    }
    h.update([el.kind as u8]);
    h.update(el.id.0.to_le_bytes());
    hash_str(h, el.namespace.as_str());
    hash_str(h, el.local_name.as_ref());
    h.update((el.attributes.len() as u64).to_le_bytes());
    for attr in el.attributes.iter() {
        hash_str(h, attr.namespace.as_str());
        hash_str(h, attr.local_name.as_ref());
        hash_str(h, attr.value.as_ref());
    }
    h.update((el.children.len() as u64).to_le_bytes());
    for child in el.children.iter() {
        match child {
            OoxmlNode::Text(t) => {
                h.update([0]);
                hash_str(h, t.value.as_ref());
            }
            OoxmlNode::Element(sub) => {
                h.update([1]);
                let sub_f = hash_ooxml_subtree(sub, h);
                flags.has_dynamic_fields |= sub_f.has_dynamic_fields;
                flags.has_note_refs |= sub_f.has_note_refs;
                flags.has_styleref |= sub_f.has_styleref;
                flags.has_word_char_stats |= sub_f.has_word_char_stats;
            }
        }
    }
    flags
}

pub(super) fn hash_enclosing_sdts(sdts: &[SdtMetadata]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update((sdts.len() as u64).to_le_bytes());
    for sdt in sdts {
        h.update(sdt.node_id.0.to_le_bytes());
        hash_opt_str(&mut h, sdt.alias.as_deref());
        hash_opt_str(&mut h, sdt.tag.as_deref());
        h.update([
            u8::from(sdt.showing_placeholder),
            u8::from(sdt.is_form_eligible),
            u8::from(sdt.block_has_picture),
        ]);
        hash_opt_str(&mut h, sdt.block_full_text.as_deref());
        h.update([match sdt.form_props.lock {
            rocx_store::ContentControlLock::Unlocked => 0,
            rocx_store::ContentControlLock::ContentLocked => 1,
            rocx_store::ContentControlLock::SdtLocked => 2,
            rocx_store::ContentControlLock::SdtContentLocked => 3,
        }]);
        hash_opt_str(&mut h, sdt.form_props.placeholder.as_deref());
        h.update([u8::from(sdt.form_props.required)]);
        match sdt.form_props.tab_index {
            None => h.update([0]),
            Some(t) => {
                h.update([1]);
                h.update(t.to_le_bytes());
            }
        }
        hash_form_validation_rule(&mut h, sdt.form_props.validation.as_ref());
        match &sdt.kind {
            SdtKind::PlainText => h.update([0]),
            SdtKind::RichText => h.update([1]),
            SdtKind::Checkbox { checked, glyph } => {
                h.update([2, u8::from(*checked)]);
                h.update((*glyph as u32).to_le_bytes());
            }
            SdtKind::Date { full_date, format } => {
                h.update([3]);
                hash_opt_str(&mut h, full_date.as_deref());
                hash_opt_str(&mut h, format.as_deref());
            }
            SdtKind::Dropdown {
                combo_box,
                display_text,
                items,
            } => {
                h.update([4, u8::from(*combo_box)]);
                hash_opt_str(&mut h, display_text.as_deref());
                h.update((items.len() as u64).to_le_bytes());
                for (disp, val) in items {
                    h.update((disp.len() as u64).to_le_bytes());
                    h.update(disp.as_bytes());
                    h.update((val.len() as u64).to_le_bytes());
                    h.update(val.as_bytes());
                }
            }
            SdtKind::Picture => h.update([5]),
            SdtKind::Group => h.update([6]),
            SdtKind::Equation => h.update([7]),
            SdtKind::Citation => h.update([8]),
            SdtKind::Bibliography => h.update([9]),
            SdtKind::DocPartObj => h.update([10]),
            SdtKind::DocPartList => h.update([11]),
            SdtKind::RepeatingSection => h.update([12]),
            SdtKind::RepeatingSectionItem => h.update([13]),
        }
    }
    h.finalize().into()
}

pub(super) fn hash_form_validation_rule(
    h: &mut Sha256,
    rule: Option<&rocx_contracts::FormValidationRule>,
) {
    let Some(rule) = rule else {
        h.update([0]);
        return;
    };
    match rule {
        rocx_contracts::FormValidationRule::None => h.update([1]),
        rocx_contracts::FormValidationRule::Email => h.update([2]),
        rocx_contracts::FormValidationRule::Phone => h.update([3]),
        rocx_contracts::FormValidationRule::PostalCode(c) => {
            h.update([7]);
            h.update(c.details().0.as_bytes());
        }
        rocx_contracts::FormValidationRule::ZipCode => h.update([4]),
        rocx_contracts::FormValidationRule::NumberRange { min, max } => {
            h.update([5]);
            for v in [min, max] {
                match v {
                    None => h.update([0]),
                    Some(n) => {
                        h.update([1]);
                        h.update(n.to_bits().to_le_bytes());
                    }
                }
            }
        }
        rocx_contracts::FormValidationRule::Regex { pattern, message } => {
            h.update([6]);
            h.update((pattern.len() as u64).to_le_bytes());
            h.update(pattern.as_bytes());
            hash_opt_str(h, message.as_deref());
        }
    }
}

pub(super) fn compute_dirty_item_bounds(
    curr: &[ItemSigRecord],
    prev: &[ItemSigRecord],
) -> (usize, usize) {
    let min_len = curr.len().min(prev.len());
    let mut first_diff = min_len;
    for idx in 0..min_len {
        if curr[idx] != prev[idx] {
            first_diff = idx;
            break;
        }
    }
    if first_diff == min_len && curr.len() == prev.len() {
        return (curr.len(), 0);
    }
    // Include predecessor item for keepNext/contextualSpacing/pBdr coupling.
    let eff_first = first_diff.saturating_sub(1);

    let mut common_suffix = 0usize;
    while common_suffix < curr.len().saturating_sub(first_diff)
        && common_suffix < prev.len().saturating_sub(first_diff)
    {
        let ci = curr.len() - 1 - common_suffix;
        let pi = prev.len() - 1 - common_suffix;
        if curr[ci] == prev[pi] {
            common_suffix += 1;
        } else {
            break;
        }
    }
    // Include one neighbor past the changed span so next_para / border transitions converge cleanly.
    let raw_last = curr.len().saturating_sub(common_suffix);
    let eff_last = raw_last.min(curr.len().saturating_sub(1));
    (eff_first, eff_last)
}

pub(super) fn choose_safe_prefix_skip_page(
    prev: &ConvergedLayoutState,
    first_dirty_item: usize,
    items: &[PendingSectionItem],
    pass: &LayoutPassContext<'_>,
) -> usize {
    let mut p = 0usize;
    for (idx, rec) in prev.page_records.iter().enumerate() {
        if rec.first_item_idx.is_some_and(|fi| fi <= first_dirty_item) {
            p = idx;
        }
    }
    // Walk backwards if dirty item is at the top of page p after a flow break so shrink can pull back onto p - 1.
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
        let Some(fi) = rec.first_item_idx else {
            p -= 1;
            continue;
        };
        let sec_ok = items
            .get(fi)
            .is_some_and(|it| item_section_index(it) == rec.section_index);
        let safe = sec_ok
            && !rec.starts_mid_item
            && !rec.starts_on_toc_synth
            && !rec.has_committed_bands
            && !rec.is_blank_filler
            && rec.wrap_obstacles_entry_empty
            && !rec.receives_fn_overflow_from_prev
            && (!rec.is_continuous_balanced_section || rec.is_first_page_of_section)
            && !is_section_continuous_balanced(
                rec.section_index,
                pass.section_specs,
                pass.read.compat,
            );
        if safe {
            break;
        }
        p -= 1;
    }
    p
}

pub(super) const fn item_section_index(it: &PendingSectionItem) -> usize {
    match it {
        PendingSectionItem::Paragraph { section_index, .. }
        | PendingSectionItem::Table { section_index, .. }
        | PendingSectionItem::SubDocument { section_index, .. } => *section_index,
    }
}

pub(super) fn is_ap_clean_fresh_page_top(ap: &ActiveColumnPage) -> bool {
    ap.cur_col_idx == 0
        && ap.col_blocks.iter().all(Vec::is_empty)
        && ap.committed_bands.is_empty()
        && !ap.is_blank_filler
        && ap.floating_anchors.is_empty()
        && ap.wrap_obstacles.is_empty()
        && ap.drop_cap_min_clear_y.is_none()
        && !ap.drop_cap_pair_active
        && ap.footnotes.is_empty()
        && ap.endnotes.is_empty()
        && ap.note_separators.is_empty()
        && ap.note_separator_blocks.is_empty()
        && ap.last_para_in_col.is_none()
}

pub(super) fn make_stub_active_page(
    rec: &PageRecord,
    pg: &PageLayout,
    pass: &LayoutPassContext<'_>,
) -> ActiveColumnPage {
    let spec = pass
        .section_specs
        .get(rec.section_index)
        .cloned()
        .unwrap_or_else(|| SectionSpec::single_col_for_fragment(pg.width_pt));
    let num_cols = spec.columns.len().max(1);
    let mut ap = ActiveColumnPage::new_virtual(spec);
    ap.page_index = rec.page_index;
    ap.display_page_number = rec.display_page_number;
    ap.formatted_page_number = Arc::clone(&rec.formatted_page_number);
    ap.section_index = rec.section_index;
    ap.active_band_section_index = rec.active_band_section_index;
    ap.col_section_indices = vec![rec.active_band_section_index; num_cols];
    ap.section_page_index = rec.section_page_index;
    ap.is_blank_filler = rec.is_blank_filler;
    ap.footnotes = pg.footnotes.to_vec();
    ap.endnotes = pg.endnotes.to_vec();
    ap.note_separators = pg.note_separators.to_vec();
    ap.note_separator_blocks = pg.note_separator_blocks.to_vec();
    ap.receives_fn_overflow_from_prev = rec.receives_fn_overflow_from_prev;
    ap
}

pub(super) fn make_stub_active_page_from_record(
    rec: &PageRecord,
    pg: &PageLayout,
) -> ActiveColumnPage {
    let mut spec = SectionSpec::single_col_for_fragment(pg.width_pt);
    spec.height_pt = pg.height_pt;
    let mut ap = ActiveColumnPage::new_virtual(spec);
    ap.page_index = rec.page_index;
    ap.display_page_number = rec.display_page_number;
    ap.formatted_page_number = Arc::clone(&rec.formatted_page_number);
    ap.section_index = rec.section_index;
    ap.active_band_section_index = rec.active_band_section_index;
    ap.section_page_index = rec.section_page_index;
    ap.is_blank_filler = rec.is_blank_filler;
    ap.footnotes = pg.footnotes.to_vec();
    ap.endnotes = pg.endnotes.to_vec();
    ap.note_separators = pg.note_separators.to_vec();
    ap.note_separator_blocks = pg.note_separator_blocks.to_vec();
    ap.receives_fn_overflow_from_prev = rec.receives_fn_overflow_from_prev;
    ap
}

pub(super) fn make_fresh_entry_active_page(
    rec: &PageRecord,
    pass: &LayoutPassContext<'_>,
    oracle: PageMarginOracle<'_>,
) -> Result<ActiveColumnPage, LayoutError> {
    let raw_spec = pass
        .section_specs
        .get(rec.section_index)
        .cloned()
        .unwrap_or_else(|| SectionSpec::single_col_for_fragment(612.0));
    let num_cols = raw_spec.columns.len().max(1);
    let mut ap = ActiveColumnPage::new_virtual(raw_spec);
    ap.page_index = rec.page_index;
    ap.display_page_number = rec.display_page_number;
    ap.formatted_page_number = Arc::clone(&rec.formatted_page_number);
    ap.section_index = rec.section_index;
    ap.active_band_section_index = rec.section_index;
    ap.col_section_indices = vec![rec.section_index; num_cols];
    ap.section_page_index = rec.section_page_index;
    ap.is_blank_filler = rec.is_blank_filler;
    let res = oracle.resolve_open_margins(
        &ap.raw_spec,
        rec.section_index,
        rec.page_index,
        rec.section_page_index,
        rec.display_page_number,
        rec.is_blank_filler,
    )?;
    ap.spec.margin_left_pt = res.margin_left_pt;
    ap.spec.margin_right_pt = res.margin_right_pt;
    ap.spec.margin_top_pt = res.effective_top_pt;
    ap.spec.margin_bottom_pt = (ap.spec.height_pt - res.body_bottom_pt).max(0.0);
    ap.raw_eff_top_pt = res.effective_top_pt;
    ap.raw_eff_bottom_pt = res.effective_bottom_pt;
    ap.band_top_pt = res.effective_top_pt;
    ap.cursor_y = res.effective_top_pt;
    ap.cursor_v_x = initial_vertical_col_x(&ap.spec, 0);
    ap.v_band_top_pt = res.effective_top_pt;
    ap.v_band_bottom_pt = res.effective_top_pt;
    ap.last_flow_vertical = false;
    ap.last_vert_stacks_rl = ap.spec.text_direction.stacks_right_to_left();
    ap.wrap_obstacles = res.wrap_obstacles;
    ap.after_explicit_page_break = rec.entry_after_explicit_page_break;
    Ok(ap)
}

pub(super) fn merge_trailing_settlement(
    old_q: usize,
    old_rec: &PageRecord,
    prev_full: &FieldSettlementState,
    prev_body_cited_tags: &[String],
    curr: &mut FieldSettlementState,
) {
    let toc_skip = old_rec.entry_settlement.toc_entries.len();
    if toc_skip <= prev_full.toc_entries.len() {
        curr.toc_entries
            .extend(prev_full.toc_entries[toc_skip..].iter().cloned());
    }
    let cap_skip = old_rec.entry_settlement.caption_entries.len();
    if cap_skip <= prev_full.caption_entries.len() {
        curr.caption_entries
            .extend(prev_full.caption_entries[cap_skip..].iter().cloned());
    }
    let idx_skip = old_rec.entry_settlement.index_entries.len();
    if idx_skip <= prev_full.index_entries.len() {
        curr.index_entries
            .extend(prev_full.index_entries[idx_skip..].iter().cloned());
    }
    let ta_skip = old_rec.entry_settlement.ta_entries.len();
    if ta_skip <= prev_full.ta_entries.len() {
        curr.ta_entries
            .extend(prev_full.ta_entries[ta_skip..].iter().cloned());
    }
    for (k, v) in &prev_full.set_variables {
        if old_rec.entry_settlement.set_variables.get(k) != Some(v) {
            curr.set_variables.insert(k.clone(), v.clone());
        }
    }
    let cite_skip = old_rec.entry_settlement.cited_tags.len();
    if cite_skip <= prev_body_cited_tags.len() {
        append_unique_cited_tags(curr, &prev_body_cited_tags[cite_skip..]);
    }
    for (id, name) in &prev_full.bookmark_id_to_name {
        curr.bookmark_id_to_name
            .entry(id.clone())
            .or_insert_with(|| name.clone());
    }
    for (k, v) in &prev_full.bookmarks {
        if v.page_index >= old_q {
            curr.bookmarks.insert(k.clone(), v.clone());
        } else if v.end_page_index >= old_q
            && let Some(existing) = curr.bookmarks.get_mut(k)
        {
            existing.end_page_index = v.end_page_index;
            existing.end_display_page_number = v.end_display_page_number.clone();
        }
    }
    let mut trailing_orders: Vec<(usize, NodeId)> = Vec::new();
    for (nid, info) in &prev_full.paragraph_pages {
        if info.page_index >= old_q {
            curr.paragraph_pages.insert(*nid, info.clone());
            if let Some(&ord) = prev_full.paragraph_order.get(nid) {
                trailing_orders.push((ord, *nid));
            }
        }
    }
    trailing_orders.sort_by_key(|&(ord, _)| ord);
    for (_, nid) in trailing_orders {
        let next_ord = curr.paragraph_order.len();
        curr.paragraph_order.entry(nid).or_insert(next_ord);
    }
    merge_style_occ_tail(
        &old_rec.entry_settlement.style_occurrences,
        &prev_full.style_occurrences,
        &mut curr.style_occurrences,
    );
    merge_style_occ_tail(
        &old_rec.entry_settlement.style_number_occurrences,
        &prev_full.style_number_occurrences,
        &mut curr.style_number_occurrences,
    );
}

pub(super) fn merge_style_occ_tail(
    entry_map: &BTreeMap<String, Vec<(usize, String)>>,
    full_map: &BTreeMap<String, Vec<(usize, String)>>,
    out_map: &mut BTreeMap<String, Vec<(usize, String)>>,
) {
    for (sid, vec) in full_map {
        let skip = entry_map.get(sid).map_or(0, Vec::len);
        if skip < vec.len() {
            out_map
                .entry(sid.clone())
                .or_default()
                .extend(vec[skip..].iter().cloned());
        }
    }
}

pub(super) fn build_single_block_reuse(
    item_sig: ItemSigRecord,
    item: &PendingSectionItem,
    next_para_opt: Option<&BuiltParagraphLines>,
    ap: &ActiveColumnPage,
    pre_ck: &PreItemCheckpoint,
    block: BlockBox,
    settlement: &FieldSettlementState,
) -> Option<SingleBlockReuseRecord> {
    if pre_ck.drop_cap_state_active
        || ap.drop_cap_min_clear_y.is_some()
        || ap.drop_cap_pair_active
        || next_para_opt.is_some_and(|np| {
            np.para_style.drop_cap.is_some()
                || np.para_style.frame_pr().is_some()
                || np.para_style.has_spec_vanish_mark()
        })
    {
        return None;
    }
    if let PendingSectionItem::Paragraph { para, .. } = item {
        if para.only_page_break
            || para.para_style.drop_cap.is_some()
            || para.para_style.frame_pr().is_some()
            || para.para_style.has_spec_vanish_mark()
            || para.run_in_from_prev_x.is_some()
            || para.reflow.has_section_break
            || para.para_style.page_break_before()
            || !para.floating_anchors.is_empty()
            || para.lines.iter().any(|l| {
                l.ended_by_page_break
                    || l.spacers
                        .iter()
                        .any(|s| s.kind == InlineSpacerKind::ColumnBreak)
            })
        {
            return None;
        }
        if pre_ck.pre_continued_border_para.is_some() {
            return None;
        }
        if let Some(prev_p) = pre_ck.pre_last_para_in_col.as_deref()
            && (should_collapse_contextual(prev_p, para) || border_group_matches(prev_p, para))
        {
            return None;
        }
    }

    let delta = extract_single_block_delta(&block, pre_ck, settlement);
    let col_bottom_pt = ap.spec.height_pt - ap.spec.margin_bottom_pt;
    Some(SingleBlockReuseRecord {
        item_sig,
        page_idx: pre_ck.page_idx,
        col_idx: pre_ck.col_idx,
        entry_cursor_y: pre_ck.cursor_y,
        post_cursor_y: ap.cursor_y,
        entry_vert: pre_ck.vert,
        post_vert: VerticalCursorState::from_page(ap),
        last_para_sig: compute_opt_para_sig(pre_ck.pre_last_para_in_col.as_deref()),
        next_para_sig: compute_opt_para_sig(next_para_opt),
        wrap_obstacles_sig: pre_ck.wrap_obstacles_sig,
        col_bottom_pt,
        entry_after_explicit_page_break: pre_ck.entry_after_explicit_page_break,
        entry_is_even_page: pre_ck.entry_is_even_page,
        block,
        settlement_delta: delta,
    })
}

pub(super) fn collect_style_occ_delta(
    occ_map: &BTreeMap<String, Vec<(usize, String)>>,
    pre_lens: &[(String, usize)],
) -> Vec<(String, usize, String)> {
    let mut out = Vec::new();
    for (key, occs) in occ_map {
        let pre_len = pre_lens
            .iter()
            .find(|(k, _)| k == key)
            .map_or(0, |&(_, len)| len);
        for &(pg_idx, ref txt) in occs.get(pre_len..).unwrap_or(&[]) {
            out.push((key.clone(), pg_idx, txt.clone()));
        }
    }
    out
}

pub(super) fn extract_single_block_delta(
    block: &BlockBox,
    pre_ck: &PreItemCheckpoint,
    settlement: &FieldSettlementState,
) -> SingleBlockSettlementDelta {
    let mut paras = Vec::new();
    collect_para_boxes_in_block(block, &mut paras);
    let mut para_pages = Vec::new();
    let mut ordered_nids: Vec<(usize, NodeId)> = Vec::new();
    for p in paras {
        if let Some(info) = settlement.paragraph_pages.get(&p.paragraph_id) {
            para_pages.push((p.paragraph_id, info.clone()));
        }
        if let Some(&ord) = settlement.paragraph_order.get(&p.paragraph_id) {
            ordered_nids.push((ord, p.paragraph_id));
        }
    }
    ordered_nids.sort_by_key(|&(ord, _)| ord);
    let para_orders = ordered_nids.into_iter().map(|(_, nid)| nid).collect();
    let style_occs =
        collect_style_occ_delta(&settlement.style_occurrences, &pre_ck.pre_style_occ_lens);
    let style_num_occs = collect_style_occ_delta(
        &settlement.style_number_occurrences,
        &pre_ck.pre_style_num_occ_lens,
    );
    SingleBlockSettlementDelta {
        para_pages,
        para_orders,
        style_occs,
        style_num_occs,
        bookmarks: Vec::new(),
        toc_entries: settlement
            .toc_entries
            .get(pre_ck.pre_toc_len..)
            .unwrap_or(&[])
            .to_vec(),
        caption_entries: settlement
            .caption_entries
            .get(pre_ck.pre_caption_len..)
            .unwrap_or(&[])
            .to_vec(),
        index_entries: settlement
            .index_entries
            .get(pre_ck.pre_index_len..)
            .unwrap_or(&[])
            .to_vec(),
        cited_tags: settlement
            .cited_tags
            .get(pre_ck.pre_cited_len..)
            .unwrap_or(&[])
            .to_vec(),
    }
}

pub(super) fn collect_para_boxes_in_block<'a>(blk: &'a BlockBox, out: &mut Vec<&'a ParagraphBox>) {
    match blk {
        BlockBox::Paragraph(p) => {
            out.push(p.as_ref());
            for line in p.lines.iter() {
                for sp in line.spacers.iter() {
                    if let InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                        for tb in db.textbox_blocks.iter() {
                            collect_para_boxes_in_block(tb, out);
                        }
                    }
                }
            }
        }
        BlockBox::Table(t) => {
            for row in t.rows.iter() {
                for cell in row.cells.iter() {
                    for cb in cell.blocks.iter() {
                        collect_para_boxes_in_block(cb, out);
                    }
                }
            }
        }
        BlockBox::SubDocument(_) => {}
    }
}

pub(super) fn apply_single_block_settlement_delta(
    delta: &SingleBlockSettlementDelta,
    settlement: &mut FieldSettlementState,
) {
    for (nid, info) in &delta.para_pages {
        settlement.paragraph_pages.insert(*nid, info.clone());
    }
    for nid in &delta.para_orders {
        let ord = settlement.paragraph_order.len();
        settlement.paragraph_order.entry(*nid).or_insert(ord);
    }
    for (sid, page_idx, txt) in &delta.style_occs {
        settlement
            .style_occurrences
            .entry(sid.clone())
            .or_default()
            .push((*page_idx, txt.clone()));
    }
    for (sid, page_idx, txt) in &delta.style_num_occs {
        settlement
            .style_number_occurrences
            .entry(sid.clone())
            .or_default()
            .push((*page_idx, txt.clone()));
    }
    for (k, v) in &delta.bookmarks {
        settlement.bookmarks.insert(k.clone(), v.clone());
    }
    settlement
        .toc_entries
        .extend(delta.toc_entries.iter().cloned());
    settlement
        .caption_entries
        .extend(delta.caption_entries.iter().cloned());
    settlement
        .index_entries
        .extend(delta.index_entries.iter().cloned());
    append_unique_cited_tags(settlement, &delta.cited_tags);
}
