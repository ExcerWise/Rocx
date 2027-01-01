use super::{
    ActiveColumnPage, Arc, BTreeMap, BlockBox, BookmarkPageLocation, BorderBox, BorderEdgeKind,
    BuiltParagraphLines, CollectedCaptionEntry, CollectedIndexEntry, CollectedTaEntry,
    CollectedTocEntry, FieldSettlementState, InlineSpacerKind, LayoutError, LineBox,
    MAX_BOOKMARK_TEXT_BYTES, NodeId, OoxmlElement, OoxmlNode, PageLayout, ParagraphBox,
    ParagraphPageInfo, PositionedProofSpan, PositionedRunKind, ProofChunkSpec, ProofEngine,
    ProofSpan, Rect, ResolvedBorderEdge, ResolvedInlinePiece, RgbColor, Twips, XmlNamespace,
};

pub(crate) fn border_group_matches(a: &BuiltParagraphLines, b: &BuiltParagraphLines) -> bool {
    let Some(ba) = a.para_style.borders.as_deref() else {
        return false;
    };
    let Some(bb) = b.para_style.borders.as_deref() else {
        return false;
    };
    ba == bb
        && (ba.top.as_ref().is_some_and(is_visible_border)
            || ba.bottom.as_ref().is_some_and(is_visible_border)
            || ba.left.as_ref().is_some_and(is_visible_border)
            || ba.right.as_ref().is_some_and(is_visible_border)
            || ba.between.as_ref().is_some_and(is_visible_border))
        && (a.para_style.indent_left_pt - b.para_style.indent_left_pt).abs() < 0.01
        && (a.para_style.indent_right_pt - b.para_style.indent_right_pt).abs() < 0.01
}

pub(super) fn is_visible_border(edge: &crate::cascade::ResolvedBorderEdge) -> bool {
    edge.width_pt > 0.0 && !matches!(edge.val.as_ref(), "nil" | "none")
}

pub(super) fn make_border_box(
    edge: BorderEdgeKind,
    edge_spec: &ResolvedBorderEdge,
    rect: Rect,
) -> BorderBox {
    BorderBox {
        edge,
        rect,
        style_val: Arc::clone(&edge_spec.val),
        width_pt: edge_spec.width_pt,
        color: edge_spec.color.unwrap_or(RgbColor::new(0, 0, 0)),
        shadow: edge_spec.shadow,
    }
}

pub(crate) fn record_settled_para_metadata(
    page_opt: Option<&ActiveColumnPage>,
    p: &BuiltParagraphLines,
    collect_tc: bool,
    settlement: &mut FieldSettlementState,
) {
    let Some(ap) = page_opt else {
        return;
    };
    if p.is_toc_synthesized {
        return;
    }

    let first_visit = !settlement.paragraph_pages.contains_key(&p.paragraph_id);
    settlement.paragraph_pages.insert(
        p.paragraph_id,
        ParagraphPageInfo {
            page_index: ap.page_index,
            display_page_number: ap.display_page_number,
            formatted_page_number: ap.formatted_page_number.to_string(),
            section_index: ap.section_index,
            section_page_count: 1,
            page_number_format: ap.spec.pg_num_fmt,
            chapter_prefix: None,
        },
    );

    let ord = settlement.paragraph_order.len();
    settlement
        .paragraph_order
        .entry(p.paragraph_id)
        .or_insert(ord);

    if let Some(ref sid) = p.style_id {
        let low = sid.to_ascii_lowercase();
        let text = p.visible_text.trim().to_owned();
        if !text.is_empty() {
            settlement
                .style_occurrences
                .entry(low.clone())
                .or_default()
                .push((ap.page_index, text));
        }
        if let Some(ref num_txt) = p.marker_text {
            settlement
                .style_number_occurrences
                .entry(low)
                .or_default()
                .push((ap.page_index, num_txt.clone()));
            if let Some(lvl) = p.heading_level
                && (1..=9).contains(&lvl)
            {
                settlement
                    .heading_number_occurrences
                    .entry(lvl)
                    .or_default()
                    .push((ap.page_index, num_txt.clone()));
            }
        }
    } else if let Some(lvl) = p.heading_level
        && (1..=9).contains(&lvl)
        && let Some(ref num_txt) = p.marker_text
    {
        settlement
            .heading_number_occurrences
            .entry(lvl)
            .or_default()
            .push((ap.page_index, num_txt.clone()));
    }

    let fallback = truncate_utf8_bytes(p.visible_text.trim(), MAX_BOOKMARK_TEXT_BYTES).to_owned();
    for (bm_id, bm_name) in &p.bookmark_starts {
        settlement
            .bookmark_id_to_name
            .insert(bm_id.clone(), bm_name.clone());
        settlement
            .bookmarks
            .entry(bm_name.clone())
            .or_insert_with(|| BookmarkPageLocation {
                name: bm_name.clone(),
                part_id: p.part_id.clone(),
                paragraph_id: p.paragraph_id,
                page_index: ap.page_index,
                display_page_number: ap.formatted_page_number.to_string(),
                end_page_index: ap.page_index,
                end_display_page_number: ap.formatted_page_number.to_string(),
                outline_level: p.heading_level,
                text: fallback.clone(),
            });
    }

    if !p.bookmarks.is_empty() {
        for (bm_name, _s, _e) in &p.bookmarks {
            let bm_text = p
                .bookmark_texts
                .get(bm_name)
                .map(|s| truncate_utf8_bytes(s.trim(), MAX_BOOKMARK_TEXT_BYTES).to_owned())
                .unwrap_or_else(|| fallback.clone());
            settlement.bookmarks.insert(
                bm_name.clone(),
                BookmarkPageLocation {
                    name: bm_name.clone(),
                    part_id: p.part_id.clone(),
                    paragraph_id: p.paragraph_id,
                    page_index: ap.page_index,
                    display_page_number: ap.formatted_page_number.to_string(),
                    end_page_index: ap.page_index,
                    end_display_page_number: ap.formatted_page_number.to_string(),
                    outline_level: p.heading_level,
                    text: bm_text,
                },
            );
        }
    }

    for end_id in &p.bookmark_ends {
        if let Some(bm_name) = settlement.bookmark_id_to_name.get(end_id).cloned()
            && let Some(loc) = settlement.bookmarks.get_mut(&bm_name)
        {
            loc.end_page_index = ap.page_index;
            loc.end_display_page_number = ap.formatted_page_number.to_string();
        }
    }

    if let Some(lvl) = p.heading_level {
        let title = p.visible_text.trim().to_owned();
        if !title.is_empty() {
            let bm = p.bookmarks.first().map(|(n, _, _)| n.clone());
            settlement.toc_entries.push(CollectedTocEntry {
                level: lvl,
                number_prefix: p.toc_marker_text.clone(),
                title,
                bookmark: bm,
                page_index: ap.page_index,
                page_number: ap.formatted_page_number.to_string(),
                target_paragraph_id: p.paragraph_id,
                tc_identifier: None,
            });
        }
    }

    for (cap_label, seq_val) in &p.seq_entries {
        let cap_text = p.visible_text.trim().to_owned();
        let bm = p.bookmarks.first().map(|(n, _, _)| n.clone());
        settlement.caption_entries.push(CollectedCaptionEntry {
            label: cap_label.clone(),
            seq_value: *seq_val,
            text: cap_text,
            bookmark: bm,
            page_index: ap.page_index,
            page_number: ap.formatted_page_number.to_string(),
            paragraph_id: p.paragraph_id,
        });
    }

    if collect_tc {
        for (text, level, ident) in &p.tc_entries {
            settlement.toc_entries.push(CollectedTocEntry {
                level: *level,
                number_prefix: None,
                title: text.clone(),
                bookmark: None,
                page_index: ap.page_index,
                page_number: ap.formatted_page_number.to_string(),
                target_paragraph_id: p.paragraph_id,
                tc_identifier: Some(ident.clone().unwrap_or_default()),
            });
        }
    }

    for xe in &p.xe_entries {
        settlement.index_entries.push(CollectedIndexEntry {
            text: xe.text.clone(),
            main_entry: xe.main_entry.clone(),
            sub_entry: xe.sub_entry.clone(),
            sub_sub_entry: xe.sub_sub_entry.clone(),
            cross_ref_text: xe.cross_ref_text.clone(),
            range_bookmark: xe.range_bookmark.clone(),
            bold_page: xe.bold_page,
            italic_page: xe.italic_page,
            entry_type: xe.entry_type.clone(),
            page_index: ap.page_index,
            page_number: ap.formatted_page_number.to_string(),
            paragraph_id: p.paragraph_id,
        });
    }

    if first_visit {
        for ta in &p.ta_entries {
            settlement.ta_entries.push(CollectedTaEntry {
                long_citation: ta.long_citation.clone(),
                short_citation: ta.short_citation.clone(),
                category: ta.category,
                bold_page: ta.bold_page,
                italic_page: ta.italic_page,
                range_bookmark: ta.range_bookmark.clone(),
                page_index: ap.page_index,
                page_number: ap.formatted_page_number.to_string(),
                paragraph_id: p.paragraph_id,
            });
        }
    }

    append_unique_cited_tags(settlement, &p.citation_tags);
}

pub(crate) fn push_unique_tags(dst: &mut Vec<String>, src: &[String]) {
    for tag in src {
        if !dst.iter().any(|existing| existing == tag) {
            dst.push(tag.clone());
        }
    }
}

pub(crate) fn append_unique_cited_tags(settlement: &mut FieldSettlementState, tags: &[String]) {
    push_unique_tags(&mut settlement.cited_tags, tags);
}

pub(super) fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

pub(crate) fn settlement_converged(
    prev: &FieldSettlementState,
    curr: &FieldSettlementState,
) -> bool {
    prev.total_pages == curr.total_pages
        && prev.bookmarks == curr.bookmarks
        && prev.blocked_ref_bookmarks == curr.blocked_ref_bookmarks
        && prev.toc_entries == curr.toc_entries
        && prev.caption_entries == curr.caption_entries
        && prev.index_entries == curr.index_entries
        && prev.ta_entries == curr.ta_entries
        && prev.set_variables == curr.set_variables
        && prev.total_words == curr.total_words
        && prev.total_chars == curr.total_chars
        && prev.paragraph_pages == curr.paragraph_pages
        && prev.paragraph_order == curr.paragraph_order
        && prev.cited_tags == curr.cited_tags
}

pub(crate) fn attach_proofing_results(
    engine: &mut ProofEngine,
    proof_inputs: &[(NodeId, Vec<ProofChunkSpec>)],
    pages: &mut [Arc<PageLayout>],
) -> Result<(), LayoutError> {
    let mut by_para: BTreeMap<NodeId, Arc<[ProofSpan]>> = BTreeMap::new();
    for (para_id, chunks) in proof_inputs {
        if chunks.is_empty() {
            continue;
        }
        let inputs: Vec<rocx_proof::StyledProofRunInput<'_>> = chunks
            .iter()
            .map(|c| rocx_proof::StyledProofRunInput {
                text: &c.text,
                lang: c.lang.as_deref(),
                no_proof: c.no_proof,
                format: c
                    .format
                    .as_ref()
                    .map(rocx_proof::OwnedRunFormat::as_snapshot),
            })
            .collect();
        let raw_spans = engine
            .check_paragraph_squiggles_styled(*para_id, &inputs)
            .map_err(|e| LayoutError::InvalidDefinition(e.to_string()))?;
        if raw_spans.is_empty() {
            continue;
        }

        let mapped: Vec<ProofSpan> = raw_spans
            .iter()
            .map(|sp| map_proof_span_to_logical(sp, chunks))
            .collect();
        by_para.insert(*para_id, Arc::from(mapped));
    }

    for page_arc in pages.iter_mut() {
        if !page_needs_proof_update(page_arc, &by_para) {
            continue;
        }
        let page = Arc::make_mut(page_arc);
        for col in Arc::make_mut(&mut page.columns).iter_mut() {
            if blocks_need_proof_update(&col.blocks, &by_para) {
                attach_proofing_to_blocks(Arc::make_mut(&mut col.blocks), &by_para);
            }
        }
        for hf in Arc::make_mut(&mut page.headers).iter_mut() {
            if blocks_need_proof_update(&hf.blocks, &by_para) {
                attach_proofing_to_blocks(Arc::make_mut(&mut hf.blocks), &by_para);
            }
        }
        for hf in Arc::make_mut(&mut page.footers).iter_mut() {
            if blocks_need_proof_update(&hf.blocks, &by_para) {
                attach_proofing_to_blocks(Arc::make_mut(&mut hf.blocks), &by_para);
            }
        }
        if blocks_need_proof_update(&page.footnotes, &by_para) {
            attach_proofing_to_blocks(Arc::make_mut(&mut page.footnotes), &by_para);
        }
        if blocks_need_proof_update(&page.endnotes, &by_para) {
            attach_proofing_to_blocks(Arc::make_mut(&mut page.endnotes), &by_para);
        }
        if page.floating_anchors.iter().any(|a| {
            a.drawing
                .as_ref()
                .is_some_and(|d| blocks_need_proof_update(&d.textbox_blocks, &by_para))
        }) {
            for anchor in Arc::make_mut(&mut page.floating_anchors).iter_mut() {
                if let Some(db_arc) = &mut anchor.drawing
                    && blocks_need_proof_update(&db_arc.textbox_blocks, &by_para)
                {
                    let db_mut = Arc::make_mut(db_arc);
                    let mut tbx = db_mut.textbox_blocks.to_vec();
                    attach_proofing_to_blocks(&mut tbx, &by_para);
                    db_mut.textbox_blocks = Arc::from(tbx);
                }
            }
        }
    }
    Ok(())
}

pub(super) fn page_needs_proof_update(
    page: &PageLayout,
    by_para: &BTreeMap<NodeId, Arc<[ProofSpan]>>,
) -> bool {
    page.columns
        .iter()
        .any(|c| blocks_need_proof_update(&c.blocks, by_para))
        || page
            .headers
            .iter()
            .any(|h| blocks_need_proof_update(&h.blocks, by_para))
        || page
            .footers
            .iter()
            .any(|f| blocks_need_proof_update(&f.blocks, by_para))
        || blocks_need_proof_update(&page.footnotes, by_para)
        || blocks_need_proof_update(&page.endnotes, by_para)
        || page.floating_anchors.iter().any(|a| {
            a.drawing
                .as_ref()
                .is_some_and(|d| blocks_need_proof_update(&d.textbox_blocks, by_para))
        })
}

pub(super) fn paragraph_drawings_need_proof_update(
    p: &ParagraphBox,
    by_para: &BTreeMap<NodeId, Arc<[ProofSpan]>>,
) -> bool {
    p.lines.iter().any(|line| {
        line.spacers.iter().any(|sp| {
            matches!(
                &sp.kind,
                InlineSpacerKind::InlineDrawing(Some(db))
                    if blocks_need_proof_update(&db.textbox_blocks, by_para)
            )
        })
    })
}

pub(super) fn blocks_need_proof_update(
    blocks: &[BlockBox],
    by_para: &BTreeMap<NodeId, Arc<[ProofSpan]>>,
) -> bool {
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                let expected = by_para.get(&p.paragraph_id).map_or(&[][..], Arc::as_ref);
                if p.proof_spans.as_ref() != expected
                    || paragraph_drawings_need_proof_update(p, by_para)
                {
                    return true;
                }
            }
            BlockBox::Table(t) => {
                if t.rows.iter().any(|row| {
                    row.cells
                        .iter()
                        .any(|cell| blocks_need_proof_update(&cell.blocks, by_para))
                }) {
                    return true;
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
    false
}

pub(super) fn attach_proofing_to_blocks(
    blocks: &mut [BlockBox],
    by_para: &BTreeMap<NodeId, Arc<[ProofSpan]>>,
) {
    for blk in blocks.iter_mut() {
        match blk {
            BlockBox::Paragraph(p_arc) => {
                let expected = by_para
                    .get(&p_arc.paragraph_id)
                    .map_or(&[][..], Arc::as_ref);
                let para_needs = p_arc.proof_spans.as_ref() != expected;
                let drawings_need = paragraph_drawings_need_proof_update(p_arc, by_para);
                if para_needs || drawings_need {
                    let p_mut = Arc::make_mut(p_arc);
                    let lines_mut = Arc::make_mut(&mut p_mut.lines);
                    if para_needs {
                        p_mut.proof_spans = Arc::from(expected);
                        let mut all_sq = Vec::new();
                        for line in lines_mut.iter_mut() {
                            let line_sq = map_proof_spans_on_line(line, expected);
                            all_sq.extend(line_sq.iter().cloned());
                            line.proof_squiggles = Arc::from(line_sq);
                        }
                        p_mut.proof_squiggles = Arc::from(all_sq);
                    }
                    if drawings_need {
                        for line in lines_mut.iter_mut() {
                            if line.spacers.iter().any(|sp| {
                                matches!(
                                    &sp.kind,
                                    InlineSpacerKind::InlineDrawing(Some(db))
                                        if blocks_need_proof_update(&db.textbox_blocks, by_para)
                                )
                            }) {
                                for sp in Arc::make_mut(&mut line.spacers).iter_mut() {
                                    if let InlineSpacerKind::InlineDrawing(Some(db_arc)) =
                                        &mut sp.kind
                                        && blocks_need_proof_update(&db_arc.textbox_blocks, by_para)
                                    {
                                        let db_mut = Arc::make_mut(db_arc);
                                        let mut tbx = db_mut.textbox_blocks.to_vec();
                                        attach_proofing_to_blocks(&mut tbx, by_para);
                                        db_mut.textbox_blocks = Arc::from(tbx);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            BlockBox::Table(t_arc) => {
                if t_arc.rows.iter().any(|row| {
                    row.cells
                        .iter()
                        .any(|cell| blocks_need_proof_update(&cell.blocks, by_para))
                }) {
                    let t_mut = Arc::make_mut(t_arc);
                    for row in Arc::make_mut(&mut t_mut.rows).iter_mut() {
                        for cell in Arc::make_mut(&mut row.cells).iter_mut() {
                            if blocks_need_proof_update(&cell.blocks, by_para) {
                                let mut cell_blocks = cell.blocks.to_vec();
                                attach_proofing_to_blocks(&mut cell_blocks, by_para);
                                cell.blocks = Arc::from(cell_blocks);
                            }
                        }
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn map_proof_span_to_logical(sp: &ProofSpan, chunks: &[ProofChunkSpec]) -> ProofSpan {
    let mut proof_acc = 0u32;
    let mut log_s = sp.utf16_start;
    let mut log_e = sp.utf16_end;
    let mut mapped_s = false;
    let mut mapped_e = false;

    for c in chunks {
        let c_proof_len = c.text.encode_utf16().count() as u32;
        let next_acc = proof_acc.saturating_add(c_proof_len);
        if !mapped_s && sp.utf16_start >= proof_acc && sp.utf16_start < next_acc {
            let delta = sp.utf16_start - proof_acc;
            log_s = c
                .logical_utf16_start
                .saturating_add(delta.min(c.logical_utf16_len));
            mapped_s = true;
        }
        if !mapped_e && sp.utf16_end > proof_acc && sp.utf16_end <= next_acc {
            let delta = sp.utf16_end - proof_acc;
            log_e = c
                .logical_utf16_start
                .saturating_add(delta.min(c.logical_utf16_len));
            mapped_e = true;
        }
        proof_acc = next_acc;
    }

    let mut out = sp.clone();
    out.utf16_start = log_s;
    out.utf16_end = log_e.max(log_s);
    out
}

pub(super) fn map_proof_spans_on_line(
    line: &LineBox,
    spans: &[ProofSpan],
) -> Vec<PositionedProofSpan> {
    let mut out = Vec::new();
    for sp in spans {
        if sp.utf16_end <= line.utf16_start || sp.utf16_start >= line.utf16_end {
            continue;
        }
        let ov_s = sp.utf16_start.max(line.utf16_start);
        let ov_e = sp.utf16_end.min(line.utf16_end);
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;

        for r in line.runs.iter() {
            if r.kind != PositionedRunKind::Text {
                continue;
            }
            for g in r.glyphs.iter() {
                let g_s = g.cluster_utf16;
                let g_e = g_s.saturating_add(u32::from(g.utf16_len));
                if g_e > ov_s && g_s < ov_e {
                    min_x = min_x.min(f64::from(g.x_pt));
                    max_x = max_x.max(f64::from(g.x_pt) + f64::from(g.advance_pt));
                }
            }
        }
        if min_x.is_finite() && max_x > min_x {
            out.push(PositionedProofSpan {
                span: sp.clone(),
                line_index: line.line_index,
                x_pt: min_x,
                width_pt: max_x - min_x,
                baseline_y_pt: line.baseline_y_pt,
            });
        }
    }
    out
}

pub(crate) fn attr_twips_f64(elem: &OoxmlElement, local: &str) -> Option<f64> {
    let raw = wml_attr(elem, local)?;
    let clamped = crate::cascade::parse_twips_measure(raw)?;
    Some(Twips(clamped).to_points().value())
}

pub(crate) fn wml_attr<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|a| {
            a.local_name.as_ref() == local
                && matches!(a.namespace, XmlNamespace::Wml | XmlNamespace::None)
        })
        .map(|a| &*a.value)
}

pub(crate) fn find_wml_child<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .find_map(|c| match c {
            OoxmlNode::Element(el)
                if el.namespace == XmlNamespace::Wml && el.local_name.as_ref() == local =>
            {
                Some(el)
            }
            _ => None,
        })
        .map(Arc::as_ref)
}

pub(super) fn piece_utf16_span(piece: &ResolvedInlinePiece) -> (u32, u32) {
    match piece {
        ResolvedInlinePiece::Text {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Hidden {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Tab {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Break {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::SoftHyphen {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Drawing {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::AttachmentCard {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Math {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Ruby {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::NoteReference {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::NoteSeparator {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::BidiControl {
            utf16_start,
            utf16_len,
            ..
        }
        | ResolvedInlinePiece::Barcode {
            utf16_start,
            utf16_len,
            ..
        } => (*utf16_start, *utf16_len),
    }
}

pub(super) fn slice_text_from_utf16(
    text: &str,
    piece_start: u32,
    cut_utf16: u32,
) -> Option<(String, u32, u32)> {
    let rel_cut = cut_utf16.saturating_sub(piece_start);
    let mut acc = 0u32;
    let mut byte_idx = None;
    for (idx, ch) in text.char_indices() {
        if acc >= rel_cut {
            byte_idx = Some(idx);
            break;
        }
        acc = acc.saturating_add(ch.len_utf16() as u32);
    }
    let start_b = byte_idx?;
    let sub = &text[start_b..];
    if sub.is_empty() {
        return None;
    }
    let new_len: u32 = sub.chars().map(|c| c.len_utf16() as u32).sum();
    Some((sub.to_owned(), piece_start.saturating_add(acc), new_len))
}

pub(super) fn slice_resolved_pieces_from(
    pieces: &[ResolvedInlinePiece],
    start_utf16: u32,
) -> Vec<ResolvedInlinePiece> {
    let mut out = Vec::with_capacity(pieces.len());
    for piece in pieces {
        let (p_start, p_len) = piece_utf16_span(piece);
        let p_end = p_start.saturating_add(p_len);
        if p_end <= start_utf16 || (p_len == 0 && p_start < start_utf16) {
            continue;
        }
        if p_start >= start_utf16 {
            out.push(piece.clone());
            continue;
        }
        if let ResolvedInlinePiece::Text {
            node_id,
            text,
            utf16_start,
            style,
            hyperlink,
            kind,
            no_proof,
            revision_decoration,
            ..
        } = piece
            && let Some((sub, new_start, new_len)) =
                slice_text_from_utf16(text, *utf16_start, start_utf16)
        {
            out.push(ResolvedInlinePiece::Text {
                node_id: *node_id,
                text: sub,
                utf16_start: new_start,
                utf16_len: new_len,
                style: style.clone(),
                hyperlink: hyperlink.clone(),
                kind: *kind,
                no_proof: *no_proof,
                revision_decoration: *revision_decoration,
            });
        }
    }
    out
}
