use super::{
    ActiveColumnPage, Arc, BENEATH_TEXT_GAP_PT, BTreeSet, BlockBox, BorderBox, BorderEdgeKind,
    CompatibilityRule, EndnoteFlushCursor, FieldSettlementState, FnPackTarget, FootnotePassOutcome,
    LayoutError, LayoutPassContext, NOTE_SEP_HEIGHT_PT, NoteRefSite, NoteSettlementSink, OoxmlNode,
    ParagraphPageInfo, ParsedNoteEntry, PassSideOutputs, PendingNoteFrag, ResolvedNoteMarks,
    ResolvedNoteSeparatorLayout, StoryBlock, VecDeque, XmlNamespace, build_note_queue,
    build_note_separator_rule, collect_sites_in_block, endnote_page_window,
    ensure_overflow_page_budget, first_note_unit_height, format_page_number_with_chapter,
    is_continuous_stream_mode, pack_note_queue_into_height, shift_blocks_xy, shift_rect,
    start_new_page_with_oracle, total_note_queue_height,
};

pub(super) fn blocks_max_bottom<'a>(blocks: impl Iterator<Item = &'a BlockBox>) -> f64 {
    blocks
        .map(|b| b.rect().y1)
        .fold(f64::NEG_INFINITY, f64::max)
}

pub(super) fn continuous_content_bottom(ap: &ActiveColumnPage) -> (f64, bool) {
    let has_content = !ap.committed_bands.is_empty()
        || ap.col_blocks.iter().any(|col| !col.is_empty())
        || !ap.footnotes.is_empty()
        || !ap.endnotes.is_empty()
        || !ap.note_separators.is_empty();
    let band_meta_max = ap
        .committed_bands
        .iter()
        .map(|b| b.max_bottom_pt)
        .fold(f64::NEG_INFINITY, f64::max);
    let band_blk_max = blocks_max_bottom(
        ap.committed_bands
            .iter()
            .flat_map(|band| band.col_blocks.iter())
            .flat_map(|col| col.iter()),
    );
    let col_blk_max = blocks_max_bottom(ap.col_blocks.iter().flat_map(|col| col.iter()));
    let note_blk_max = blocks_max_bottom(ap.footnotes.iter().chain(ap.endnotes.iter()));
    let sep_max = ap
        .note_separators
        .iter()
        .map(|s| s.rect.y1)
        .fold(f64::NEG_INFINITY, f64::max);
    let max_y = ap
        .raw_eff_top_pt
        .max(band_meta_max)
        .max(band_blk_max)
        .max(col_blk_max)
        .max(note_blk_max)
        .max(sep_max);
    (max_y, has_content || max_y > ap.raw_eff_top_pt)
}

pub(super) fn flush_continuous_endnotes(
    pass: &LayoutPassContext<'_>,
    ap_mut: &mut ActiveColumnPage,
    queue: &mut VecDeque<PendingNoteFrag>,
    sink: &mut NoteSettlementSink<'_>,
) {
    if queue.is_empty() {
        return;
    }
    let (occupied_bottom, has_prior) = continuous_content_bottom(ap_mut);
    let top_start = if has_prior {
        occupied_bottom + BENEATH_TEXT_GAP_PT
    } else {
        ap_mut.raw_eff_top_pt
    };
    let ap_left = ap_mut.spec.margin_left_pt;
    let ap_w = (ap_mut.spec.width_pt - ap_left - ap_mut.spec.margin_right_pt).max(36.0);
    let (mut placed, _) = pack_note_queue_into_height(
        queue,
        f64::INFINITY,
        ap_left,
        ap_w,
        pass.read.compat,
        true,
        sink,
    );
    if !placed.is_empty() {
        let sep_page_info = ParagraphPageInfo {
            page_index: ap_mut.page_index,
            display_page_number: ap_mut.display_page_number,
            formatted_page_number: ap_mut.formatted_page_number.to_string(),
            section_index: ap_mut.section_index,
            section_page_count: 1,
            page_number_format: ap_mut.raw_spec.pg_num_fmt,
            chapter_prefix: None,
        };
        let sep_h = if let Ok(sep) = resolve_note_separator_layout(
            false,
            false,
            pass,
            ap_left,
            ap_w,
            &sep_page_info,
            &mut PassSideOutputs {
                settlement: sink.settlement,
                proof_chunks: &mut Vec::new(),
                comment_spans: None,
            },
        ) {
            apply_resolved_note_separator(ap_mut, sep, top_start)
        } else {
            ap_mut
                .note_separators
                .push(build_note_separator_rule(ap_left, top_start, ap_w, false));
            NOTE_SEP_HEIGHT_PT
        };
        shift_blocks_xy(&mut placed, 0.0, top_start + sep_h);
        ap_mut.endnotes.extend(placed);
    }
}

pub(super) fn flush_pending_endnotes(
    pass: &LayoutPassContext<'_>,
    pages_in_prog: &mut Vec<ActiveColumnPage>,
    pending_endnotes: &mut Vec<i32>,
    cursor: EndnoteFlushCursor<'_>,
    outputs: &mut PassSideOutputs<'_>,
) -> Result<Vec<String>, LayoutError> {
    let entries: Vec<&ParsedNoteEntry> = pending_endnotes
        .drain(..)
        .filter_map(|id| pass.note_catalog.endnotes.get(&id))
        .collect();
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let last_ap = pages_in_prog.last().expect("at least one page");
    let eff_left = last_ap.spec.margin_left_pt;
    let content_w = (last_ap.spec.width_pt - eff_left - last_ap.spec.margin_right_pt).max(36.0);
    let (_, chap_prefix) = format_page_number_with_chapter(
        last_ap.display_page_number,
        &last_ap.raw_spec,
        last_ap.page_index,
        pass.prev_settlement,
        &pass.read.style_meta.aliases,
    );
    let page_info = ParagraphPageInfo {
        page_index: last_ap.page_index,
        display_page_number: last_ap.display_page_number,
        formatted_page_number: last_ap.formatted_page_number.to_string(),
        section_index: cursor.sec_idx,
        section_page_count: 1,
        page_number_format: last_ap.raw_spec.pg_num_fmt,
        chapter_prefix: chap_prefix,
    };
    let mut queue = build_note_queue(&entries, false, pass, content_w, &page_info, outputs)?;
    if queue.is_empty() {
        return Ok(Vec::new());
    }
    let mut placed_cited = Vec::new();
    if is_continuous_stream_mode(pass.read.options.view_mode) {
        if let Some(ap_mut) = pages_in_prog.first_mut() {
            let mut sink = NoteSettlementSink {
                settlement: outputs.settlement,
                page_cited_tags: Some(&mut placed_cited),
            };
            flush_continuous_endnotes(pass, ap_mut, &mut queue, &mut sink);
        }
        return Ok(placed_cited);
    }

    let fixed_spacing = pass
        .read
        .compat
        .applies(CompatibilityRule::FixedParagraphSpacing);
    let mut is_cont = false;
    let mut overflow_pages = 0usize;
    while !queue.is_empty() {
        let (top_start, avail_bottom, has_existing_content, ap_left, ap_w, sep_page_info) = {
            let cur_ap = pages_in_prog.last_mut().expect("active page");
            let (top_start, avail_bottom, has_existing_content) =
                endnote_page_window(cur_ap, pass.note_catalog);
            let ap_left = cur_ap.spec.margin_left_pt;
            let ap_w = (cur_ap.spec.width_pt - ap_left - cur_ap.spec.margin_right_pt).max(36.0);
            let sep_page_info = ParagraphPageInfo {
                page_index: cur_ap.page_index,
                display_page_number: cur_ap.display_page_number,
                formatted_page_number: cur_ap.formatted_page_number.to_string(),
                section_index: cursor.sec_idx,
                section_page_count: 1,
                page_number_format: cur_ap.raw_spec.pg_num_fmt,
                chapter_prefix: None,
            };
            (
                top_start,
                avail_bottom,
                has_existing_content,
                ap_left,
                ap_w,
                sep_page_info,
            )
        };
        let sep = resolve_note_separator_layout(
            false,
            is_cont,
            pass,
            ap_left,
            ap_w,
            &sep_page_info,
            outputs,
        )?;
        let avail = avail_bottom - top_start - sep.height_pt;
        let first_h = first_note_unit_height(&queue);

        if avail < first_h && has_existing_content {
            ensure_overflow_page_budget(overflow_pages)?;
            overflow_pages += 1;
            *cursor.page_num_counter += 1;
            *cursor.sec_page_idx += 1;
            let spec = pass.sections[cursor.sec_idx].spec.clone();
            start_new_page_with_oracle(
                pages_in_prog,
                &spec,
                cursor.sec_idx,
                *cursor.sec_page_idx,
                *cursor.page_num_counter,
                false,
                Some(cursor.oracle),
            )?;
            continue;
        }

        let (mut notice_blocks, notice_h) =
            build_continuation_notice_layout(false, pass, ap_left, ap_w, &sep_page_info, outputs)?;
        let raw_budget = if has_existing_content {
            avail.max(0.0)
        } else {
            avail.max(first_h)
        };
        let will_overflow_page =
            notice_h > 0.0 && total_note_queue_height(&queue, fixed_spacing) > raw_budget + 0.5;
        let pack_budget = if will_overflow_page && has_existing_content {
            (raw_budget - notice_h).max(0.0)
        } else if will_overflow_page {
            (raw_budget - notice_h).max(first_h)
        } else {
            raw_budget
        };
        let mut sink = NoteSettlementSink {
            settlement: outputs.settlement,
            page_cited_tags: Some(&mut placed_cited),
        };
        let (mut placed, mut used_h) = pack_note_queue_into_height(
            &mut queue,
            pack_budget,
            ap_left,
            ap_w,
            pass.read.compat,
            !has_existing_content,
            &mut sink,
        );
        if !placed.is_empty() {
            if !queue.is_empty() && !notice_blocks.is_empty() {
                shift_blocks_xy(&mut notice_blocks, 0.0, used_h);
                placed.extend(notice_blocks);
                used_h += notice_h;
            }
            let _ = used_h;
            let ap_mut = pages_in_prog.last_mut().expect("active page");
            let sep_h = apply_resolved_note_separator(ap_mut, sep, top_start);
            shift_blocks_xy(&mut placed, 0.0, top_start + sep_h);
            ap_mut.endnotes.extend(placed);
            is_cont = true;
        }
        if !queue.is_empty() {
            ensure_overflow_page_budget(overflow_pages)?;
            overflow_pages += 1;
            *cursor.page_num_counter += 1;
            *cursor.sec_page_idx += 1;
            let spec = pass.sections[cursor.sec_idx].spec.clone();
            start_new_page_with_oracle(
                pages_in_prog,
                &spec,
                cursor.sec_idx,
                *cursor.sec_page_idx,
                *cursor.page_num_counter,
                false,
                Some(cursor.oracle),
            )?;
        }
    }
    Ok(placed_cited)
}

pub(super) fn collect_band_body_note_sites(
    col_blocks: &[Vec<BlockBox>],
    col_section_indices: &[usize],
    fallback_sec_idx: usize,
    page_index: usize,
    custom_mark_refs: &BTreeSet<(bool, i32)>,
    sites: &mut Vec<NoteRefSite>,
) {
    for (col_idx, col) in col_blocks.iter().enumerate() {
        let col_sec = col_section_indices
            .get(col_idx)
            .copied()
            .unwrap_or(fallback_sec_idx);
        let mut at_top = true;
        for blk in col {
            collect_sites_in_block(
                blk,
                col_sec,
                page_index,
                col_idx,
                &mut at_top,
                custom_mark_refs,
                sites,
            );
        }
    }
}

pub(super) fn collect_all_body_note_sites(
    pages_in_prog: &[ActiveColumnPage],
    custom_mark_refs: &BTreeSet<(bool, i32)>,
    hooks: Option<&crate::incremental::IncrementalRunHooks<'_>>,
) -> Vec<NoteRefSite> {
    let mut sites = Vec::new();
    for ap in pages_in_prog {
        if ap.is_blank_filler {
            continue;
        }
        if let Some(spliced) = hooks.and_then(|h| h.spliced_page(ap.page_index)) {
            let mut at_top = true;
            for col in spliced.columns.iter() {
                for blk in col.blocks.iter() {
                    collect_sites_in_block(
                        blk,
                        ap.active_band_section_index,
                        ap.page_index,
                        col.column_index,
                        &mut at_top,
                        custom_mark_refs,
                        &mut sites,
                    );
                }
            }
            continue;
        }
        for band in &ap.committed_bands {
            collect_band_body_note_sites(
                &band.col_blocks,
                &band.col_section_indices,
                band.section_index,
                ap.page_index,
                custom_mark_refs,
                &mut sites,
            );
        }
        collect_band_body_note_sites(
            &ap.col_blocks,
            &ap.col_section_indices,
            ap.active_band_section_index,
            ap.page_index,
            custom_mark_refs,
            &mut sites,
        );
    }
    sites
}

pub(super) fn place_continuous_stream_footnotes(
    pass: &LayoutPassContext<'_>,
    pages_in_prog: &mut [ActiveColumnPage],
    body_sites: &[NoteRefSite],
    next_note_marks: ResolvedNoteMarks,
    outputs: &mut PassSideOutputs<'_>,
) -> Result<FootnotePassOutcome, LayoutError> {
    let mut next_fn_neg = pass.fn_negotiation.clone();
    next_fn_neg.page_reserves_pt.clear();
    next_fn_neg.page_max_body_y_pt.clear();
    next_fn_neg.col_reserves_pt.clear();
    next_fn_neg.col_max_body_y_pt.clear();
    next_fn_neg.warm_inherited_pages.clear();
    let Some(ap_mut) = pages_in_prog.first_mut() else {
        return Ok(FootnotePassOutcome {
            next_note_marks,
            next_fn_negotiation: next_fn_neg,
            needs_note_reflow: false,
        });
    };
    let mut seen_ids = BTreeSet::new();
    let mut entries = Vec::new();
    for s in body_sites {
        if s.is_footnote
            && seen_ids.insert(s.note_id)
            && let Some(entry) = pass.note_catalog.footnotes.get(&s.note_id)
        {
            entries.push(entry);
        }
    }
    if entries.is_empty() {
        return Ok(FootnotePassOutcome {
            next_note_marks,
            next_fn_negotiation: next_fn_neg,
            needs_note_reflow: false,
        });
    }
    let eff_l = ap_mut.spec.margin_left_pt;
    let content_w = (ap_mut.spec.width_pt - eff_l - ap_mut.spec.margin_right_pt).max(36.0);
    let page_info = ParagraphPageInfo {
        page_index: ap_mut.page_index,
        display_page_number: ap_mut.display_page_number,
        formatted_page_number: ap_mut.formatted_page_number.to_string(),
        section_index: ap_mut.active_band_section_index,
        section_page_count: 1,
        page_number_format: ap_mut.raw_spec.pg_num_fmt,
        chapter_prefix: None,
    };
    let mut queue = build_note_queue(&entries, true, pass, content_w, &page_info, outputs)?;
    if !queue.is_empty() {
        let (occupied_bottom, has_prior) = continuous_content_bottom(ap_mut);
        let empty_page = !has_prior || occupied_bottom <= ap_mut.raw_eff_top_pt + 0.5;
        let area_top = if empty_page {
            ap_mut.raw_eff_top_pt
        } else {
            occupied_bottom + BENEATH_TEXT_GAP_PT
        };
        let sep = resolve_note_separator_layout(
            true, false, pass, eff_l, content_w, &page_info, outputs,
        )?;
        let mut sink = NoteSettlementSink {
            settlement: outputs.settlement,
            page_cited_tags: None,
        };
        let (mut placed, _) = pack_note_queue_into_height(
            &mut queue,
            f64::INFINITY,
            eff_l,
            content_w,
            pass.read.compat,
            true,
            &mut sink,
        );
        if !placed.is_empty() {
            let sep_h = apply_resolved_note_separator(ap_mut, sep, area_top);
            shift_blocks_xy(&mut placed, 0.0, area_top + sep_h);
            ap_mut.footnotes.extend(placed);
        }
    }
    Ok(FootnotePassOutcome {
        next_note_marks,
        next_fn_negotiation: next_fn_neg,
        needs_note_reflow: false,
    })
}

pub(super) fn is_canonical_bare_separator_entry(entry: &ParsedNoteEntry) -> Option<bool> {
    if entry.blocks.len() != 1 {
        return None;
    }
    let StoryBlock::Paragraph(sp) = &entry.blocks[0] else {
        return None;
    };
    if let Some(p_pr) = &sp.p_pr {
        let has_visual_ppr = p_pr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| {
                c.namespace == XmlNamespace::Wml
                    && matches!(
                        c.local_name.as_ref(),
                        "pBdr" | "shd" | "numPr" | "jc" | "ind" | "pStyle" | "framePr"
                    )
            });
        if has_visual_ppr {
            return None;
        }
    }
    let mut found_sep: Option<bool> = None;
    for child in &sp.element.children {
        let Some(el) = child.as_element() else {
            continue;
        };
        if el.is_wml("pPr") {
            continue;
        }
        if !el.is_wml("r") {
            return None;
        }
        for rc in &el.children {
            let Some(rce) = rc.as_element() else {
                continue;
            };
            if rce.is_wml("rPr") {
                let has_color_or_vanish = rce
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .any(|rp| rp.is_wml("color") || rp.is_wml("vanish"));
                if has_color_or_vanish {
                    return None;
                }
                continue;
            }
            if rce.is_wml("separator") && found_sep.is_none() {
                found_sep = Some(false);
            } else if rce.is_wml("continuationSeparator") && found_sep.is_none() {
                found_sep = Some(true);
            } else {
                return None;
            }
        }
    }
    found_sep
}

pub(super) fn extract_note_separator_borders(blocks: &mut [BlockBox]) -> Vec<BorderBox> {
    let mut rules = Vec::new();
    for blk in blocks {
        if let BlockBox::Paragraph(p_arc) = blk {
            let has_sep = p_arc.lines.iter().any(|l| {
                l.inline_borders
                    .iter()
                    .any(|b| b.edge == BorderEdgeKind::NoteSeparator)
            });
            if !has_sep {
                continue;
            }
            let p = Arc::make_mut(p_arc);
            for line in Arc::make_mut(&mut p.lines) {
                if !line
                    .inline_borders
                    .iter()
                    .any(|b| b.edge == BorderEdgeKind::NoteSeparator)
                {
                    continue;
                }
                let mut kept = Vec::new();
                for b in line.inline_borders.iter() {
                    if b.edge == BorderEdgeKind::NoteSeparator {
                        rules.push(b.clone());
                    } else {
                        kept.push(b.clone());
                    }
                }
                line.inline_borders = Arc::from(kept);
            }
        }
    }
    rules
}

pub(super) fn resolve_note_separator_layout(
    is_footnote: bool,
    is_continuation: bool,
    pass: &LayoutPassContext<'_>,
    eff_l: f64,
    content_w: f64,
    page_info: &ParagraphPageInfo,
    outputs: &mut PassSideOutputs<'_>,
) -> Result<ResolvedNoteSeparatorLayout, LayoutError> {
    let sep_entry = match (is_footnote, is_continuation) {
        (true, false) => pass.note_catalog.footnote_separator.as_ref(),
        (true, true) => pass.note_catalog.footnote_cont_separator.as_ref(),
        (false, false) => pass.note_catalog.endnote_separator.as_ref(),
        (false, true) => pass.note_catalog.endnote_cont_separator.as_ref(),
    };
    let Some(entry) = sep_entry else {
        return Ok(ResolvedNoteSeparatorLayout {
            rules: vec![build_note_separator_rule(
                eff_l,
                0.0,
                content_w,
                is_continuation,
            )],
            blocks: Vec::new(),
            height_pt: NOTE_SEP_HEIGHT_PT,
        });
    };
    if entry.blocks.is_empty() {
        return Ok(ResolvedNoteSeparatorLayout {
            rules: Vec::new(),
            blocks: Vec::new(),
            height_pt: 0.0,
        });
    }
    if let Some(elem_is_cont) = is_canonical_bare_separator_entry(entry) {
        return Ok(ResolvedNoteSeparatorLayout {
            rules: vec![build_note_separator_rule(
                eff_l,
                0.0,
                content_w,
                elem_is_cont,
            )],
            blocks: Vec::new(),
            height_pt: NOTE_SEP_HEIGHT_PT,
        });
    }
    let mut sep_q = build_note_queue(&[entry], is_footnote, pass, content_w, page_info, outputs)?;
    let mut dummy_sink = NoteSettlementSink {
        settlement: outputs.settlement,
        page_cited_tags: None,
    };
    let (mut blocks, used_h) = pack_note_queue_into_height(
        &mut sep_q,
        f64::INFINITY,
        eff_l,
        content_w,
        pass.read.compat,
        true,
        &mut dummy_sink,
    );
    let rules = extract_note_separator_borders(&mut blocks);
    Ok(ResolvedNoteSeparatorLayout {
        rules,
        blocks,
        height_pt: used_h.max(0.0),
    })
}

pub(super) fn apply_resolved_note_separator(
    ap: &mut ActiveColumnPage,
    mut sep: ResolvedNoteSeparatorLayout,
    area_top: f64,
) -> f64 {
    for b in &mut sep.rules {
        b.rect = shift_rect(b.rect, 0.0, area_top);
    }
    ap.note_separators.extend(sep.rules);
    if !sep.blocks.is_empty() {
        shift_blocks_xy(&mut sep.blocks, 0.0, area_top);
        ap.note_separator_blocks.extend(sep.blocks);
    }
    sep.height_pt
}

pub(super) fn build_continuation_notice_layout(
    is_footnote: bool,
    pass: &LayoutPassContext<'_>,
    eff_l: f64,
    content_w: f64,
    page_info: &ParagraphPageInfo,
    outputs: &mut PassSideOutputs<'_>,
) -> Result<(Vec<BlockBox>, f64), LayoutError> {
    let notice = if is_footnote {
        pass.note_catalog.footnote_cont_notice.as_ref()
    } else {
        pass.note_catalog.endnote_cont_notice.as_ref()
    };
    let Some(entry) = notice else {
        return Ok((Vec::new(), 0.0));
    };
    if entry.blocks.is_empty() {
        return Ok((Vec::new(), 0.0));
    }
    let mut q = build_note_queue(&[entry], is_footnote, pass, content_w, page_info, outputs)?;
    let mut dummy_sink = NoteSettlementSink {
        settlement: outputs.settlement,
        page_cited_tags: None,
    };
    let (blocks, used_h) = pack_note_queue_into_height(
        &mut q,
        f64::INFINITY,
        eff_l,
        content_w,
        pass.read.compat,
        true,
        &mut dummy_sink,
    );
    Ok((blocks, used_h.max(0.0)))
}

pub(super) fn pack_page_footnotes_and_record_tags(
    queue: &mut VecDeque<PendingNoteFrag>,
    target: FnPackTarget<'_>,
    settlement: &mut FieldSettlementState,
    hooks: &mut Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> (Vec<BlockBox>, f64) {
    let mut page_fn_tags = Vec::new();
    let (placed, used_h) = if target.force_one {
        let mut sink = NoteSettlementSink {
            settlement,
            page_cited_tags: Some(&mut page_fn_tags),
        };
        pack_note_queue_into_height(
            queue,
            target.avail_h,
            target.eff_l,
            target.content_w,
            target.compat,
            target.force_one,
            &mut sink,
        )
    } else {
        (Vec::new(), 0.0)
    };
    if let Some(h) = hooks.as_deref_mut()
        && !page_fn_tags.is_empty()
    {
        h.record_page_fn_cited_tags(target.p_idx, page_fn_tags);
    }
    (placed, used_h)
}
