use super::{
    BTreeMap, BTreeSet, ClipBlock, ClipCell, ClipDocument, ClipInline, ClipLink, ClipParagraph,
    ClipTable, ClipboardPayload, CommandError, EditorSession, EmbeddedObjectKind, InlineSliceCtx,
    MAX_BLOCK_WALK_DEPTH, MAX_INLINE_DEPTH, MAX_TABLE_COLS, NodeId, NodeKind, OoxmlElement,
    OoxmlNode, OoxmlPackage, OoxmlPart, OoxmlProperty, OrderedSelection, ParagraphOffsetMap,
    PartId, PasteMode, RangeExportCtx, StoreRejection, StoryScope, TableCellVerticalAlignment,
    TargetMode, XmlNamespace, build_payload_from_clip_doc, enforce_payload_pre_bounds,
    ensure_paste_editable, extract_drawing_image, extract_paragraph_d8, extract_run_elem_d8_props,
    find_element_in_part, is_skipped_visible_elem, is_valid_xml_text, materialize_clip_document,
    normalize_hex_color, parse_payload_by_priority, read_embedded_object_summary,
    resolve_internal_target, run_has_vanish, sanitize_hyperlink_url, selected_paragraphs,
    story_part,
};

/// Exports the active selection (text range, table cell range, or selected drawing) into [`ClipboardPayload`].
pub fn export_selection_to_clipboard(
    session: &EditorSession,
) -> Result<ClipboardPayload, CommandError> {
    let sel = session.selection();
    if sel.is_collapsed() && sel.selected_drawing().is_none() {
        return Ok(ClipboardPayload::default());
    }
    let story = sel.story();
    let Some(part) = story_part(session.package(), story) else {
        return Err(CommandError::BadRequest(format!(
            "missing story part for `{story:?}`"
        )));
    };
    let part_id = story_part_id(session.package(), story).ok_or_else(|| {
        CommandError::BadRequest(format!("missing story part id for `{story:?}`"))
    })?;

    if let Some(drawing_id) = sel.selected_drawing()
        && sel.is_caret_collapsed()
    {
        return export_selected_drawing(session.package(), &part_id, part, drawing_id);
    }

    if !sel.table_cells().is_empty() {
        let clip_doc =
            export_table_cells_selection(session.package(), &part_id, part, sel.table_cells())?;
        return build_payload_from_clip_doc(&clip_doc, None);
    }

    let ordered = session.ordered_selection();
    let clip_doc = export_range_selection(session, &part_id, part, story, &ordered)?;
    build_payload_from_clip_doc(&clip_doc, None)
}

/// Validates, sanitizes, and pastes `payload` into the active selection in one atomic undo entry.
pub fn import_clipboard_payload(
    session: &mut EditorSession,
    payload: &ClipboardPayload,
    mode: PasteMode,
) -> Result<(), CommandError> {
    let _ = import_clipboard_payload_changed(session, payload, mode)?;
    Ok(())
}

/// Validates, sanitizes, and pastes `payload`, returning whether the package was mutated.
pub(crate) fn import_clipboard_payload_changed(
    session: &mut EditorSession,
    payload: &ClipboardPayload,
    mode: PasteMode,
) -> Result<bool, CommandError> {
    enforce_payload_pre_bounds(payload)?;
    ensure_paste_editable(session)?;
    let mut doc = parse_payload_by_priority(payload, mode, session.resource_limits())?;
    if let [ClipBlock::Paragraph(para)] = doc.blocks.as_mut_slice()
        && let [ClipInline::Run { text, .. }] = para.items.as_mut_slice()
        && let Some(formatted) = crate::commands::editing::postal_insertion(session, text)
    {
        *text = formatted;
    }
    if doc.blocks.is_empty() {
        return Ok(false);
    }
    materialize_clip_document(session, &doc, mode)
}

pub(super) fn story_part_id(pkg: &OoxmlPackage, scope: &StoryScope) -> Option<PartId> {
    match scope {
        StoryScope::Body => Some(pkg.main_part_id().clone()),
        StoryScope::HeaderFooter { rel_id } => {
            let rel = pkg
                .relationships()
                .find_by_id(Some(pkg.main_part_id()), rel_id)?;
            resolve_internal_target(Some(pkg.main_part_id()), &rel.raw_target).ok()
        }
        StoryScope::NotesPart { note_kind } => {
            let name = match note_kind {
                rocx_store::NoteKind::Footnote => "word/footnotes.xml",
                rocx_store::NoteKind::Endnote => "word/endnotes.xml",
            };
            PartId::new(name).ok()
        }
        StoryScope::Comments => PartId::new("word/comments.xml").ok(),
    }
}

pub(super) fn export_selected_drawing(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    part: &OoxmlPart,
    drawing_id: NodeId,
) -> Result<ClipboardPayload, CommandError> {
    let drawing = find_element_in_part(part, drawing_id)
        .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?;
    if let Some(img) = extract_drawing_image(pkg, part_id, drawing)? {
        let ppr = if img.props.anchor.is_none() {
            find_enclosing_paragraph_elem(&part.root, drawing_id, None, 0)
                .map(|para| {
                    extract_paragraph_d8(para)
                        .into_iter()
                        .filter(|p| p.local_name == "jc")
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let png_override = (img.content_type == "image/png").then(|| img.bytes.clone());
        let clip_doc = ClipDocument {
            blocks: vec![ClipBlock::Paragraph(ClipParagraph {
                ppr,
                items: vec![ClipInline::Image(Box::new(img))],
            })],
        };
        let mut payload = build_payload_from_clip_doc(&clip_doc, png_override)?;
        if payload.plain_text.as_deref().is_some_and(str::is_empty) {
            payload.plain_text = None;
        }
        return Ok(payload);
    }
    if let Some(summary) = read_embedded_object_summary(pkg, part_id, drawing, None) {
        let link = summary.online_url.as_deref().map(|u| ClipLink {
            url: Some(u.to_owned()),
            anchor: None,
            tooltip: None,
        });
        let text = match summary.kind {
            EmbeddedObjectKind::OnlineMedia => summary.label,
            _ => format!("{} ({})", summary.label, summary.kind_badge),
        };
        let clip_doc = ClipDocument {
            blocks: vec![ClipBlock::Paragraph(ClipParagraph {
                ppr: Vec::new(),
                items: vec![ClipInline::Run {
                    text,
                    rpr: Vec::new(),
                    link,
                }],
            })],
        };
        return build_payload_from_clip_doc(&clip_doc, None);
    }
    Err(CommandError::BadRequest(
        "selected drawing has no valid embedded raster image".to_owned(),
    ))
}

fn find_enclosing_paragraph_elem<'a>(
    elem: &'a OoxmlElement,
    target_id: NodeId,
    enclosing_para: Option<&'a OoxmlElement>,
    depth: usize,
) -> Option<&'a OoxmlElement> {
    if depth > MAX_BLOCK_WALK_DEPTH {
        return None;
    }
    if elem.id == target_id {
        return enclosing_para;
    }
    let next_para = if elem.kind == NodeKind::Paragraph {
        Some(elem)
    } else {
        enclosing_para
    };
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find_map(|c| find_enclosing_paragraph_elem(c, target_id, next_para, depth + 1))
}

pub(super) fn export_table_cells_selection(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    part: &OoxmlPart,
    selected_cells: &[NodeId],
) -> Result<ClipDocument, CommandError> {
    let cell_set: BTreeSet<NodeId> = selected_cells.iter().copied().collect();
    let Some(table) = find_first_table_with_cells(&part.root, &cell_set, 0) else {
        return Ok(ClipDocument::default());
    };
    let mut widths = extract_table_grid_widths(table);
    let mut rows = Vec::new();
    let mut min_col = usize::MAX;
    let mut max_col = 0usize;
    let mut raw_rows: Vec<(usize, Vec<(usize, &OoxmlElement)>)> = Vec::new();
    let mut cell_spans: BTreeMap<NodeId, usize> = BTreeMap::new();

    for (r_idx, child) in table.children.iter().enumerate() {
        let Some(tr) = child.as_element().filter(|e| e.kind == NodeKind::TableRow) else {
            continue;
        };
        let mut grid_c = 0usize;
        let mut selected_in_row = Vec::new();
        for tc_node in &tr.children {
            let Some(tc) = tc_node
                .as_element()
                .filter(|e| e.kind == NodeKind::TableCell)
            else {
                continue;
            };
            let span = extract_tc_grid_span(tc);
            if cell_set.contains(&tc.id) {
                min_col = min_col.min(grid_c);
                max_col = max_col.max(grid_c + span.saturating_sub(1));
                cell_spans.insert(tc.id, span);
                selected_in_row.push((grid_c, tc.as_ref()));
            }
            grid_c = grid_c.saturating_add(span);
        }
        if !selected_in_row.is_empty() {
            raw_rows.push((r_idx, selected_in_row));
        }
    }

    if raw_rows.is_empty() {
        return Ok(ClipDocument::default());
    }
    if min_col <= max_col && max_col < widths.len() {
        widths = widths[min_col..=max_col].to_vec();
    }

    for (_, row_cells) in raw_rows {
        let mut cells_out = Vec::new();
        for (_, tc) in row_cells {
            let span = cell_spans.get(&tc.id).copied().unwrap_or(1);
            cells_out.push(extract_clip_cell(pkg, part_id, tc, span)?);
        }
        rows.push(cells_out);
    }

    Ok(ClipDocument {
        blocks: vec![ClipBlock::Table(ClipTable {
            column_widths_twips: widths,
            rows,
        })],
    })
}

pub(super) fn find_first_table_with_cells<'a>(
    elem: &'a OoxmlElement,
    cells: &BTreeSet<NodeId>,
    depth: usize,
) -> Option<&'a OoxmlElement> {
    if depth > MAX_BLOCK_WALK_DEPTH {
        return None;
    }
    if elem.kind == NodeKind::Table && elem_contains_any(elem, cells, 0) {
        return Some(elem);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_first_table_with_cells(ce, cells, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

pub(super) fn elem_contains_any(elem: &OoxmlElement, ids: &BTreeSet<NodeId>, depth: usize) -> bool {
    if depth > MAX_BLOCK_WALK_DEPTH {
        return false;
    }
    if ids.contains(&elem.id) {
        return true;
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|c| elem_contains_any(c, ids, depth + 1))
}

pub(crate) fn export_range_selection(
    session: &EditorSession,
    part_id: &PartId,
    part: &OoxmlPart,
    story: &StoryScope,
    ordered: &OrderedSelection,
) -> Result<ClipDocument, CommandError> {
    let pids = selected_paragraphs(session, story, ordered)?;
    if pids.is_empty() {
        return Ok(ClipDocument::default());
    }
    let mode = session.markup_mode();
    let filter = session.markup_filter();
    let mut ranges: BTreeMap<NodeId, Vec<(usize, usize)>> = BTreeMap::new();
    for (idx, &pid) in pids.iter().enumerate() {
        let Some(para) = find_element_in_part(part, pid) else {
            continue;
        };
        let map = ParagraphOffsetMap::build_in_part(part, para, mode, filter);
        let s_proj = if idx == 0 {
            usize::try_from(ordered.start.utf16_offset).unwrap_or(0)
        } else {
            0
        };
        let e_proj = if idx + 1 == pids.len() {
            usize::try_from(ordered.end.utf16_offset)
                .unwrap_or(map.total_proj())
                .min(map.total_proj())
        } else {
            map.total_proj()
        };
        ranges.insert(pid, map.proj_to_final_ranges(s_proj, e_proj));
    }

    let mut blocks = Vec::new();
    let mut ctx = RangeExportCtx {
        pkg: session.package(),
        part_id,
        ranges: &ranges,
        blocks: &mut blocks,
    };
    collect_blocks_in_container(&part.root, 0, &mut ctx)?;
    Ok(ClipDocument { blocks })
}

pub(super) fn collect_blocks_in_container(
    elem: &OoxmlElement,
    depth: usize,
    ctx: &mut RangeExportCtx<'_>,
) -> Result<(), CommandError> {
    if depth > MAX_BLOCK_WALK_DEPTH {
        return Ok(());
    }
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if matches!(
            ce.kind,
            NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom
        ) || ce.is_wml("sectPr")
        {
            continue;
        }
        if ce.kind == NodeKind::Paragraph {
            if let Some(sel_ranges) = ctx.ranges.get(&ce.id) {
                let p = extract_clip_paragraph_slice(ctx.pkg, ctx.part_id, ce, sel_ranges)?;
                ctx.blocks.push(ClipBlock::Paragraph(p));
            }
            continue;
        }
        if ce.kind == NodeKind::Table {
            if !subtree_touches_selected_paras(ce, ctx.ranges, 0) {
                continue;
            }
            if single_cell_contains_all_selected(ce, ctx.ranges) {
                collect_blocks_in_container(ce, depth + 1, ctx)?;
            } else {
                let tbl = export_partial_or_full_table(ctx.pkg, ctx.part_id, ce, ctx.ranges)?;
                if !tbl.rows.is_empty() {
                    ctx.blocks.push(ClipBlock::Table(tbl));
                }
            }
            continue;
        }
        if ce.kind == NodeKind::ContentControl {
            if let Some(content) = ce
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            {
                collect_blocks_in_container(content, depth + 1, ctx)?;
            }
            continue;
        }
        collect_blocks_in_container(ce, depth + 1, ctx)?;
    }
    Ok(())
}

pub(super) fn subtree_touches_selected_paras(
    elem: &OoxmlElement,
    ranges: &BTreeMap<NodeId, Vec<(usize, usize)>>,
    depth: usize,
) -> bool {
    if depth > MAX_BLOCK_WALK_DEPTH {
        return false;
    }
    if elem.kind == NodeKind::Paragraph {
        return ranges.contains_key(&elem.id);
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|c| subtree_touches_selected_paras(c, ranges, depth + 1))
}

pub(super) fn single_cell_contains_all_selected(
    table: &OoxmlElement,
    ranges: &BTreeMap<NodeId, Vec<(usize, usize)>>,
) -> bool {
    for child in &table.children {
        let Some(tr) = child.as_element().filter(|e| e.kind == NodeKind::TableRow) else {
            continue;
        };
        for tc_node in &tr.children {
            let Some(tc) = tc_node
                .as_element()
                .filter(|e| e.kind == NodeKind::TableCell)
            else {
                continue;
            };
            let count = count_selected_paras_in(tc, ranges, 0);
            if count == ranges.len() && count > 0 {
                return true;
            }
            if count > 0 {
                return false;
            }
        }
    }
    false
}

pub(super) fn count_selected_paras_in(
    elem: &OoxmlElement,
    ranges: &BTreeMap<NodeId, Vec<(usize, usize)>>,
    depth: usize,
) -> usize {
    if depth > MAX_BLOCK_WALK_DEPTH {
        return 0;
    }
    if elem.kind == NodeKind::Paragraph {
        return usize::from(ranges.contains_key(&elem.id));
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|c| count_selected_paras_in(c, ranges, depth + 1))
        .sum()
}

pub(super) fn export_partial_or_full_table(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    table: &OoxmlElement,
    ranges: &BTreeMap<NodeId, Vec<(usize, usize)>>,
) -> Result<ClipTable, CommandError> {
    let widths = extract_table_grid_widths(table);
    let mut rows = Vec::new();
    for child in &table.children {
        let Some(tr) = child.as_element().filter(|e| e.kind == NodeKind::TableRow) else {
            continue;
        };
        if !subtree_touches_selected_paras(tr, ranges, 0) {
            continue;
        }
        let mut row_cells = Vec::new();
        for tc_node in &tr.children {
            let Some(tc) = tc_node
                .as_element()
                .filter(|e| e.kind == NodeKind::TableCell)
            else {
                continue;
            };
            let span = extract_tc_grid_span(tc);
            row_cells.push(extract_clip_cell(pkg, part_id, tc, span)?);
        }
        rows.push(row_cells);
    }
    Ok(ClipTable {
        column_widths_twips: widths,
        rows,
    })
}

pub(super) fn extract_table_grid_widths(table: &OoxmlElement) -> Vec<i32> {
    let Some(grid) = table.children.iter().find_map(|c| {
        c.as_element()
            .filter(|e| e.kind == NodeKind::TableGrid || e.is_wml("tblGrid"))
    }) else {
        return Vec::new();
    };
    grid.children
        .iter()
        .filter_map(|c| c.as_element().filter(|e| e.is_wml("gridCol")))
        .filter_map(|e| e.wml_attr("w").and_then(|v| v.parse::<i32>().ok()))
        .collect()
}

pub(super) fn extract_tc_grid_span(tc: &OoxmlElement) -> usize {
    tc.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("tcPr")))
        .and_then(|pr| {
            pr.children
                .iter()
                .find_map(|c| c.as_element().filter(|e| e.is_wml("gridSpan")))
                .and_then(|gs| gs.wml_attr("val"))
                .and_then(|v| v.parse::<usize>().ok())
        })
        .unwrap_or(1)
        .clamp(1, MAX_TABLE_COLS)
}

pub(super) fn extract_clip_cell(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    tc: &OoxmlElement,
    colspan: usize,
) -> Result<ClipCell, CommandError> {
    let mut fill_hex = None;
    let mut v_align = None;
    if let Some(pr) = tc
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("tcPr")))
    {
        fill_hex = pr
            .children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("shd")))
            .and_then(|shd| shd.wml_attr("fill"))
            .and_then(normalize_hex_color);
        v_align = pr
            .children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("vAlign")))
            .and_then(|va| va.wml_attr("val"))
            .and_then(|v| match v {
                "top" => Some(TableCellVerticalAlignment::Top),
                "center" => Some(TableCellVerticalAlignment::Center),
                "bottom" => Some(TableCellVerticalAlignment::Bottom),
                _ => None,
            });
    }

    let mut paragraphs = Vec::new();
    for child in &tc.children {
        if let Some(p) = child.as_element().filter(|e| e.kind == NodeKind::Paragraph) {
            paragraphs.push(extract_clip_paragraph_slice(
                pkg,
                part_id,
                p,
                &[(0usize, usize::MAX)],
            )?);
        }
    }
    if paragraphs.is_empty() {
        paragraphs.push(ClipParagraph::default());
    }

    Ok(ClipCell {
        colspan,
        rowspan: 1,
        fill_hex,
        v_align,
        paragraphs,
    })
}

pub(super) fn extract_clip_paragraph_slice(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    para: &OoxmlElement,
    sel_ranges: &[(usize, usize)],
) -> Result<ClipParagraph, CommandError> {
    let ppr = extract_paragraph_d8(para);
    let mut items = Vec::new();
    let mut cursor_u16 = 0usize;
    let mut ctx = InlineSliceCtx {
        pkg,
        part_id,
        sel_ranges,
        cursor_u16: &mut cursor_u16,
        items: &mut items,
    };
    walk_inline_slice(&para.children, 0, None, &[], false, &mut ctx)?;
    Ok(ClipParagraph { ppr, items })
}

pub(super) fn range_contains_span(ranges: &[(usize, usize)], start: usize, end: usize) -> bool {
    ranges.iter().any(|&(rs, re)| start >= rs && end <= re)
}

pub(super) fn walk_inline_slice(
    nodes: &[OoxmlNode],
    depth: usize,
    link: Option<&ClipLink>,
    rpr: &[OoxmlProperty],
    vanished: bool,
    ctx: &mut InlineSliceCtx<'_>,
) -> Result<(), CommandError> {
    if depth > MAX_INLINE_DEPTH {
        return Ok(());
    }
    for node in nodes {
        let Some(elem) = node.as_element() else {
            continue;
        };
        if is_skipped_visible_elem(elem) || elem.is_wml("txbxContent") {
            continue;
        }
        if elem.kind == NodeKind::Hyperlink {
            let next_link = resolve_hyperlink_from_elem(ctx.pkg, ctx.part_id, elem);
            walk_inline_slice(
                &elem.children,
                depth + 1,
                next_link.as_ref().or(link),
                rpr,
                vanished,
                ctx,
            )?;
            continue;
        }
        if elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r")) {
            let run_props = extract_run_elem_d8_props(elem);
            let next_vanish = vanished || run_has_vanish(elem);
            walk_inline_slice(
                &elem.children,
                depth + 1,
                link,
                &run_props,
                next_vanish,
                ctx,
            )?;
            continue;
        }
        if elem.kind == NodeKind::Text || (elem.kind == NodeKind::Generic && elem.is_wml("t")) {
            push_sliced_text(elem, link, rpr, vanished, ctx);
            continue;
        }
        if elem.kind == NodeKind::Tab || elem.is_wml("tab") {
            let pos = *ctx.cursor_u16;
            *ctx.cursor_u16 += 1;
            if !vanished && range_contains_span(ctx.sel_ranges, pos, pos + 1) {
                ctx.items.push(ClipInline::Tab {
                    rpr: rpr.to_vec(),
                    link: link.cloned(),
                });
            }
            continue;
        }
        if elem.kind == NodeKind::HardBreak || elem.is_wml("br") || elem.is_wml("cr") {
            let pos = *ctx.cursor_u16;
            *ctx.cursor_u16 += 1;
            if !vanished && range_contains_span(ctx.sel_ranges, pos, pos + 1) {
                ctx.items.push(ClipInline::Break {
                    rpr: rpr.to_vec(),
                    link: link.cloned(),
                });
            }
            continue;
        }
        if elem.kind == NodeKind::Drawing || elem.is_wml("drawing") {
            let pos = *ctx.cursor_u16;
            *ctx.cursor_u16 += 1;
            if !vanished
                && range_contains_span(ctx.sel_ranges, pos, pos + 1)
                && let Some(img) = extract_drawing_image(ctx.pkg, ctx.part_id, elem)?
            {
                ctx.items.push(ClipInline::Image(Box::new(img)));
            }
            continue;
        }
        if is_unit_placeholder(elem) {
            *ctx.cursor_u16 += 1;
            continue;
        }
        if elem.kind == NodeKind::ContentControl {
            if let Some(content) = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            {
                walk_inline_slice(&content.children, depth + 1, link, rpr, vanished, ctx)?;
            }
            continue;
        }
        walk_inline_slice(&elem.children, depth + 1, link, rpr, vanished, ctx)?;
    }
    Ok(())
}

pub(super) fn is_unit_placeholder(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::NoteReference
        || elem.kind == NodeKind::EmbeddedObject
        || (elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "footnoteReference"
                    | "endnoteReference"
                    | "noBreakHyphen"
                    | "softHyphen"
                    | "sym"
                    | "object"
            ))
}

pub(super) fn push_sliced_text(
    elem: &OoxmlElement,
    link: Option<&ClipLink>,
    rpr: &[OoxmlProperty],
    vanished: bool,
    ctx: &mut InlineSliceCtx<'_>,
) {
    let mut chunk = String::new();
    for t in elem.children.iter().filter_map(OoxmlNode::as_text) {
        for ch in t.value.chars() {
            let s = *ctx.cursor_u16;
            let len16 = ch.len_utf16();
            *ctx.cursor_u16 = s + len16;
            if !vanished && range_contains_span(ctx.sel_ranges, s, s + len16) {
                chunk.push(ch);
            } else if !chunk.is_empty() {
                ctx.items.push(ClipInline::Run {
                    text: std::mem::take(&mut chunk),
                    rpr: rpr.to_vec(),
                    link: link.cloned(),
                });
            }
        }
    }
    if !chunk.is_empty() {
        ctx.items.push(ClipInline::Run {
            text: chunk,
            rpr: rpr.to_vec(),
            link: link.cloned(),
        });
    }
}

pub(super) fn resolve_hyperlink_from_elem(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    elem: &OoxmlElement,
) -> Option<ClipLink> {
    let url = elem
        .attr(&XmlNamespace::Rels, "id")
        .and_then(|rid| pkg.relationships().find_by_id(Some(part_id), rid))
        .filter(|rel| rel.target_mode == TargetMode::External)
        .and_then(|rel| sanitize_hyperlink_url(&rel.raw_target));
    let anchor = elem
        .wml_attr("anchor")
        .filter(|a| !a.is_empty() && is_valid_xml_text(a))
        .map(ToOwned::to_owned);
    let tooltip = elem
        .wml_attr("tooltip")
        .filter(|t| is_valid_xml_text(t))
        .map(ToOwned::to_owned);
    if url.is_none() && anchor.is_none() {
        return None;
    }
    Some(ClipLink {
        url,
        anchor,
        tooltip,
    })
}
