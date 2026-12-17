use super::{
    Arc, BTreeMap, BlockBox, CanonicalIndex, ExportSession, InlineCollector, InlineRenderContext,
    InlineRenderMode, IoError, LayoutBlockCtx, ListCounters, MAX_INLINE_DEPTH, MAX_TABLE_COLS,
    MAX_WALK_DEPTH, MarkdownDocumentBuilder, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage,
    OoxmlPart, PageFieldValues, PartId, PrevBlockKind, RenderedCell, TableBox, TableCellBox,
    TableColAlign, TargetMode, XmlNamespace, format_footnote_definition, format_gfm_pipe_table,
    paragraph_fragment_bounds, part_name_key, render_inline_atoms, render_layout_paragraph,
    resolve_internal_target, slice_atoms_by_utf16,
};

pub(super) fn render_layout_table(
    session: &mut ExportSession<'_>,
    index: &CanonicalIndex<'_>,
    tbl: &TableBox,
    page_fields: Option<PageFieldValues<'_>>,
    table_depth: usize,
) -> Result<String, IoError> {
    let mut rows: Vec<Vec<RenderedCell>> = Vec::new();
    for row in tbl.rows.iter() {
        session.cancel().check()?;
        let mut cells = Vec::new();
        for cell in row.cells.iter() {
            cells.push(render_layout_cell(
                session,
                index,
                cell,
                page_fields,
                table_depth,
            )?);
        }
        if !cells.is_empty() {
            rows.push(cells);
        }
    }
    Ok(format_gfm_pipe_table(&rows))
}

pub(super) fn render_layout_cell(
    session: &mut ExportSession<'_>,
    index: &CanonicalIndex<'_>,
    cell: &TableCellBox,
    page_fields: Option<PageFieldValues<'_>>,
    table_depth: usize,
) -> Result<RenderedCell, IoError> {
    let mut parts = Vec::new();
    let mut alignment = TableColAlign::Unspecified;
    for block in cell.blocks.iter() {
        session.cancel().check()?;
        match block {
            BlockBox::Paragraph(p) => {
                if let Some((para_el, para_scope)) =
                    index.get_with_scope(&p.part_id, p.paragraph_id)
                {
                    let p_pr = find_wml_child(para_el, "pPr").map(Arc::as_ref);
                    let meta = session.styles.resolve_paragraph_meta(p_pr);
                    if alignment == TableColAlign::Unspecified
                        && meta.alignment != TableColAlign::Unspecified
                    {
                        alignment = meta.alignment;
                    }
                    let (_, frag_start, frag_end) = paragraph_fragment_bounds(p);
                    if p.lines.is_empty() && p.utf16_len > 0 {
                        continue;
                    }
                    let mut collector = InlineCollector::from_session_in_scope(
                        session,
                        &p.part_id,
                        para_scope.clone(),
                        meta.base_run,
                        false,
                    );
                    collector.walk_children(&para_el.children, 0, None);
                    let placed_math = index.placed_math_ids_for(p);
                    let sliced = slice_atoms_by_utf16(
                        collector.atoms,
                        frag_start,
                        frag_end,
                        placed_math.as_ref(),
                    );
                    let rendered = render_inline_atoms(
                        session,
                        &sliced,
                        InlineRenderContext {
                            part_id: &p.part_id,
                            mode: InlineRenderMode::TableCell,
                            page_fields,
                            page_note_refs: None,
                        },
                    )?;
                    let trimmed = rendered.trim();
                    if !trimmed.is_empty() {
                        parts.push(trimmed.to_owned());
                    }
                }
            }
            BlockBox::Table(nested) => {
                session.warn_loss(
                    &nested.part_id,
                    "nested table inside table cell linearized to plain text",
                );
                let linearized =
                    linearize_layout_table(session, index, nested, page_fields, table_depth + 1)?;
                if !linearized.is_empty() {
                    parts.push(linearized);
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }

    Ok(RenderedCell {
        text: parts.join("<br>"),
        grid_span: cell.grid_span.clamp(1, MAX_TABLE_COLS),
        alignment,
    })
}

pub(super) fn linearize_layout_table(
    session: &mut ExportSession<'_>,
    index: &CanonicalIndex<'_>,
    tbl: &TableBox,
    page_fields: Option<PageFieldValues<'_>>,
    table_depth: usize,
) -> Result<String, IoError> {
    if table_depth > MAX_WALK_DEPTH {
        return Ok(String::new());
    }
    let mut row_texts = Vec::new();
    for row in tbl.rows.iter() {
        let mut cell_texts = Vec::new();
        for cell in row.cells.iter() {
            let rendered = render_layout_cell(session, index, cell, page_fields, table_depth)?;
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

pub(super) fn append_page_placed_notes(
    session: &mut ExportSession<'_>,
    index: &CanonicalIndex<'_>,
    note_blocks: &[BlockBox],
    is_footnote: bool,
    page_fields: PageFieldValues<'_>,
    builder: &mut MarkdownDocumentBuilder,
) -> Result<(), IoError> {
    if note_blocks.is_empty() {
        return Ok(());
    }

    let mut grouped: BTreeMap<i32, Vec<&BlockBox>> = BTreeMap::new();
    let mut order: Vec<i32> = Vec::new();
    for blk in note_blocks {
        let key = (part_name_key(blk.part_id().as_str()), blk.node_id());
        let Some(&(owner_is_fn, note_id)) = session.notes.block_owner.get(&key) else {
            continue;
        };
        if owner_is_fn != is_footnote {
            continue;
        }
        if !grouped.contains_key(&note_id) {
            order.push(note_id);
        }
        grouped.entry(note_id).or_default().push(blk);
    }

    for note_id in order {
        session.cancel().check()?;
        let label = session.note_tracker.register(is_footnote, note_id);
        let Some(blks) = grouped.get(&note_id) else {
            continue;
        };
        let mut note_builder = MarkdownDocumentBuilder::default();
        let mut note_counters = ListCounters::default();
        for &blk in blks {
            match blk {
                BlockBox::Paragraph(p) => {
                    render_layout_paragraph(
                        session,
                        index,
                        p,
                        LayoutBlockCtx {
                            page_fields: Some(page_fields),
                            inside_note: true,
                            page_note_refs: None,
                        },
                        &mut note_counters,
                        &mut note_builder,
                    )?;
                }
                BlockBox::Table(t) => {
                    let tbl_md = render_layout_table(session, index, t, Some(page_fields), 0)?;
                    if !tbl_md.is_empty() {
                        note_builder.push_block(PrevBlockKind::Normal, &tbl_md);
                    }
                }
                BlockBox::SubDocument(_) => {}
            }
        }
        let body = note_builder.finish();
        let def = format_footnote_definition(&label, &body);
        builder.push_block(PrevBlockKind::Normal, &def);
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Generic OOXML Element Lookups
// ---------------------------------------------------------------------------

pub(super) fn find_related_or_fallback_part<'a>(
    pkg: &'a OoxmlPackage,
    rel_type: &str,
    fallback_path: &str,
) -> Option<&'a OoxmlPart> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == rel_type && rel.target_mode == TargetMode::Internal {
            if let Some(target) = &rel.resolved_target
                && let Some(part) = pkg.part(target)
            {
                return Some(part);
            }
            if let Ok(target) = resolve_internal_target(Some(main_id), &rel.raw_target)
                && let Some(part) = pkg.part(&target)
            {
                return Some(part);
            }
        }
    }
    PartId::new(fallback_path).ok().and_then(|id| pkg.part(&id))
}

pub(super) fn find_wml_child<'a>(
    elem: &'a OoxmlElement,
    local: &str,
) -> Option<&'a Arc<OoxmlElement>> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
}

pub(super) fn find_wml_val<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    find_wml_child(elem, local).and_then(|c| c.wml_attr("val"))
}

pub(super) fn find_descendant_local<'a>(
    elem: &'a OoxmlElement,
    local: &str,
) -> Option<&'a OoxmlElement> {
    find_descendant_depth(elem, local, None, 0)
}

pub(super) fn find_descendant_wml<'a>(
    elem: &'a OoxmlElement,
    local: &str,
) -> Option<&'a OoxmlElement> {
    find_descendant_depth(elem, local, Some(XmlNamespace::Wml), 0)
}

pub(super) fn find_descendant_depth<'a>(
    elem: &'a OoxmlElement,
    local: &str,
    ns_filter: Option<XmlNamespace>,
    depth: usize,
) -> Option<&'a OoxmlElement> {
    if depth > MAX_INLINE_DEPTH {
        return None;
    }
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.local_name.as_ref() == local
            && ns_filter.as_ref().is_none_or(|ns| ce.namespace == *ns)
        {
            return Some(ce);
        }
        if let Some(found) = find_descendant_depth(ce, local, ns_filter.clone(), depth + 1) {
            return Some(found);
        }
    }
    None
}

pub(super) fn attr_any_ns<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

pub(super) fn is_skipped_block(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom | NodeKind::DeletedText
    ) || (elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(elem.local_name.as_ref(), "del" | "moveFrom"))
}

pub(super) fn is_transparent_block_wrapper(elem: &OoxmlElement) -> bool {
    elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "ins" | "moveTo" | "customXml" | "smartTag" | "sdt" | "sdtContent"
        )
}
