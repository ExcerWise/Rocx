use super::{
    Arc, BTreeMap, BTreeSet, BlockBox, CanonicalIndex, CellBlockWalkState, DocumentLayout,
    ExportSession, HeaderFooterBox, InlineCollector, InlineRenderContext, InlineRenderMode,
    InlineSpacerKind, IoError, LayoutBlockCtx, ListCounters, MAX_TABLE_COLS, MAX_WALK_DEPTH,
    MarkdownDocumentBuilder, MceContext, MceScope, NodeId, NodeKind, OoxmlElement, OoxmlNode,
    PageFieldValues, ParagraphBox, ParagraphEmitInput, PartId, PrevBlockKind, RenderedCell,
    TableColAlign, emit_styled_paragraph, find_sdt_content, find_wml_child, find_wml_val,
    is_skipped_block, is_transparent_block_wrapper, part_name_key, render_inline_atoms,
    render_layout_table, slice_atoms_by_utf16,
};

pub(super) fn format_task_prefix(trimmed: &str) -> String {
    if let Some(rest) = trimmed.strip_prefix('\u{2611}') {
        format!("[x]{rest}")
    } else if let Some(rest) = trimmed.strip_prefix('\u{2610}') {
        format!("[ ]{rest}")
    } else {
        trimmed.to_owned()
    }
}

pub(super) fn collect_logical_table_cells_for_row<'a>(
    mce: &MceContext,
    row_el: &'a OoxmlElement,
    row_scope: &MceScope,
) -> Vec<(&'a OoxmlElement, MceScope)> {
    mce.logical_children(&row_el.children, row_scope, 0, MAX_WALK_DEPTH)
        .iter(row_scope)
        .filter_map(|item| {
            let cell_el = item.node.as_element()?;
            if cell_el.kind != NodeKind::TableCell && !cell_el.is_wml("tc") {
                return None;
            }
            Some((
                cell_el.as_ref(),
                item.scope.push_element(cell_el).into_owned(),
            ))
        })
        .collect()
}

pub(super) fn render_logical_table(
    session: &mut ExportSession<'_>,
    part_id: &PartId,
    tbl: &OoxmlElement,
    mce_scope: &MceScope,
    table_depth: usize,
) -> Result<String, IoError> {
    let mce = MceContext::standard();
    let logical_rows = mce.logical_children(&tbl.children, mce_scope, 0, MAX_WALK_DEPTH);
    let mut rows: Vec<Vec<RenderedCell>> = Vec::new();
    for item in logical_rows.iter(mce_scope) {
        session.cancel().check()?;
        let Some(row_el) = item.node.as_element() else {
            continue;
        };
        if (row_el.kind != NodeKind::TableRow && !row_el.is_wml("tr"))
            || is_deleted_table_row(row_el)
        {
            continue;
        }
        let row_scope = item.scope.push_element(row_el);
        let mut cells = Vec::new();
        for (cell_el, cell_scope) in
            collect_logical_table_cells_for_row(&mce, row_el, row_scope.as_ref())
        {
            cells.push(render_logical_cell(
                session,
                part_id,
                cell_el,
                &cell_scope,
                table_depth,
            )?);
        }
        if !cells.is_empty() {
            rows.push(cells);
        }
    }

    Ok(format_gfm_pipe_table(&rows))
}

pub(super) fn render_logical_cell(
    session: &mut ExportSession<'_>,
    part_id: &PartId,
    cell: &OoxmlElement,
    mce_scope: &MceScope,
    table_depth: usize,
) -> Result<RenderedCell, IoError> {
    let tc_pr = find_wml_child(cell, "tcPr").map(Arc::as_ref);
    let grid_span = tc_pr
        .and_then(|pr| find_wml_val(pr, "gridSpan"))
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, MAX_TABLE_COLS);

    let mut cell_parts = Vec::new();
    let mut alignment = TableColAlign::Unspecified;
    let mut walk_state = CellBlockWalkState {
        part_id,
        table_depth,
        alignment: &mut alignment,
        out: &mut cell_parts,
    };
    collect_cell_block_parts(session, &cell.children, mce_scope, 0, &mut walk_state)?;

    Ok(RenderedCell {
        text: cell_parts.join("<br>"),
        grid_span,
        alignment,
    })
}

pub(super) fn collect_cell_block_parts(
    session: &mut ExportSession<'_>,
    children: &[OoxmlNode],
    mce_scope: &MceScope,
    depth: usize,
    state: &mut CellBlockWalkState<'_>,
) -> Result<(), IoError> {
    if depth > MAX_WALK_DEPTH {
        return Ok(());
    }
    let mce = MceContext::standard();
    let logical = mce.logical_children(children, mce_scope, depth, MAX_WALK_DEPTH);
    for item in logical.iter(mce_scope) {
        session.cancel().check()?;
        let Some(el) = item.node.as_element() else {
            continue;
        };
        if is_skipped_block(el) {
            continue;
        }
        let elem_scope = item.scope.push_element(el);
        match el.kind {
            NodeKind::Paragraph => {
                let p_pr = find_wml_child(el, "pPr").map(Arc::as_ref);
                let meta = session.styles.resolve_paragraph_meta(p_pr);
                if *state.alignment == TableColAlign::Unspecified
                    && meta.alignment != TableColAlign::Unspecified
                {
                    *state.alignment = meta.alignment;
                }
                let mut collector = InlineCollector::from_session_in_scope(
                    session,
                    state.part_id,
                    elem_scope.into_owned(),
                    meta.base_run,
                    false,
                );
                collector.walk_children(&el.children, 0, None);
                let atoms = collector.atoms;
                let rendered = render_inline_atoms(
                    session,
                    &atoms,
                    InlineRenderContext {
                        part_id: state.part_id,
                        mode: InlineRenderMode::TableCell,
                        page_fields: None,
                        page_note_refs: None,
                    },
                )?;
                let trimmed = rendered.trim();
                if !trimmed.is_empty() {
                    state.out.push(trimmed.to_owned());
                }
            }
            NodeKind::Table => {
                session.warn_loss(
                    state.part_id,
                    "nested table inside table cell linearized to plain text",
                );
                let linearized = linearize_nested_table(
                    session,
                    state.part_id,
                    el,
                    elem_scope.as_ref(),
                    state.table_depth + 1,
                )?;
                if !linearized.is_empty() {
                    state.out.push(linearized);
                }
            }
            NodeKind::ContentControl => {
                if let Some(content) = find_sdt_content(el) {
                    let c_scope = elem_scope.push_element(content);
                    collect_cell_block_parts(
                        session,
                        &content.children,
                        c_scope.as_ref(),
                        depth + 1,
                        state,
                    )?;
                }
            }
            NodeKind::RevisionInsert | NodeKind::RevisionMoveTo => {
                collect_cell_block_parts(
                    session,
                    &el.children,
                    elem_scope.as_ref(),
                    depth + 1,
                    state,
                )?;
            }
            NodeKind::Generic if is_transparent_block_wrapper(el) => {
                collect_cell_block_parts(
                    session,
                    &el.children,
                    elem_scope.as_ref(),
                    depth + 1,
                    state,
                )?;
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn linearize_nested_table(
    session: &mut ExportSession<'_>,
    part_id: &PartId,
    tbl: &OoxmlElement,
    mce_scope: &MceScope,
    table_depth: usize,
) -> Result<String, IoError> {
    if table_depth > MAX_WALK_DEPTH {
        return Ok(String::new());
    }
    let mce = MceContext::standard();
    let logical_rows = mce.logical_children(&tbl.children, mce_scope, 0, MAX_WALK_DEPTH);
    let mut row_texts = Vec::new();
    for item in logical_rows.iter(mce_scope) {
        session.cancel().check()?;
        let Some(row_el) = item.node.as_element() else {
            continue;
        };
        if (row_el.kind != NodeKind::TableRow && !row_el.is_wml("tr"))
            || is_deleted_table_row(row_el)
        {
            continue;
        }
        let row_scope = item.scope.push_element(row_el);
        let mut cell_texts = Vec::new();
        for (cell_el, cell_scope) in
            collect_logical_table_cells_for_row(&mce, row_el, row_scope.as_ref())
        {
            let rendered =
                render_logical_cell(session, part_id, cell_el, &cell_scope, table_depth)?;
            if !rendered.text.is_empty() {
                cell_texts.push(rendered.text);
            }
        }
        if !cell_texts.is_empty() {
            row_texts.push(cell_texts.join(" ; "));
        }
    }
    Ok(row_texts.join("<br>"))
}

pub(super) fn format_gfm_pipe_table(rows: &[Vec<RenderedCell>]) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let col_count = rows
        .iter()
        .map(|row| row.iter().map(|c| c.grid_span).sum::<usize>())
        .max()
        .unwrap_or(0)
        .clamp(0, MAX_TABLE_COLS);
    if col_count == 0 {
        return String::new();
    }

    let mut alignments = vec![TableColAlign::Unspecified; col_count];
    for row in rows {
        let mut col = 0;
        for cell in row {
            if col >= col_count {
                break;
            }
            if alignments[col] == TableColAlign::Unspecified
                && cell.alignment != TableColAlign::Unspecified
            {
                alignments[col] = cell.alignment;
            }
            col += cell.grid_span;
        }
    }

    let mut lines = Vec::with_capacity(rows.len() + 1);
    for (row_idx, row) in rows.iter().enumerate() {
        let mut expanded: Vec<&str> = Vec::with_capacity(col_count);
        for cell in row {
            if expanded.len() >= col_count {
                break;
            }
            expanded.push(&cell.text);
            for _ in 1..cell.grid_span {
                if expanded.len() < col_count {
                    expanded.push("");
                }
            }
        }
        while expanded.len() < col_count {
            expanded.push("");
        }
        lines.push(format_pipe_row(&expanded));
        if row_idx == 0 {
            let sep: Vec<&str> = alignments.iter().map(|a| a.gfm_separator()).collect();
            lines.push(format_pipe_row(&sep));
        }
    }
    lines.join("\n")
}

pub(super) fn format_pipe_row(cells: &[&str]) -> String {
    let mut line = String::from("|");
    for cell in cells {
        line.push(' ');
        if !cell.is_empty() {
            line.push_str(cell);
            line.push(' ');
        }
        line.push('|');
    }
    line
}

pub(super) fn is_deleted_table_row(row_el: &OoxmlElement) -> bool {
    find_wml_child(row_el, "trPr").is_some_and(|tr_pr| find_wml_child(tr_pr, "del").is_some())
}

// ---------------------------------------------------------------------------
// Footnote & Endnote Definitions
// ---------------------------------------------------------------------------

pub(super) fn append_note_definitions(
    session: &mut ExportSession<'_>,
    order: &[(bool, i32)],
    builder: &mut MarkdownDocumentBuilder,
) -> Result<(), IoError> {
    for &(is_footnote, note_id) in order {
        session.cancel().check()?;
        let Some(label) = session
            .note_tracker
            .labels
            .get(&(is_footnote, note_id))
            .cloned()
        else {
            continue;
        };
        let Some(entry) = session.notes.get(is_footnote, note_id) else {
            continue;
        };
        let note_part_id = entry.part_id.clone();
        let note_elem = entry.element;

        let note_scope =
            MceScope::from_part_and_container(session.pkg.part(&note_part_id), note_elem);
        let mut note_builder = MarkdownDocumentBuilder::default();
        let mut note_counters = ListCounters::default();
        walk_note_block_container(
            session,
            &note_part_id,
            &note_elem.children,
            &note_scope,
            0,
            &mut note_counters,
            &mut note_builder,
        )?;
        let body = note_builder.finish();
        let formatted = format_footnote_definition(&label, &body);
        builder.push_block(PrevBlockKind::Normal, &formatted);
    }
    Ok(())
}

pub(super) fn walk_note_block_container(
    session: &mut ExportSession<'_>,
    part_id: &PartId,
    children: &[OoxmlNode],
    mce_scope: &MceScope,
    depth: usize,
    counters: &mut ListCounters,
    builder: &mut MarkdownDocumentBuilder,
) -> Result<(), IoError> {
    if depth > MAX_WALK_DEPTH {
        return Ok(());
    }
    let mce = MceContext::standard();
    let logical = mce.logical_children(children, mce_scope, depth, MAX_WALK_DEPTH);
    for item in logical.iter(mce_scope) {
        session.cancel().check()?;
        let Some(elem) = item.node.as_element() else {
            continue;
        };
        if is_skipped_block(elem) {
            continue;
        }
        let elem_scope = item.scope.push_element(elem);
        match elem.kind {
            NodeKind::Paragraph => {
                let p_pr = find_wml_child(elem, "pPr").map(Arc::as_ref);
                let meta = session.styles.resolve_paragraph_meta(p_pr);
                let mut collector = InlineCollector::from_session_in_scope(
                    session,
                    part_id,
                    elem_scope.into_owned(),
                    meta.base_run,
                    true,
                );
                collector.walk_children(&elem.children, 0, None);
                let atoms = collector.atoms;
                emit_styled_paragraph(
                    session,
                    ParagraphEmitInput {
                        part_id,
                        meta: &meta,
                        atoms: &atoms,
                        is_first_fragment: true,
                        page_fields: None,
                        page_note_refs: None,
                    },
                    counters,
                    builder,
                )?;
            }
            NodeKind::Table => {
                let tbl_md = render_logical_table(session, part_id, elem, elem_scope.as_ref(), 0)?;
                if !tbl_md.is_empty() {
                    builder.push_block(PrevBlockKind::Normal, &tbl_md);
                }
            }
            NodeKind::ContentControl => {
                if let Some(content) = find_sdt_content(elem) {
                    let c_scope = elem_scope.push_element(content);
                    walk_note_block_container(
                        session,
                        part_id,
                        &content.children,
                        c_scope.as_ref(),
                        depth + 1,
                        counters,
                        builder,
                    )?;
                }
            }
            NodeKind::RevisionInsert | NodeKind::RevisionMoveTo => {
                walk_note_block_container(
                    session,
                    part_id,
                    &elem.children,
                    elem_scope.as_ref(),
                    depth + 1,
                    counters,
                    builder,
                )?;
            }
            NodeKind::Generic if is_transparent_block_wrapper(elem) => {
                walk_note_block_container(
                    session,
                    part_id,
                    &elem.children,
                    elem_scope.as_ref(),
                    depth + 1,
                    counters,
                    builder,
                )?;
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn format_footnote_definition(label: &str, body: &str) -> String {
    if body.is_empty() {
        return format!("[^{label}]:");
    }
    let mut lines = body.lines();
    let first = lines.next().unwrap_or("");
    let mut out = format!("[^{label}]: {first}");
    for line in lines {
        if line.is_empty() {
            out.push('\n');
        } else {
            out.push_str("\n    ");
            out.push_str(line);
        }
    }
    out
}

pub(super) fn collect_paragraphs_with_equation_spacers(
    layout: &DocumentLayout,
) -> BTreeSet<(String, NodeId)> {
    let mut out = BTreeSet::new();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            collect_blocks_math_paras(&col.blocks, 0, &mut out);
        }
        for hf in page.headers.iter().chain(page.footers.iter()) {
            collect_blocks_math_paras(&hf.blocks, 0, &mut out);
        }
        collect_blocks_math_paras(&page.footnotes, 0, &mut out);
        collect_blocks_math_paras(&page.endnotes, 0, &mut out);
    }
    out
}

pub(super) fn collect_blocks_math_paras(
    blocks: &[BlockBox],
    depth: usize,
    out: &mut BTreeSet<(String, NodeId)>,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(p) => {
                let has_eq = p.lines.iter().any(|l| {
                    l.spacers
                        .iter()
                        .any(|s| matches!(s.kind, InlineSpacerKind::Equation(_)))
                });
                if has_eq {
                    out.insert((part_name_key(p.part_id.as_str()), p.paragraph_id));
                }
            }
            BlockBox::Table(tbl) => {
                for row in tbl.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_blocks_math_paras(&cell.blocks, depth + 1, out);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn collect_fragment_equation_ids(p: &ParagraphBox) -> BTreeSet<NodeId> {
    let mut ids = BTreeSet::new();
    for line in p.lines.iter() {
        for spacer in line.spacers.iter() {
            if matches!(spacer.kind, InlineSpacerKind::Equation(_)) {
                ids.insert(spacer.node_id);
            }
        }
    }
    ids
}

pub(super) fn index_part_nodes<'a>(
    elem: &'a OoxmlElement,
    part_key: &str,
    parent_scope: &MceScope,
    depth: usize,
    out: &mut BTreeMap<(String, NodeId), (&'a OoxmlElement, MceScope)>,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    let elem_scope = parent_scope.push_element(elem);
    if matches!(
        elem.kind,
        NodeKind::Paragraph | NodeKind::Table | NodeKind::TableCell
    ) {
        out.insert(
            (part_key.to_owned(), elem.id),
            (elem, elem_scope.as_ref().clone()),
        );
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            index_part_nodes(ce, part_key, elem_scope.as_ref(), depth + 1, out);
        }
    }
}

pub(super) fn render_header_footer_list(
    session: &mut ExportSession<'_>,
    index: &CanonicalIndex<'_>,
    items: &[HeaderFooterBox],
    page_fields: PageFieldValues<'_>,
    seen_hf_parts: &mut BTreeSet<String>,
) -> Result<Option<String>, IoError> {
    if items.is_empty() {
        return Ok(None);
    }
    let mut builder = MarkdownDocumentBuilder::default();
    let mut hf_counters = ListCounters::default();
    for hf in items {
        session.cancel().check()?;
        let is_first_visit = seen_hf_parts.insert(part_name_key(hf.part_id.as_str()));
        session.suppress_warnings = !is_first_visit;
        render_layout_blocks(
            session,
            index,
            &hf.blocks,
            LayoutBlockCtx {
                page_fields: Some(page_fields),
                inside_note: false,
                page_note_refs: None,
            },
            &mut hf_counters,
            &mut builder,
        )?;
    }
    let text = builder.finish();
    Ok((!text.is_empty()).then_some(text))
}

pub(super) fn render_layout_blocks(
    session: &mut ExportSession<'_>,
    index: &CanonicalIndex<'_>,
    blocks: &[BlockBox],
    mut ctx: LayoutBlockCtx<'_, '_>,
    counters: &mut ListCounters,
    builder: &mut MarkdownDocumentBuilder,
) -> Result<(), IoError> {
    for block in blocks {
        session.cancel().check()?;
        match block {
            BlockBox::Paragraph(p) => {
                render_layout_paragraph(
                    session,
                    index,
                    p,
                    LayoutBlockCtx {
                        page_fields: ctx.page_fields,
                        inside_note: ctx.inside_note,
                        page_note_refs: ctx.page_note_refs.as_deref_mut(),
                    },
                    counters,
                    builder,
                )?;
            }
            BlockBox::Table(t) => {
                let table_md = render_layout_table(session, index, t, ctx.page_fields, 0)?;
                if !table_md.is_empty() {
                    builder.push_block(PrevBlockKind::Normal, &table_md);
                }
            }
            BlockBox::SubDocument(sd) => {
                builder.push_block(
                    PrevBlockKind::Normal,
                    &format!("[Subdocument: {}]", sd.target_path),
                );
            }
        }
    }
    Ok(())
}

pub(super) fn render_layout_paragraph(
    session: &mut ExportSession<'_>,
    index: &CanonicalIndex<'_>,
    p: &ParagraphBox,
    ctx: LayoutBlockCtx<'_, '_>,
    counters: &mut ListCounters,
    builder: &mut MarkdownDocumentBuilder,
) -> Result<(), IoError> {
    let Some((para_el, para_scope)) = index.get_with_scope(&p.part_id, p.paragraph_id) else {
        return Ok(());
    };
    let p_pr = find_wml_child(para_el, "pPr").map(Arc::as_ref);
    let meta = session.styles.resolve_paragraph_meta(p_pr);

    let (is_first_fragment, frag_start, frag_end) = paragraph_fragment_bounds(p);
    if p.lines.is_empty() && p.utf16_len > 0 {
        return Ok(());
    }

    let mut collector = InlineCollector::from_session_in_scope(
        session,
        &p.part_id,
        para_scope.clone(),
        meta.base_run,
        ctx.inside_note,
    );
    collector.walk_children(&para_el.children, 0, None);
    let placed_math = index.placed_math_ids_for(p);
    let sliced = slice_atoms_by_utf16(collector.atoms, frag_start, frag_end, placed_math.as_ref());

    emit_styled_paragraph(
        session,
        ParagraphEmitInput {
            part_id: &p.part_id,
            meta: &meta,
            atoms: &sliced,
            is_first_fragment,
            page_fields: ctx.page_fields,
            page_note_refs: ctx.page_note_refs,
        },
        counters,
        builder,
    )
}

pub(super) fn paragraph_fragment_bounds(p: &ParagraphBox) -> (bool, u32, u32) {
    let Some(first) = p.lines.first() else {
        return (true, 0, u32::MAX);
    };
    let is_first = first.line_index == 0;
    let frag_start = if is_first { 0 } else { first.utf16_start };
    let is_last = p.lines.last().is_some_and(|l| l.is_last_line_of_paragraph);
    let frag_end = if is_last {
        u32::MAX
    } else {
        p.lines.last().map_or(0, |l| l.utf16_end)
    };
    (is_first, frag_start, frag_end)
}
