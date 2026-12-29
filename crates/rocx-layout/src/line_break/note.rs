use super::{
    ActiveColumnPage, Arc, BENEATH_TEXT_GAP_PT, BTreeSet, BandPackCtx, BandSliceItem, BlockBox,
    BuiltParagraphLines, CompatibilityProfile, CompatibilityRule, FlowBuildContext, FootnotePos,
    LayoutError, LayoutPassContext, LineBox, NOTE_SEP_HEIGHT_PT, NoteCatalog, NoteMarkContext,
    NoteRefSite, NoteSettlementSink, PaginationCursor, ParagraphBorderSuppression, ParagraphBox,
    ParagraphPageInfo, ParsedNoteEntry, PassSideOutputs, PendingNoteFrag, PendingSectionItem, Rect,
    SectionSpec, StoryFragmentOpts, VecDeque, VerticalLayoutMode, append_unique_cited_tags,
    band_max_bottom, binary_search_band_cap, border_group_matches,
    build_band_slices_from_final_page, build_paragraph_decorations_with_suppression,
    build_pending_items_for_blocks, collect_sites_in_block, compute_inter_paragraph_gap,
    count_fitting_lines, next_para_continues_border_group, paginate_table_across_pages,
    para_bottom_border_pad_pt, para_top_border_pad_pt, push_unique_tags,
    resolve_sdt_controls_for_fragment, should_collapse_contextual, translate_line_box,
    try_pack_band_columns,
};

pub(super) fn advance_slices_after_col(
    slices: &[BandSliceItem<'_>],
    col_blocks: &[BlockBox],
) -> (usize, usize) {
    let Some(last_blk) = col_blocks.last() else {
        return (0, 0);
    };
    let last_p = match last_blk {
        BlockBox::Paragraph(last_p) => last_p,
        BlockBox::SubDocument(last_s) => {
            if let Some(pos) = slices.iter().position(|s| match s {
                BandSliceItem::SubDocument(sd) => sd.node_id == last_s.node_id,
                BandSliceItem::Paragraph { .. } | BandSliceItem::Table(_) => false,
            }) {
                return (pos + 1, 0);
            }
            return (0, 0);
        }
        BlockBox::Table(_) => return (0, 0),
    };
    let Some(pos) = slices.iter().position(|s| match s {
        BandSliceItem::Paragraph { para } => para.paragraph_id == last_p.paragraph_id,
        BandSliceItem::Table(_) | BandSliceItem::SubDocument(_) => false,
    }) else {
        return (0, 0);
    };
    let BandSliceItem::Paragraph { para: src_p } = &slices[pos] else {
        return (pos + 1, 0);
    };
    if let Some(last_placed_line) = last_p.lines.last()
        && let Some(rel_idx) = src_p
            .lines
            .iter()
            .position(|l| l.line_index == last_placed_line.line_index)
        && rel_idx + 1 < src_p.lines.len()
    {
        return (pos, rel_idx + 1);
    }
    (pos + 1, 0)
}

pub(super) fn balance_continuous_section_band(
    pages_in_prog: &mut [ActiveColumnPage],
    sec_items: &[PendingSectionItem],
    compat: &CompatibilityProfile,
    fixed_spacing: bool,
    collect_tc: bool,
) -> Result<(), LayoutError> {
    let Some(ap) = pages_in_prog.last_mut() else {
        return Ok(());
    };
    let num_cols = ap.spec.columns.len();
    if num_cols <= 1 {
        return Ok(());
    }
    let nat_bottom = band_max_bottom(ap);
    let max_allowed = (ap.spec.height_pt - ap.spec.margin_bottom_pt).min(nat_bottom);
    if max_allowed <= ap.band_top_pt + 1.0 {
        return Ok(());
    }
    let Some((mut rem_slices, has_tables)) = build_band_slices_from_final_page(ap, sec_items)
    else {
        return Ok(());
    };
    let pack_ctx = BandPackCtx {
        compat,
        fixed_spacing,
        collect_tc,
    };

    if has_tables {
        if let Some((_, best_cols)) =
            binary_search_band_cap(&rem_slices, ap, 0, ap.band_top_pt, max_allowed, pack_ctx)
        {
            ap.col_blocks = best_cols;
        }
        return Ok(());
    }

    let mut balanced_cols = vec![Vec::new(); num_cols];
    for (c_idx, dst_col) in balanced_cols
        .iter_mut()
        .enumerate()
        .take(num_cols.saturating_sub(1))
    {
        if rem_slices.is_empty() {
            break;
        }
        let Some((_, packed)) = binary_search_band_cap(
            &rem_slices,
            ap,
            c_idx,
            ap.band_top_pt,
            max_allowed,
            pack_ctx,
        ) else {
            return Ok(());
        };
        let col_vec = packed.get(c_idx).cloned().unwrap_or_default();
        let (consume, line_off) = advance_slices_after_col(&rem_slices, &col_vec);
        *dst_col = col_vec;
        if consume >= rem_slices.len() {
            rem_slices.clear();
        } else if line_off > 0 {
            rem_slices.drain(0..consume);
            if let Some(BandSliceItem::Paragraph { para }) = rem_slices.first_mut() {
                let mut sliced = para.as_ref().clone();
                sliced.lines = sliced.lines[line_off..].to_vec();
                *para = Arc::new(sliced);
            }
        } else {
            rem_slices.drain(0..consume);
        }
    }
    if !rem_slices.is_empty() {
        let page_bottom = (ap.spec.height_pt - ap.spec.margin_bottom_pt).max(max_allowed);
        let tail_cols = try_pack_band_columns(&rem_slices, ap, num_cols - 1, max_allowed, pack_ctx)
            .or_else(|| {
                try_pack_band_columns(&rem_slices, ap, num_cols - 1, page_bottom, pack_ctx)
            });
        let Some(tail_cols) = tail_cols else {
            return Ok(());
        };
        balanced_cols[num_cols - 1] = tail_cols.into_iter().nth(num_cols - 1).unwrap_or_default();
    }
    ap.col_blocks = balanced_cols;
    Ok(())
}

pub(super) fn collect_band_endnote_sites(
    col_blocks: &[Vec<BlockBox>],
    col_section_indices: &[usize],
    fallback_sec_idx: usize,
    target_sec_idx: usize,
    page_index: usize,
    custom_mark_refs: &BTreeSet<(bool, i32)>,
    sites: &mut Vec<NoteRefSite>,
) {
    for (col_idx, col) in col_blocks.iter().enumerate() {
        let col_sec = col_section_indices
            .get(col_idx)
            .copied()
            .unwrap_or(fallback_sec_idx);
        if col_sec != target_sec_idx {
            continue;
        }
        let mut top = true;
        for blk in col {
            collect_sites_in_block(
                blk,
                target_sec_idx,
                page_index,
                col_idx,
                &mut top,
                custom_mark_refs,
                sites,
            );
        }
    }
}

pub(super) fn collect_endnotes_from_pages(
    pages: &[ActiveColumnPage],
    sec_idx: usize,
    custom_mark_refs: &BTreeSet<(bool, i32)>,
    seen_endnotes: &mut BTreeSet<i32>,
    pending_endnotes: &mut Vec<i32>,
) {
    let mut sites = Vec::new();
    for ap in pages {
        if ap.is_blank_filler {
            continue;
        }
        for band in &ap.committed_bands {
            collect_band_endnote_sites(
                &band.col_blocks,
                &band.col_section_indices,
                band.section_index,
                sec_idx,
                ap.page_index,
                custom_mark_refs,
                &mut sites,
            );
        }
        collect_band_endnote_sites(
            &ap.col_blocks,
            &ap.col_section_indices,
            ap.active_band_section_index,
            sec_idx,
            ap.page_index,
            custom_mark_refs,
            &mut sites,
        );
    }
    for s in sites {
        if !s.is_footnote && seen_endnotes.insert(s.note_id) {
            pending_endnotes.push(s.note_id);
        }
    }
}

pub(crate) fn collect_page_all_endnote_sites(
    ap: &ActiveColumnPage,
    custom_mark_refs: &BTreeSet<(bool, i32)>,
) -> Vec<(usize, i32)> {
    if ap.is_blank_filler {
        return Vec::new();
    }
    let mut out = Vec::new();
    for band in &ap.committed_bands {
        collect_band_all_endnotes(
            &band.col_blocks,
            &band.col_section_indices,
            band.section_index,
            ap.page_index,
            custom_mark_refs,
            &mut out,
        );
    }
    collect_band_all_endnotes(
        &ap.col_blocks,
        &ap.col_section_indices,
        ap.active_band_section_index,
        ap.page_index,
        custom_mark_refs,
        &mut out,
    );
    out
}

pub(super) fn collect_band_all_endnotes(
    col_blocks: &[Vec<BlockBox>],
    col_section_indices: &[usize],
    fallback_sec_idx: usize,
    page_index: usize,
    custom_mark_refs: &BTreeSet<(bool, i32)>,
    out: &mut Vec<(usize, i32)>,
) {
    let mut sites = Vec::new();
    for (col_idx, col) in col_blocks.iter().enumerate() {
        let col_sec = col_section_indices
            .get(col_idx)
            .copied()
            .unwrap_or(fallback_sec_idx);
        let mut top = true;
        for blk in col {
            collect_sites_in_block(
                blk,
                col_sec,
                page_index,
                col_idx,
                &mut top,
                custom_mark_refs,
                &mut sites,
            );
        }
    }
    for s in sites {
        if !s.is_footnote {
            out.push((s.section_index, s.note_id));
        }
    }
}

pub(super) fn record_note_cited_tags(sink: &mut NoteSettlementSink<'_>, tags: &[String]) {
    append_unique_cited_tags(sink.settlement, tags);
    if let Some(page_tags) = sink.page_cited_tags.as_deref_mut() {
        push_unique_tags(page_tags, tags);
    }
}

pub(super) fn record_note_table_citations(
    sink: &mut NoteSettlementSink<'_>,
    table: &crate::table::PreparedTable,
) {
    if let Some(page_tags) = sink.page_cited_tags.as_deref_mut() {
        table.collect_citation_tags(page_tags);
    }
}

pub(super) fn build_note_queue(
    entries: &[&ParsedNoteEntry],
    is_footnote: bool,
    pass: &LayoutPassContext<'_>,
    col_width: f64,
    page_info: &ParagraphPageInfo,
    outputs: &mut PassSideOutputs<'_>,
) -> Result<VecDeque<PendingNoteFrag>, LayoutError> {
    let mut queue = VecDeque::new();
    let mut env = FlowBuildContext {
        read: pass.read,
        proof_chunks: outputs.proof_chunks,
        comment_spans: outputs.comment_spans.as_deref_mut(),
    };
    for entry in entries {
        let built = build_pending_items_for_blocks(
            &entry.blocks,
            0,
            StoryFragmentOpts {
                part_id: &entry.part_id,
                col_width,
                page_info,
                settlement: pass.prev_settlement,
                is_pass_two: pass.is_pass_two,
                note_ctx: NoteMarkContext {
                    note_marks: Some(pass.note_marks),
                    active_note_id: Some((is_footnote, entry.id)),
                },
                vertical_mode: VerticalLayoutMode::Horizontal,
                font_scale: 1.0,
                ln_spc_reduction: 0.0,
            },
            &mut env,
        )?;
        for item in built {
            queue.push_back(PendingNoteFrag {
                item,
                line_start: 0,
            });
        }
    }
    Ok(queue)
}

pub(super) fn first_note_unit_height(queue: &VecDeque<PendingNoteFrag>) -> f64 {
    match queue.front() {
        Some(PendingNoteFrag {
            item: PendingSectionItem::Paragraph { para, .. },
            line_start,
        }) => para
            .lines
            .get(*line_start)
            .map_or(para.empty_line_height_pt, |l| l.rect.height()),
        Some(PendingNoteFrag {
            item: PendingSectionItem::Table { table, .. },
            ..
        }) => table.first_row_height_pt(),
        Some(PendingNoteFrag {
            item: PendingSectionItem::SubDocument { .. },
            ..
        })
        | None => 0.0,
    }
}

pub(super) fn total_note_queue_height(
    queue: &VecDeque<PendingNoteFrag>,
    fixed_spacing: bool,
) -> f64 {
    let mut sum = 0.0_f64;
    let mut prev_p: Option<&BuiltParagraphLines> = None;
    for (idx, frag) in queue.iter().enumerate() {
        match &frag.item {
            PendingSectionItem::Paragraph { para, .. } => {
                let (gap, _, _) =
                    compute_inter_paragraph_gap(prev_p, para, idx == 0, fixed_spacing);
                sum += gap;
                if frag.line_start < para.lines.len() {
                    sum += para.lines[frag.line_start..]
                        .iter()
                        .map(|l| l.rect.height())
                        .sum::<f64>();
                } else if para.lines.is_empty() {
                    sum += para.empty_line_height_pt;
                }
                prev_p = Some(para);
            }
            PendingSectionItem::Table { table, .. } => {
                sum += table.total_height_pt();
                prev_p = None;
            }
            PendingSectionItem::SubDocument { .. } => {
                prev_p = None;
            }
        }
    }
    sum
}

pub(super) fn pack_note_queue_into_height(
    queue: &mut VecDeque<PendingNoteFrag>,
    avail_h: f64,
    x0: f64,
    col_width: f64,
    compat: &CompatibilityProfile,
    force_one_unit: bool,
    sink: &mut NoteSettlementSink<'_>,
) -> (Vec<BlockBox>, f64) {
    let fixed_spacing = compat.applies(CompatibilityRule::FixedParagraphSpacing);
    let mut out = Vec::new();
    let mut cur_y = 0.0_f64;
    let mut prev_p: Option<Arc<BuiltParagraphLines>> = None;
    let mut placed_any = false;

    while !queue.is_empty() {
        let (next_after_front_is_border_match, next_contextual_collapse) = {
            let Some(front) = queue.front() else {
                break;
            };
            let next_p = queue.get(1).and_then(|n| match &n.item {
                PendingSectionItem::Paragraph { para: np, .. } => Some(np.as_ref()),
                _ => None,
            });
            match &front.item {
                PendingSectionItem::Paragraph { para, .. } => (
                    next_para_continues_border_group(para, next_p),
                    next_p.is_some_and(|np| should_collapse_contextual(para, np)),
                ),
                _ => (false, false),
            }
        };
        let Some(front) = queue.front_mut() else {
            break;
        };
        match &front.item {
            PendingSectionItem::Paragraph { para, .. } => {
                let (gap, sb_col, ctx_a) = if front.line_start == 0 {
                    compute_inter_paragraph_gap(prev_p.as_deref(), para, !placed_any, fixed_spacing)
                } else {
                    (0.0, 0.0, false)
                };
                let is_first = front.line_start == 0;
                let prev_same = is_first
                    && prev_p
                        .as_deref()
                        .is_some_and(|pr| border_group_matches(pr, para));
                let suppress_top = !is_first || prev_same;
                let pad_t = para_top_border_pad_pt(para, suppress_top);
                let final_pad_b = para_bottom_border_pad_pt(para, next_after_front_is_border_match);
                if para.lines.is_empty() {
                    let h = para.empty_line_height_pt;
                    if cur_y + gap + pad_t + h + final_pad_b > avail_h + 0.5
                        && (placed_any || !force_one_unit)
                    {
                        break;
                    }
                    let y0 = cur_y + gap + pad_t;
                    let content_rect = Rect::new(x0, y0, x0 + col_width, y0 + h);
                    let (borders, shadings, outer_rect) =
                        build_paragraph_decorations_with_suppression(
                            prev_p.as_deref(),
                            para,
                            content_rect,
                            out.last_mut(),
                            ParagraphBorderSuppression {
                                suppress_top,
                                suppress_bottom: next_after_front_is_border_match,
                                allow_between: prev_same,
                                ..ParagraphBorderSuppression::default()
                            },
                        );
                    let sdt_controls = resolve_sdt_controls_for_fragment(
                        &para.sdt_controls,
                        &[],
                        content_rect,
                        x0 + para.empty_caret_x_rel,
                        y0 + para.empty_baseline_y_pt,
                        h,
                    );
                    out.push(BlockBox::Paragraph(Arc::new(ParagraphBox {
                        part_id: para.part_id.clone(),
                        paragraph_id: para.paragraph_id,
                        style_id: para.style_id.clone(),
                        rect: outer_rect,
                        content_rect,
                        utf16_len: para.utf16_len,
                        is_rtl: para.is_rtl,
                        empty_line_height_pt: h,
                        empty_baseline_y_pt: y0 + para.empty_baseline_y_pt,
                        empty_caret_x_pt: x0 + para.empty_caret_x_rel,
                        lines: Arc::from(Vec::new()),
                        borders: Arc::from(borders),
                        shadings: Arc::from(shadings),
                        proof_spans: Arc::from(Vec::new()),
                        proof_squiggles: Arc::from(Vec::new()),
                        space_before_collapsed_pt: sb_col,
                        space_after_collapsed_pt: if next_contextual_collapse {
                            0.0
                        } else {
                            para.para_style.space_after_pt
                        },
                        contextual_spacing_applied: ctx_a || next_contextual_collapse,
                        keep_next: para.para_style.keep_next(),
                        keep_lines: para.para_style.keep_lines(),
                        page_break_before: false,
                        redacted: para.para_style.redacted(),
                        vertical_mode: para.vertical_mode,
                        sdt_controls,
                    })));
                    record_note_cited_tags(sink, &para.citation_tags);
                    cur_y = outer_rect.y1;
                    prev_p = Some(Arc::clone(para));
                    placed_any = true;
                    queue.pop_front();
                    continue;
                }
                let rem = para.lines.len() - front.line_start;
                let note_avail = (avail_h - cur_y - gap - pad_t).max(0.0);
                let mut take = count_fitting_lines(&para.lines[front.line_start..], note_avail);
                if take == rem && final_pad_b > 0.0 {
                    let rem_h: f64 = para.lines[front.line_start..]
                        .iter()
                        .map(|l| l.rect.height())
                        .sum();
                    if rem_h + final_pad_b > note_avail + 0.5 && take > 1 {
                        take -= 1;
                    }
                }
                if take == 0 {
                    if !placed_any && force_one_unit {
                        take = 1;
                    } else {
                        break;
                    }
                }
                let take = take.min(rem);
                let y0 = cur_y + gap + pad_t;
                let mut frag_lines = Vec::with_capacity(take);
                let mut y = y0;
                for src in &para.lines[front.line_start..front.line_start + take] {
                    let lh = src.rect.height();
                    let mut shifted = src.clone();
                    translate_line_box(&mut shifted, x0, y);
                    frag_lines.push(shifted);
                    y += lh;
                }
                let content_rect = Rect::new(x0, y0, x0 + col_width, y);
                let is_final = front.line_start + take == para.lines.len();
                let suppress_bottom = !is_final || next_after_front_is_border_match;
                let (borders, shadings, outer_rect) = build_paragraph_decorations_with_suppression(
                    prev_p.as_deref(),
                    para,
                    content_rect,
                    out.last_mut(),
                    ParagraphBorderSuppression {
                        suppress_top,
                        suppress_bottom,
                        allow_between: prev_same,
                        ..ParagraphBorderSuppression::default()
                    },
                );
                let lines_arc: Arc<[LineBox]> = Arc::from(frag_lines);
                let sdt_controls = resolve_sdt_controls_for_fragment(
                    &para.sdt_controls,
                    &lines_arc,
                    content_rect,
                    x0 + para.empty_caret_x_rel,
                    y0 + para.empty_baseline_y_pt,
                    para.empty_line_height_pt,
                );
                out.push(BlockBox::Paragraph(Arc::new(ParagraphBox {
                    part_id: para.part_id.clone(),
                    paragraph_id: para.paragraph_id,
                    style_id: para.style_id.clone(),
                    rect: outer_rect,
                    content_rect,
                    utf16_len: para.utf16_len,
                    is_rtl: para.is_rtl,
                    empty_line_height_pt: para.empty_line_height_pt,
                    empty_baseline_y_pt: y0 + para.empty_baseline_y_pt,
                    empty_caret_x_pt: x0 + para.empty_caret_x_rel,
                    lines: lines_arc,
                    borders: Arc::from(borders),
                    shadings: Arc::from(shadings),
                    proof_spans: Arc::from(Vec::new()),
                    proof_squiggles: Arc::from(Vec::new()),
                    space_before_collapsed_pt: sb_col,
                    space_after_collapsed_pt: if is_final {
                        para.para_style.space_after_pt
                    } else {
                        0.0
                    },
                    contextual_spacing_applied: ctx_a,
                    keep_next: para.para_style.keep_next(),
                    keep_lines: para.para_style.keep_lines(),
                    page_break_before: false,
                    redacted: para.para_style.redacted(),
                    vertical_mode: para.vertical_mode,
                    sdt_controls,
                })));
                record_note_cited_tags(sink, &para.citation_tags);
                cur_y = outer_rect.y1;
                placed_any = true;
                prev_p = Some(Arc::clone(para));
                front.line_start += take;
                if front.line_start >= para.lines.len() {
                    queue.pop_front();
                } else {
                    break;
                }
            }
            PendingSectionItem::Table { table, .. } => {
                let h = table.total_height_pt();
                if cur_y + h > avail_h + 0.5 && (placed_any || !force_one_unit) {
                    break;
                }
                let mut v_spec = SectionSpec::single_col_for_fragment(col_width);
                v_spec.margin_left_pt = x0;
                v_spec.margin_top_pt = cur_y;
                v_spec.height_pt = (cur_y + h.max(avail_h) + 64.0).max(10_000.0);
                let mut v_pages = vec![ActiveColumnPage::new_virtual(v_spec.clone())];
                let mut d1 = 0usize;
                let mut d2 = 1u32;
                let _ = paginate_table_across_pages(
                    &mut v_pages,
                    PaginationCursor {
                        sec_spec: &v_spec,
                        sec_idx: 0,
                        sec_page_idx: &mut d1,
                        page_num_counter: &mut d2,
                        fixed_spacing,
                        collect_tc: false,
                        oracle: None,
                        virtual_unbounded: true,
                    },
                    table,
                    compat,
                    sink.settlement,
                );
                record_note_table_citations(sink, table);
                if let Some(ap0) = v_pages.into_iter().next() {
                    for b in ap0.col_blocks.into_iter().flatten() {
                        cur_y = cur_y.max(b.rect().y1);
                        out.push(b);
                    }
                }
                placed_any = true;
                prev_p = None;
                queue.pop_front();
            }
            PendingSectionItem::SubDocument { .. } => {
                queue.pop_front();
            }
        }
    }
    (out, cur_y)
}

pub(super) fn endnote_page_window(
    cur_ap: &ActiveColumnPage,
    note_catalog: &NoteCatalog,
) -> (f64, f64, bool) {
    let has_body =
        !cur_ap.committed_bands.is_empty() || cur_ap.col_blocks.iter().any(|c| !c.is_empty());
    let body_bottom = band_max_bottom(cur_ap).max(
        cur_ap
            .committed_bands
            .iter()
            .map(|b| b.max_bottom_pt)
            .fold(cur_ap.raw_eff_top_pt, f64::max),
    );
    let endnotes_bottom = cur_ap
        .endnotes
        .iter()
        .map(|b| b.rect().y1)
        .fold(cur_ap.raw_eff_top_pt, f64::max);
    let base_top = body_bottom.max(endnotes_bottom);
    let has_above = has_body || !cur_ap.endnotes.is_empty();
    let negotiated_limit =
        (cur_ap.spec.height_pt - cur_ap.spec.margin_bottom_pt).min(cur_ap.raw_eff_bottom_pt);

    if cur_ap.footnotes.is_empty() {
        let top = if has_above {
            base_top + BENEATH_TEXT_GAP_PT
        } else {
            cur_ap.raw_eff_top_pt
        };
        return (top, negotiated_limit, has_above);
    }

    let fn_min_y0 = cur_ap
        .footnotes
        .iter()
        .map(|b| b.rect().y0)
        .fold(f64::INFINITY, f64::min);
    let fn_sep_y0 = cur_ap
        .note_separators
        .iter()
        .filter(|s| {
            s.rect.y0 >= fn_min_y0 - NOTE_SEP_HEIGHT_PT - 2.0 && s.rect.y0 <= fn_min_y0 + 1.0
        })
        .map(|s| s.rect.y0)
        .fold(fn_min_y0, f64::min);
    let fn_max_y1 = cur_ap
        .footnotes
        .iter()
        .map(|b| b.rect().y1)
        .fold(cur_ap.raw_eff_top_pt, f64::max);

    let fn_pos = note_catalog.resolve_footnote_props(&cur_ap.raw_spec).pos;
    if fn_pos == FootnotePos::BeneathText || fn_sep_y0 <= cur_ap.raw_eff_top_pt + 2.0 {
        return (
            base_top.max(fn_max_y1) + BENEATH_TEXT_GAP_PT,
            cur_ap.raw_eff_bottom_pt,
            true,
        );
    }

    let top = if has_above {
        base_top + BENEATH_TEXT_GAP_PT
    } else {
        cur_ap.raw_eff_top_pt
    };
    let bottom = (fn_sep_y0 - BENEATH_TEXT_GAP_PT).min(negotiated_limit);
    (top, bottom, true)
}
