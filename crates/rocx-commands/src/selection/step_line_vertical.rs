use super::{
    BlockBox, CaretDirection, CaretMoveContext, CaretPosition, CommandError, CompatibilityProfile,
    DocumentLayout, DocumentSelection, HitTestScope, InlineSpacerKind, LineBox,
    MAX_PARAGRAPH_WALK_DEPTH, MarkupProj, NodeId, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart,
    PageLayout, ParagraphBox, PartId, PartIndex, Point, StoryLineEntry, StyleCascade, ThemeCatalog,
    UnicodeSegmentation, caret_at, find_element_in_part, find_element_with_index, hit_test,
    project_paragraph_text_indexed,
};

pub(super) fn normalize_endpoint(
    part: &OoxmlPart,
    index: &PartIndex,
    para_id: NodeId,
    utf16_offset: u32,
    proj: MarkupProj<'_>,
) -> (NodeId, u32) {
    if index.paragraph_ordinal(para_id).is_some()
        && let Some(elem) = find_element_with_index(part, index, para_id)
    {
        let text = project_paragraph_text_indexed(part, index, elem, proj.mode, proj.filter);
        let snapped = DocumentSelection::snap_to_grapheme(&text, utf16_offset, false);
        return (para_id, snapped);
    }
    if let Some(&first) = index.paragraphs().first() {
        return (first, 0);
    }
    (para_id, 0)
}

pub(super) const fn resolve_logical_forward(direction: CaretDirection, is_rtl_para: bool) -> bool {
    match direction {
        CaretDirection::Left => is_rtl_para,
        CaretDirection::Right => !is_rtl_para,
        CaretDirection::Up | CaretDirection::Start => false,
        CaretDirection::Down | CaretDirection::End => true,
    }
}

pub(super) fn paragraph_text(
    part: &OoxmlPart,
    index: &PartIndex,
    paragraph_id: NodeId,
    proj: MarkupProj<'_>,
) -> Result<String, CommandError> {
    let elem = find_element_with_index(part, index, paragraph_id).ok_or_else(|| {
        CommandError::BadRequest(format!(
            "paragraph `{paragraph_id}` not found in part `{}`",
            part.part_id
        ))
    })?;
    Ok(project_paragraph_text_indexed(
        part,
        index,
        elem,
        proj.mode,
        proj.filter,
    ))
}

pub(super) fn paragraph_is_rtl(
    part: &OoxmlPart,
    package: Option<&OoxmlPackage>,
    layout: Option<&DocumentLayout>,
    paragraph_id: NodeId,
) -> bool {
    if let Some(doc_layout) = layout
        && let Some(rtl) = find_paragraph_box_rtl(doc_layout, &part.part_id, paragraph_id)
    {
        return rtl;
    }
    let Some(elem) = find_element_in_part(part, paragraph_id) else {
        return false;
    };
    let direct_p_pr = elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))
        .map(std::sync::Arc::as_ref);
    if let Some(explicit) = direct_p_pr.and_then(direct_ppr_bidi_override) {
        return explicit;
    }
    if let Some(pkg) = package {
        let cascade = StyleCascade::from_package(
            pkg,
            &ThemeCatalog::default(),
            &CompatibilityProfile::default(),
        );
        return cascade.resolve_paragraph(None, direct_p_pr, None).bidi();
    }
    false
}

pub(super) fn direct_ppr_bidi_override(ppr: &OoxmlElement) -> Option<bool> {
    ppr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("bidi"))
        .map(|bidi| {
            bidi.wml_attr("val")
                .is_none_or(|v| !matches!(v, "0" | "false" | "off"))
        })
}

pub(super) fn find_paragraph_box_rtl(
    layout: &DocumentLayout,
    part_id: &PartId,
    paragraph_id: NodeId,
) -> Option<bool> {
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            if let Some(rtl) = find_para_rtl_in_blocks(&col.blocks, part_id, paragraph_id, 0) {
                return Some(rtl);
            }
        }
        if let Some(rtl) = find_para_rtl_in_blocks(&page.footnotes, part_id, paragraph_id, 0)
            .or_else(|| find_para_rtl_in_blocks(&page.endnotes, part_id, paragraph_id, 0))
        {
            return Some(rtl);
        }
        for hf in page.headers.iter().chain(page.footers.iter()) {
            if let Some(rtl) = find_para_rtl_in_blocks(&hf.blocks, part_id, paragraph_id, 0) {
                return Some(rtl);
            }
        }
        for anc in page.floating_anchors.iter() {
            if let Some(drawing) = anc.drawing.as_deref()
                && let Some(rtl) =
                    find_para_rtl_in_blocks(&drawing.textbox_blocks, part_id, paragraph_id, 0)
            {
                return Some(rtl);
            }
        }
    }
    None
}

pub(super) fn find_para_rtl_in_inline_drawings(
    para: &ParagraphBox,
    part_id: &PartId,
    paragraph_id: NodeId,
    depth: usize,
) -> Option<bool> {
    for line in para.lines.iter() {
        for sp in line.spacers.iter() {
            if let InlineSpacerKind::InlineDrawing(Some(drawing)) = &sp.kind
                && let Some(rtl) =
                    find_para_rtl_in_blocks(&drawing.textbox_blocks, part_id, paragraph_id, depth)
            {
                return Some(rtl);
            }
        }
    }
    None
}

pub(super) fn find_para_rtl_in_blocks(
    blocks: &[BlockBox],
    part_id: &PartId,
    paragraph_id: NodeId,
    depth: usize,
) -> Option<bool> {
    if depth > MAX_PARAGRAPH_WALK_DEPTH {
        return None;
    }
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                if &p.part_id == part_id && p.paragraph_id == paragraph_id {
                    return Some(p.is_rtl);
                }
                if let Some(rtl) =
                    find_para_rtl_in_inline_drawings(p, part_id, paragraph_id, depth + 1)
                {
                    return Some(rtl);
                }
            }
            BlockBox::Table(t) => {
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        if let Some(rtl) =
                            find_para_rtl_in_blocks(&cell.blocks, part_id, paragraph_id, depth + 1)
                        {
                            return Some(rtl);
                        }
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
    None
}

pub(super) fn adjacent_paragraph(
    index: &PartIndex,
    para_id: NodeId,
    forward: bool,
) -> Option<NodeId> {
    let ord = index.paragraph_ordinal(para_id)?;
    if forward {
        index.paragraphs().get(ord + 1).copied()
    } else {
        ord.checked_sub(1)
            .and_then(|prev| index.paragraphs().get(prev).copied())
    }
}

pub(super) fn prev_grapheme_boundary(text: &str, offset: u32) -> Option<u32> {
    if offset == 0 || text.is_empty() {
        return None;
    }
    let mut utf16_pos: u32 = 0;
    let mut last_start: u32 = 0;
    for grapheme in text.graphemes(true) {
        let step = u32::try_from(grapheme.encode_utf16().count()).unwrap_or(0);
        let next = utf16_pos.saturating_add(step);
        last_start = utf16_pos;
        if offset <= next {
            return Some(utf16_pos);
        }
        utf16_pos = next;
    }
    Some(last_start)
}

pub(super) fn next_grapheme_boundary(text: &str, offset: u32) -> Option<u32> {
    let mut utf16_pos: u32 = 0;
    for grapheme in text.graphemes(true) {
        let step = u32::try_from(grapheme.encode_utf16().count()).unwrap_or(0);
        let next = utf16_pos.saturating_add(step);
        if next > offset {
            return Some(next);
        }
        utf16_pos = next;
    }
    None
}

pub(super) fn word_start_offsets_utf16(text: &str) -> Vec<u32> {
    let mut starts = Vec::new();
    let mut last_byte = 0usize;
    let mut utf16_acc: u32 = 0;
    for (byte_idx, _) in text.unicode_word_indices() {
        let delta = text[last_byte..byte_idx].encode_utf16().count();
        utf16_acc = utf16_acc.saturating_add(u32::try_from(delta).unwrap_or(0));
        last_byte = byte_idx;
        starts.push(utf16_acc);
    }
    starts
}

pub(super) fn step_char(
    part: &OoxmlPart,
    index: &PartIndex,
    pos: &CaretPosition,
    forward: bool,
    proj: MarkupProj<'_>,
) -> Result<CaretPosition, CommandError> {
    let text = paragraph_text(part, index, pos.paragraph_id, proj)?;
    if forward {
        if let Some(next_off) = next_grapheme_boundary(&text, pos.utf16_offset) {
            return Ok(CaretPosition {
                part_id: pos.part_id.clone(),
                paragraph_id: pos.paragraph_id,
                utf16_offset: next_off,
            });
        }
        if let Some(next_para) = adjacent_paragraph(index, pos.paragraph_id, true) {
            return Ok(CaretPosition {
                part_id: pos.part_id.clone(),
                paragraph_id: next_para,
                utf16_offset: 0,
            });
        }
        let end_off = DocumentSelection::clamp_utf16_to_valid_boundary(&text, u32::MAX);
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: pos.paragraph_id,
            utf16_offset: end_off,
        });
    }

    if let Some(prev_off) = prev_grapheme_boundary(&text, pos.utf16_offset) {
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: pos.paragraph_id,
            utf16_offset: prev_off,
        });
    }
    if let Some(prev_para) = adjacent_paragraph(index, pos.paragraph_id, false) {
        let prev_text = paragraph_text(part, index, prev_para, proj)?;
        let prev_end = DocumentSelection::clamp_utf16_to_valid_boundary(&prev_text, u32::MAX);
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: prev_para,
            utf16_offset: prev_end,
        });
    }
    Ok(CaretPosition {
        part_id: pos.part_id.clone(),
        paragraph_id: pos.paragraph_id,
        utf16_offset: 0,
    })
}

pub(super) fn step_word(
    part: &OoxmlPart,
    index: &PartIndex,
    pos: &CaretPosition,
    forward: bool,
    proj: MarkupProj<'_>,
) -> Result<CaretPosition, CommandError> {
    let text = paragraph_text(part, index, pos.paragraph_id, proj)?;
    let total_u16 = DocumentSelection::clamp_utf16_to_valid_boundary(&text, u32::MAX);
    let starts = word_start_offsets_utf16(&text);

    if forward {
        if let Some(&next_start) = starts.iter().find(|&&s| s > pos.utf16_offset) {
            return Ok(CaretPosition {
                part_id: pos.part_id.clone(),
                paragraph_id: pos.paragraph_id,
                utf16_offset: next_start,
            });
        }
        if pos.utf16_offset < total_u16 {
            return Ok(CaretPosition {
                part_id: pos.part_id.clone(),
                paragraph_id: pos.paragraph_id,
                utf16_offset: total_u16,
            });
        }
        if let Some(next_para) = adjacent_paragraph(index, pos.paragraph_id, true) {
            return Ok(CaretPosition {
                part_id: pos.part_id.clone(),
                paragraph_id: next_para,
                utf16_offset: 0,
            });
        }
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: pos.paragraph_id,
            utf16_offset: total_u16,
        });
    }

    if let Some(&prev_start) = starts.iter().rev().find(|&&s| s < pos.utf16_offset) {
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: pos.paragraph_id,
            utf16_offset: prev_start,
        });
    }
    if pos.utf16_offset > 0 {
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: pos.paragraph_id,
            utf16_offset: 0,
        });
    }
    if let Some(prev_para) = adjacent_paragraph(index, pos.paragraph_id, false) {
        let prev_text = paragraph_text(part, index, prev_para, proj)?;
        let prev_end = DocumentSelection::clamp_utf16_to_valid_boundary(&prev_text, u32::MAX);
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: prev_para,
            utf16_offset: prev_end,
        });
    }
    Ok(CaretPosition {
        part_id: pos.part_id.clone(),
        paragraph_id: pos.paragraph_id,
        utf16_offset: 0,
    })
}

pub(super) fn step_paragraph_boundary(
    part: &OoxmlPart,
    index: &PartIndex,
    pos: &CaretPosition,
    to_end: bool,
    proj: MarkupProj<'_>,
) -> Result<CaretPosition, CommandError> {
    let text = paragraph_text(part, index, pos.paragraph_id, proj)?;
    let total_u16 = DocumentSelection::clamp_utf16_to_valid_boundary(&text, u32::MAX);
    if !to_end {
        if pos.utf16_offset > 0 {
            return Ok(CaretPosition {
                part_id: pos.part_id.clone(),
                paragraph_id: pos.paragraph_id,
                utf16_offset: 0,
            });
        }
        let target_para =
            adjacent_paragraph(index, pos.paragraph_id, false).unwrap_or(pos.paragraph_id);
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: target_para,
            utf16_offset: 0,
        });
    }

    if pos.utf16_offset < total_u16 {
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: pos.paragraph_id,
            utf16_offset: total_u16,
        });
    }
    if let Some(next_para) = adjacent_paragraph(index, pos.paragraph_id, true) {
        let next_text = paragraph_text(part, index, next_para, proj)?;
        let next_end = DocumentSelection::clamp_utf16_to_valid_boundary(&next_text, u32::MAX);
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: next_para,
            utf16_offset: next_end,
        });
    }
    Ok(CaretPosition {
        part_id: pos.part_id.clone(),
        paragraph_id: pos.paragraph_id,
        utf16_offset: total_u16,
    })
}

pub(super) fn step_document_boundary(
    part: &OoxmlPart,
    index: &PartIndex,
    pos: &CaretPosition,
    to_end: bool,
    proj: MarkupProj<'_>,
) -> Result<CaretPosition, CommandError> {
    if !to_end {
        let first = index
            .paragraphs()
            .first()
            .copied()
            .unwrap_or(pos.paragraph_id);
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: first,
            utf16_offset: 0,
        });
    }
    let last = index
        .paragraphs()
        .last()
        .copied()
        .unwrap_or(pos.paragraph_id);
    let last_text = paragraph_text(part, index, last, proj)?;
    let last_end = DocumentSelection::clamp_utf16_to_valid_boundary(&last_text, u32::MAX);
    Ok(CaretPosition {
        part_id: pos.part_id.clone(),
        paragraph_id: last,
        utf16_offset: last_end,
    })
}

pub(super) fn collect_story_lines<'a>(
    layout: &'a DocumentLayout,
    part_id: &PartId,
) -> Vec<StoryLineEntry<'a>> {
    let mut entries = Vec::new();
    for (page_idx, page) in layout.pages.iter().enumerate() {
        collect_page_story_lines(page, page_idx, part_id, &mut entries);
    }
    entries
}

pub(super) fn collect_page_story_lines<'a>(
    page: &'a PageLayout,
    page_index: usize,
    part_id: &PartId,
    out: &mut Vec<StoryLineEntry<'a>>,
) {
    for col in page.columns.iter() {
        collect_block_story_lines(&col.blocks, page_index, part_id, out, 0);
    }
    collect_block_story_lines(&page.footnotes, page_index, part_id, out, 0);
    collect_block_story_lines(&page.endnotes, page_index, part_id, out, 0);
    for hf in page.headers.iter().chain(page.footers.iter()) {
        collect_block_story_lines(&hf.blocks, page_index, part_id, out, 0);
    }
    for anc in page.floating_anchors.iter() {
        if let Some(drawing) = anc.drawing.as_deref() {
            collect_block_story_lines(&drawing.textbox_blocks, page_index, part_id, out, 0);
        }
    }
}

pub(super) fn collect_inline_drawing_story_lines<'a>(
    para: &'a ParagraphBox,
    page_index: usize,
    part_id: &PartId,
    out: &mut Vec<StoryLineEntry<'a>>,
    depth: usize,
) {
    for line in para.lines.iter() {
        for sp in line.spacers.iter() {
            if let InlineSpacerKind::InlineDrawing(Some(drawing)) = &sp.kind {
                collect_block_story_lines(&drawing.textbox_blocks, page_index, part_id, out, depth);
            }
        }
    }
}

pub(super) fn collect_block_story_lines<'a>(
    blocks: &'a [BlockBox],
    page_index: usize,
    part_id: &PartId,
    out: &mut Vec<StoryLineEntry<'a>>,
    depth: usize,
) {
    if depth > MAX_PARAGRAPH_WALK_DEPTH {
        return;
    }
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                if &p.part_id == part_id {
                    if p.lines.is_empty() {
                        out.push(StoryLineEntry {
                            page_index,
                            para: p.as_ref(),
                            line: None,
                        });
                    } else {
                        for line in p.lines.iter() {
                            out.push(StoryLineEntry {
                                page_index,
                                para: p.as_ref(),
                                line: Some(line),
                            });
                        }
                    }
                }
                collect_inline_drawing_story_lines(p, page_index, part_id, out, depth + 1);
            }
            BlockBox::Table(t) => {
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_block_story_lines(
                            &cell.blocks,
                            page_index,
                            part_id,
                            out,
                            depth + 1,
                        );
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn find_story_line_index(
    entries: &[StoryLineEntry<'_>],
    pos: &CaretPosition,
) -> Option<usize> {
    if let Some(idx) = entries.iter().position(|e| {
        e.para.paragraph_id == pos.paragraph_id
            && e.line.is_some_and(|l| {
                l.utf16_start <= pos.utf16_offset && pos.utf16_offset < l.utf16_end
            })
    }) {
        return Some(idx);
    }
    if let Some(idx) = entries.iter().rposition(|e| {
        e.para.paragraph_id == pos.paragraph_id
            && e.line.is_some_and(|l| {
                l.utf16_start <= pos.utf16_offset && pos.utf16_offset <= l.utf16_end
            })
    }) {
        return Some(idx);
    }
    entries
        .iter()
        .position(|e| e.para.paragraph_id == pos.paragraph_id)
}

pub(super) const fn resolve_line_edge_to_end(direction: CaretDirection, is_rtl: bool) -> bool {
    match direction {
        CaretDirection::Start => false,
        CaretDirection::End => true,
        CaretDirection::Left => is_rtl,
        CaretDirection::Right => !is_rtl,
        CaretDirection::Up | CaretDirection::Down => false,
    }
}

pub(super) fn step_line(
    ctx: CaretMoveContext<'_>,
    focus: &CaretPosition,
    direction: CaretDirection,
    is_rtl: bool,
    preferred_x_pt: &mut Option<f64>,
    proj: MarkupProj<'_>,
) -> Result<CaretPosition, CommandError> {
    match direction {
        CaretDirection::Start
        | CaretDirection::End
        | CaretDirection::Left
        | CaretDirection::Right => step_line_horizontal_edge(ctx, focus, direction, is_rtl, proj),
        CaretDirection::Up | CaretDirection::Down => {
            let up = direction == CaretDirection::Up;
            step_line_vertical(ctx, focus, up, preferred_x_pt, proj)
        }
    }
}

pub(super) fn step_line_horizontal_edge(
    ctx: CaretMoveContext<'_>,
    focus: &CaretPosition,
    direction: CaretDirection,
    para_is_rtl: bool,
    proj: MarkupProj<'_>,
) -> Result<CaretPosition, CommandError> {
    let text = paragraph_text(ctx.part, ctx.index, focus.paragraph_id, proj)?;
    let total_u16 = DocumentSelection::clamp_utf16_to_valid_boundary(&text, u32::MAX);
    let line_opt = ctx.layout.and_then(|layout| {
        let lines = collect_story_lines(layout, &ctx.part.part_id);
        find_story_line_index(&lines, focus).and_then(|idx| lines[idx].line)
    });
    let effective_rtl = line_opt.map_or(para_is_rtl, |l| l.is_rtl);
    let to_end = resolve_line_edge_to_end(direction, effective_rtl);
    let raw_off = line_opt.map_or(if to_end { total_u16 } else { 0 }, |line| {
        if to_end {
            line.utf16_end
        } else {
            line.utf16_start
        }
    });
    let snapped = DocumentSelection::snap_to_grapheme(&text, raw_off, false);
    Ok(CaretPosition {
        part_id: focus.part_id.clone(),
        paragraph_id: focus.paragraph_id,
        utf16_offset: snapped,
    })
}

pub(super) fn step_line_vertical(
    ctx: CaretMoveContext<'_>,
    focus: &CaretPosition,
    up: bool,
    preferred_x_pt: &mut Option<f64>,
    proj: MarkupProj<'_>,
) -> Result<CaretPosition, CommandError> {
    let Some(layout) = ctx.layout else {
        let Some(adj) = adjacent_paragraph(ctx.index, focus.paragraph_id, !up) else {
            return Ok(focus.clone());
        };
        let adj_text = paragraph_text(ctx.part, ctx.index, adj, proj)?;
        let off = DocumentSelection::snap_to_grapheme(&adj_text, focus.utf16_offset, false);
        return Ok(CaretPosition {
            part_id: focus.part_id.clone(),
            paragraph_id: adj,
            utf16_offset: off,
        });
    };

    let lines = collect_story_lines(layout, &ctx.part.part_id);
    let Some(cur_idx) = find_story_line_index(&lines, focus) else {
        return Ok(focus.clone());
    };
    let target_x = *preferred_x_pt.get_or_insert_with(|| {
        caret_at(layout, focus).map_or(lines[cur_idx].para.empty_caret_x_pt, |r| r.x_pt)
    });

    let target_idx = if up {
        if cur_idx == 0 {
            return Ok(CaretPosition {
                part_id: focus.part_id.clone(),
                paragraph_id: lines[0].para.paragraph_id,
                utf16_offset: 0,
            });
        }
        cur_idx - 1
    } else {
        if cur_idx + 1 >= lines.len() {
            let last_id = lines[cur_idx].para.paragraph_id;
            let text = paragraph_text(ctx.part, ctx.index, last_id, proj)?;
            let end_off = DocumentSelection::clamp_utf16_to_valid_boundary(&text, u32::MAX);
            return Ok(CaretPosition {
                part_id: focus.part_id.clone(),
                paragraph_id: last_id,
                utf16_offset: end_off,
            });
        }
        cur_idx + 1
    };

    let target = &lines[target_idx];
    let target_para_id = target.para.paragraph_id;
    let target_text = paragraph_text(ctx.part, ctx.index, target_para_id, proj)?;
    let Some(line) = target.line else {
        return Ok(CaretPosition {
            part_id: focus.part_id.clone(),
            paragraph_id: target_para_id,
            utf16_offset: 0,
        });
    };

    let mid_y = (line.rect.y0 + line.rect.y1) * 0.5;
    let raw_off = hit_test(
        layout,
        target.page_index,
        Point::new(target_x, mid_y),
        HitTestScope::All,
    )
    .filter(|h| h.position.part_id == ctx.part.part_id && h.position.paragraph_id == target_para_id)
    .map_or_else(
        || fallback_line_x_offset(line, target_x),
        |h| h.position.utf16_offset,
    );
    let snapped = DocumentSelection::snap_to_grapheme(&target_text, raw_off, false);
    Ok(CaretPosition {
        part_id: focus.part_id.clone(),
        paragraph_id: target_para_id,
        utf16_offset: snapped,
    })
}

pub(super) fn fallback_line_x_offset(line: &LineBox, target_x: f64) -> u32 {
    if target_x <= line.rect.x0 {
        if line.is_rtl {
            line.utf16_end
        } else {
            line.utf16_start
        }
    } else if line.is_rtl {
        line.utf16_start
    } else {
        line.utf16_end
    }
}
