use super::{
    Arc, BTreeSet, CustomXmlResolveState, ElementResolveOut, MergeMode, NodeId, NodeIdAllocator,
    NodeKind, OoxmlElement, OoxmlNode, OoxmlPart, PrResolveOpts, ResolveRevisionsCfg,
    RevisionSelection, StoreRejection, TableMatrix, VMergeKind, WmlBuilder, XmlNamespace,
    build_empty_cell, collect_hoisted_comment_markers, find_tc_pr, is_del_or_movefrom_wrapper,
    is_ins_or_moveto_wrapper, is_matching_id, is_ppr, is_range_marker_elem, is_rpr, is_run_like,
    is_skipped_inline, merge_joined_ppr, remove_rows_from_table, repair_vmerge_for_deleted_row,
    replace_cells_in_tr, replace_tbl_grid, resolve_ppr_node, resolve_pr_change_in_container,
    resolve_tc_pr_node, resolve_tr_pr_node, restore_deleted_leaf_in_node,
    restore_unwrapped_deleted_leaves_in_elem, with_tc_w_and_span,
};

pub(super) fn custom_xml_range_kind(elem: &OoxmlElement) -> Option<(bool, bool)> {
    if elem.namespace != XmlNamespace::Wml {
        return None;
    }
    match elem.local_name.as_ref() {
        "customXmlInsRangeStart" | "customXmlMoveToRangeStart" => Some((true, false)),
        "customXmlInsRangeEnd" | "customXmlMoveToRangeEnd" => Some((false, false)),
        "customXmlDelRangeStart" | "customXmlMoveFromRangeStart" => Some((true, true)),
        "customXmlDelRangeEnd" | "customXmlMoveFromRangeEnd" => Some((false, true)),
        _ => None,
    }
}

pub(super) fn unwrap_wrapper_children(
    wrapper: &OoxmlElement,
    cfg: ResolveRevisionsCfg<'_>,
    cx_state: &mut CustomXmlResolveState,
    convert_deleted: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, StoreRejection> {
    let mut out = Vec::with_capacity(wrapper.children.len());
    for child in &wrapper.children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        let resolved = resolve_element_revisions(ce, cfg, cx_state, builder, alloc)?;
        for node in resolved.nodes {
            if convert_deleted {
                out.push(restore_deleted_leaf_in_node(node, builder, alloc));
            } else {
                out.push(node);
            }
        }
    }
    Ok(out)
}

pub(super) fn is_property_container_local(elem: &OoxmlElement) -> Option<&'static str> {
    if elem.namespace != XmlNamespace::Wml {
        return None;
    }
    match elem.local_name.as_ref() {
        "rPr" => Some("rPr"),
        "tblPr" => Some("tblPr"),
        "tblPrEx" => Some("tblPrEx"),
        "sectPr" => Some("sectPr"),
        "tblGrid" => Some("tblGrid"),
        _ => None,
    }
}

pub(super) fn nodes_have_only_rpr_or_empty(nodes: &[OoxmlNode]) -> bool {
    !nodes
        .iter()
        .any(|c| c.as_element().is_some_and(|e| !is_rpr(e)) || c.is_text())
}

pub(super) fn merge_two_paragraphs(
    acc_para: &Arc<OoxmlElement>,
    next_para: &Arc<OoxmlElement>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let merged_ppr = merge_joined_ppr(acc_para, next_para, builder, alloc);
    let mut combined = Vec::new();
    if let Some(ppr) = merged_ppr {
        combined.push(OoxmlNode::Element(ppr));
    }
    for c in acc_para.children.iter().chain(next_para.children.iter()) {
        if c.as_element().is_none_or(|e| !is_ppr(e)) {
            combined.push(c.clone());
        }
    }
    acc_para.with_children(combined)
}

pub(super) fn try_next_paragraph(
    resolved_items: &[(OoxmlNode, bool)],
    idx: usize,
    merge_mode: MergeMode,
) -> Result<Option<(&Arc<OoxmlElement>, bool)>, StoreRejection> {
    let next_para = resolved_items.get(idx).and_then(|(node, next_merge)| {
        node.as_element()
            .filter(|e| e.kind == NodeKind::Paragraph)
            .map(|e| (e, *next_merge))
    });
    match (next_para, merge_mode) {
        (Some(found), _) => Ok(Some(found)),
        (None, MergeMode::StripUnmergeable) => Ok(None),
        (None, MergeMode::Strict) => Err(StoreRejection::NotAdjacentSiblings),
    }
}

pub(super) fn merge_sibling_paragraphs_in_resolved(
    resolved_items: Vec<(OoxmlNode, bool)>,
    merge_mode: MergeMode,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    changed: &mut bool,
) -> Result<Vec<OoxmlNode>, StoreRejection> {
    let mut merged_nodes = Vec::with_capacity(resolved_items.len());
    let mut idx = 0usize;
    while idx < resolved_items.len() {
        let (cur_node, mut needs_merge) = resolved_items[idx].clone();
        idx += 1;
        if !needs_merge {
            merged_nodes.push(cur_node);
            continue;
        }
        let Some(mut acc_para) = cur_node
            .as_element()
            .filter(|e| e.kind == NodeKind::Paragraph)
            .cloned()
        else {
            if merge_mode == MergeMode::Strict {
                return Err(StoreRejection::NotAdjacentSiblings);
            }
            merged_nodes.push(cur_node);
            continue;
        };
        while needs_merge {
            let Some((next_para, next_merge)) =
                try_next_paragraph(&resolved_items, idx, merge_mode)?
            else {
                break;
            };
            idx += 1;
            *changed = true;
            acc_para = merge_two_paragraphs(&acc_para, next_para, builder, alloc);
            needs_merge = next_merge;
        }
        merged_nodes.push(OoxmlNode::Element(acc_para));
    }
    Ok(merged_nodes)
}

pub(super) fn resolve_custom_xml_range_marker(
    elem: &OoxmlElement,
    cfg: ResolveRevisionsCfg<'_>,
    cx_state: &mut CustomXmlResolveState,
) -> Option<ElementResolveOut> {
    let (is_start, is_del_like) = custom_xml_range_kind(elem)?;
    if !is_matching_id(elem, cfg.target_ids) {
        return None;
    }
    let id = elem
        .wml_attr("id")
        .or_else(|| elem.attr(&XmlNamespace::None, "id"))
        .map(str::trim)
        .unwrap_or("");
    let should_unwrap = (cfg.accept && is_del_like) || (!cfg.accept && !is_del_like);
    if is_start {
        if should_unwrap && !id.is_empty() {
            cx_state.unwrap_range_ids.insert(id.to_owned());
        }
    } else if !id.is_empty() {
        cx_state.unwrap_range_ids.remove(id);
    }
    Some(ElementResolveOut {
        nodes: Vec::new(),
        changed: true,
        merge_with_next: false,
        delete_row: false,
        delete_cell: false,
        unwrap_deleted_leaves: false,
    })
}

pub(super) fn custom_xml_has_leading_displaced_unwrap_start(
    elem: &OoxmlElement,
    cfg: ResolveRevisionsCfg<'_>,
) -> bool {
    let mut stack = vec![elem];
    while let Some(cur) = stack.pop() {
        for child in &cur.children {
            let Some(ce) = child.as_element() else {
                continue;
            };
            if let Some((true, is_del_like)) = custom_xml_range_kind(ce)
                && is_matching_id(ce, cfg.target_ids)
                && ce.wml_attr("displacedByCustomXml") == Some("next")
            {
                return (cfg.accept && is_del_like) || (!cfg.accept && !is_del_like);
            }
            if ce.is_wml("customXmlPr")
                || is_ppr(ce)
                || is_rpr(ce)
                || is_range_marker_elem(ce)
                || is_skipped_inline(ce)
                || (ce.namespace == XmlNamespace::Wml
                    && matches!(ce.local_name.as_ref(), "proofErr" | "lastRenderedPageBreak"))
            {
                continue;
            }
            if ce.kind == NodeKind::Paragraph || ce.is_wml("p") || is_run_like(ce) {
                stack.push(ce.as_ref());
                break;
            }
            break;
        }
    }
    false
}

pub(super) fn resolve_inline_leaf_revision(
    elem: &Arc<OoxmlElement>,
    cfg: ResolveRevisionsCfg<'_>,
    cx_state: &mut CustomXmlResolveState,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Option<ElementResolveOut>, StoreRejection> {
    if is_range_marker_elem(elem) && is_matching_id(elem, cfg.target_ids) {
        return Ok(Some(ElementResolveOut {
            nodes: Vec::new(),
            changed: true,
            merge_with_next: false,
            delete_row: false,
            delete_cell: false,
            unwrap_deleted_leaves: false,
        }));
    }
    if let Some(cx_marker_out) = resolve_custom_xml_range_marker(elem, cfg, cx_state) {
        return Ok(Some(cx_marker_out));
    }
    if elem.kind == NodeKind::Generic
        && elem.is_wml("delInstrText")
        && matches!(cfg.target_ids, RevisionSelection::All)
    {
        let nodes = if cfg.accept {
            Vec::new()
        } else {
            vec![restore_deleted_leaf_in_node(
                OoxmlNode::Element(Arc::clone(elem)),
                builder,
                alloc,
            )]
        };
        return Ok(Some(ElementResolveOut {
            nodes,
            changed: true,
            merge_with_next: false,
            delete_row: false,
            delete_cell: false,
            unwrap_deleted_leaves: false,
        }));
    }
    if is_ins_or_moveto_wrapper(elem) && is_matching_id(elem, cfg.target_ids) {
        let nodes = if cfg.accept {
            unwrap_wrapper_children(elem, cfg, cx_state, false, builder, alloc)?
        } else {
            let mut hoisted = Vec::new();
            collect_hoisted_comment_markers(elem, &mut hoisted);
            hoisted
        };
        return Ok(Some(ElementResolveOut {
            nodes,
            changed: true,
            merge_with_next: false,
            delete_row: false,
            delete_cell: false,
            unwrap_deleted_leaves: false,
        }));
    }
    if is_del_or_movefrom_wrapper(elem) && is_matching_id(elem, cfg.target_ids) {
        let nodes = if cfg.accept {
            let mut hoisted = Vec::new();
            collect_hoisted_comment_markers(elem, &mut hoisted);
            hoisted
        } else {
            unwrap_wrapper_children(elem, cfg, cx_state, true, builder, alloc)?
        };
        return Ok(Some(ElementResolveOut {
            nodes,
            changed: true,
            merge_with_next: false,
            delete_row: false,
            delete_cell: false,
            unwrap_deleted_leaves: false,
        }));
    }
    Ok(None)
}

pub(super) fn resolve_element_revisions(
    elem: &Arc<OoxmlElement>,
    cfg: ResolveRevisionsCfg<'_>,
    cx_state: &mut CustomXmlResolveState,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<ElementResolveOut, StoreRejection> {
    if elem.kind == NodeKind::Table {
        return resolve_table_revisions(elem, cfg, cx_state, builder, alloc);
    }
    if let Some(leaf_out) = resolve_inline_leaf_revision(elem, cfg, cx_state, builder, alloc)? {
        return Ok(leaf_out);
    }
    if is_ppr(elem) {
        let (resolved, changed, merge_with_next) =
            resolve_ppr_node(elem, cfg.target_ids, cfg.accept, builder, alloc);
        return Ok(ElementResolveOut {
            nodes: resolved.into_iter().map(OoxmlNode::Element).collect(),
            changed,
            merge_with_next,
            delete_row: false,
            delete_cell: false,
            unwrap_deleted_leaves: false,
        });
    }
    if elem.is_wml("trPr") {
        let out = resolve_tr_pr_node(elem, cfg.target_ids, cfg.accept, builder, alloc);
        return Ok(ElementResolveOut {
            nodes: out.resolved.into_iter().map(OoxmlNode::Element).collect(),
            changed: out.changed,
            merge_with_next: false,
            delete_row: out.delete_row,
            delete_cell: false,
            unwrap_deleted_leaves: out.unwrap_deleted_leaves,
        });
    }
    if elem.is_wml("tcPr") {
        let out = resolve_tc_pr_node(elem, cfg.target_ids, cfg.accept, builder, alloc);
        return Ok(ElementResolveOut {
            nodes: out.resolved.into_iter().map(OoxmlNode::Element).collect(),
            changed: out.changed,
            merge_with_next: false,
            delete_row: false,
            delete_cell: out.delete_cell,
            unwrap_deleted_leaves: out.unwrap_deleted_leaves,
        });
    }
    if let Some(prop_local) = is_property_container_local(elem) {
        let (resolved, changed) = resolve_pr_change_in_container(
            elem,
            PrResolveOpts {
                container_local: prop_local,
                target_ids: cfg.target_ids,
                accept: cfg.accept,
                prior_changed: false,
            },
            builder,
            alloc,
        );
        return Ok(ElementResolveOut {
            nodes: resolved.into_iter().map(OoxmlNode::Element).collect(),
            changed,
            merge_with_next: false,
            delete_row: false,
            delete_cell: false,
            unwrap_deleted_leaves: false,
        });
    }

    let unwrap_custom_xml = elem.is_wml("customXml")
        && (!cx_state.unwrap_range_ids.is_empty()
            || custom_xml_has_leading_displaced_unwrap_start(elem, cfg));

    let mut changed = unwrap_custom_xml;
    let mut merge_self = false;
    let mut delete_self_row = false;
    let mut delete_self_cell = false;
    let mut unwrap_self_deleted_leaves = false;
    let mut resolved_items: Vec<(OoxmlNode, bool)> = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            if !unwrap_custom_xml {
                resolved_items.push((child.clone(), false));
            }
            continue;
        };
        if unwrap_custom_xml && ce.is_wml("customXmlPr") {
            continue;
        }
        let sub = resolve_element_revisions(ce, cfg, cx_state, builder, alloc)?;
        if sub.changed {
            changed = true;
        }
        if elem.kind == NodeKind::Paragraph && sub.merge_with_next {
            merge_self = true;
        }
        if elem.kind == NodeKind::TableRow && sub.delete_row {
            delete_self_row = true;
        }
        if elem.kind == NodeKind::TableRow && sub.unwrap_deleted_leaves {
            unwrap_self_deleted_leaves = true;
        }
        if elem.kind == NodeKind::TableCell && sub.delete_cell {
            delete_self_cell = true;
        }
        if elem.kind == NodeKind::TableCell && sub.unwrap_deleted_leaves {
            unwrap_self_deleted_leaves = true;
        }
        let sub_merge = sub.merge_with_next;
        let count = sub.nodes.len();
        for (idx, n) in sub.nodes.into_iter().enumerate() {
            resolved_items.push((
                n,
                idx + 1 == count && sub_merge && ce.kind == NodeKind::Paragraph,
            ));
        }
    }

    let mut merged_nodes = merge_sibling_paragraphs_in_resolved(
        resolved_items,
        cfg.merge_mode,
        builder,
        alloc,
        &mut changed,
    )?;
    if unwrap_self_deleted_leaves {
        changed = true;
        merged_nodes = merged_nodes
            .into_iter()
            .map(|n| match n {
                OoxmlNode::Element(ce) => OoxmlNode::Element(
                    restore_unwrapped_deleted_leaves_in_elem(&ce, builder, alloc),
                ),
                OoxmlNode::Text(_) => n,
            })
            .collect();
    }
    if unwrap_custom_xml {
        return Ok(ElementResolveOut {
            nodes: merged_nodes,
            changed: true,
            merge_with_next: merge_self,
            delete_row: delete_self_row,
            delete_cell: delete_self_cell,
            unwrap_deleted_leaves: false,
        });
    }
    if changed
        && ((is_run_like(elem) && nodes_have_only_rpr_or_empty(&merged_nodes))
            || ((is_ins_or_moveto_wrapper(elem) || is_del_or_movefrom_wrapper(elem))
                && merged_nodes.is_empty()))
    {
        return Ok(ElementResolveOut {
            nodes: Vec::new(),
            changed: true,
            merge_with_next: merge_self,
            delete_row: delete_self_row,
            delete_cell: delete_self_cell,
            unwrap_deleted_leaves: false,
        });
    }

    let next_elem = if changed {
        elem.with_children(merged_nodes)
    } else {
        Arc::clone(elem)
    };
    Ok(ElementResolveOut {
        nodes: vec![OoxmlNode::Element(next_elem)],
        changed,
        merge_with_next: merge_self,
        delete_row: delete_self_row,
        delete_cell: delete_self_cell,
        unwrap_deleted_leaves: false,
    })
}

pub(super) fn repair_vmerge_for_deleted_cell(
    matrix: &TableMatrix,
    row_idx: usize,
    col_range: (usize, usize),
    cell_id: NodeId,
    rows_mut: &mut [Arc<OoxmlElement>],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    let (cell_col_start, cell_col_span) = col_range;
    let Some(next_row_slots) = matrix.slots.get(row_idx + 1) else {
        return;
    };
    let Some(next_slot) = next_row_slots.get(cell_col_start).copied().flatten() else {
        return;
    };
    let next_cell = &matrix.rows[row_idx + 1].cells[next_slot.physical_idx];
    if next_cell.vmerge != Some(VMergeKind::Continue)
        || next_cell.col_start != cell_col_start
        || next_cell.col_span != cell_col_span
    {
        return;
    }
    let continues_further = matrix
        .slots
        .get(row_idx + 2)
        .and_then(|slots| slots.get(cell_col_start))
        .copied()
        .flatten()
        .is_some_and(|s2| {
            s2.anchor_cell_id == cell_id || s2.anchor_cell_id == next_cell.anchor_cell_id
        });
    let new_vm = continues_further.then_some(VMergeKind::Restart);
    let updated_next =
        with_tc_w_and_span(&next_cell.elem, None, None, Some(new_vm), builder, alloc);
    let mut next_children = rows_mut[row_idx + 1].children.to_vec();
    if let Some(pos) = next_children
        .iter()
        .position(|c| c.as_element().is_some_and(|e| e.id == next_cell.elem.id))
    {
        next_children[pos] = OoxmlNode::Element(updated_next);
        rows_mut[row_idx + 1] = rows_mut[row_idx + 1].with_children(next_children);
    }
}

pub(super) fn remove_cells_from_table(
    tbl: &Arc<OoxmlElement>,
    deleted_cell_ids: &BTreeSet<NodeId>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let matrix = TableMatrix::from_table(tbl)?;
    let old_cols = matrix.grid_widths.len();
    let mut col_has_deleted = vec![false; old_cols];
    let mut col_has_kept = vec![false; old_cols];
    let mut row_emptied = vec![false; matrix.rows.len()];

    for (r_idx, row) in matrix.rows.iter().enumerate() {
        let mut kept_in_row = 0usize;
        for cell in &row.cells {
            let is_del = deleted_cell_ids.contains(&cell.elem.id);
            for col in cell.col_start..(cell.col_start + cell.col_span).min(old_cols) {
                if is_del {
                    col_has_deleted[col] = true;
                } else {
                    col_has_kept[col] = true;
                }
            }
            if !is_del {
                kept_in_row += 1;
            }
        }
        row_emptied[r_idx] = kept_in_row == 0;
    }

    let non_empty_row_count = row_emptied.iter().filter(|&&e| !e).count();
    let mut rows_mut: Vec<Arc<OoxmlElement>> =
        matrix.rows.iter().map(|r| Arc::clone(&r.elem)).collect();
    let mut drop_row_ids = BTreeSet::new();

    for (r_idx, row) in matrix.rows.iter().enumerate() {
        if row_emptied[r_idx] {
            if non_empty_row_count > 0 {
                repair_vmerge_for_deleted_row(&matrix, r_idx, &mut rows_mut, builder, alloc);
                drop_row_ids.insert(row.elem.id);
            } else if let Some(first_cell) = row.cells.first() {
                let fallback =
                    build_empty_cell(2400, Some(&first_cell.elem), None, 1, builder, alloc);
                rows_mut[r_idx] = replace_cells_in_tr(&rows_mut[r_idx], vec![fallback]);
            }
            continue;
        }
        for cell in &row.cells {
            if deleted_cell_ids.contains(&cell.elem.id) && cell.vmerge == Some(VMergeKind::Restart)
            {
                repair_vmerge_for_deleted_cell(
                    &matrix,
                    r_idx,
                    (cell.col_start, cell.col_span),
                    cell.elem.id,
                    &mut rows_mut,
                    builder,
                    alloc,
                );
            }
        }
        let next_tr_children: Vec<OoxmlNode> = rows_mut[r_idx]
            .children
            .iter()
            .filter(|c| {
                c.as_element()
                    .is_none_or(|e| !deleted_cell_ids.contains(&e.id))
            })
            .cloned()
            .collect();
        rows_mut[r_idx] = rows_mut[r_idx].with_children(next_tr_children);
    }

    let mut row_iter = rows_mut.into_iter().enumerate();
    let mut next_tbl_children = Vec::with_capacity(tbl.children.len());
    for child in &tbl.children {
        if child
            .as_element()
            .is_some_and(|e| e.kind == NodeKind::TableRow)
        {
            if let Some((idx, r_elem)) = row_iter.next()
                && !drop_row_ids.contains(&matrix.rows[idx].elem.id)
            {
                next_tbl_children.push(OoxmlNode::Element(r_elem));
            }
        } else {
            next_tbl_children.push(child.clone());
        }
    }
    let mut updated_tbl = tbl.with_children(next_tbl_children);
    let updated_matrix = TableMatrix::from_table(&updated_tbl)?;
    let max_used_cols = updated_matrix
        .rows
        .iter()
        .map(|r| r.cells.iter().map(|c| c.col_span).sum::<usize>())
        .max()
        .unwrap_or(1)
        .max(1);
    if max_used_cols < old_cols {
        let mut kept_widths = Vec::with_capacity(max_used_cols);
        for (col, &w) in matrix.grid_widths.iter().enumerate() {
            if !(col_has_deleted[col] && !col_has_kept[col]) {
                kept_widths.push(w);
            }
        }
        if kept_widths.len() > max_used_cols {
            kept_widths.truncate(max_used_cols);
        }
        if !kept_widths.is_empty() {
            updated_tbl = replace_tbl_grid(&updated_tbl, &kept_widths, builder, alloc);
        }
    }
    Ok(updated_tbl)
}

pub(super) fn collect_pending_deleted_cells_in_elem(
    elem: &OoxmlElement,
    cfg: ResolveRevisionsCfg<'_>,
    out: &mut BTreeSet<NodeId>,
) -> bool {
    let mut found = false;
    let mut stack = vec![elem];
    while let Some(cur) = stack.pop() {
        if cur.kind == NodeKind::Table {
            continue;
        }
        if cur.kind == NodeKind::TableCell {
            if tc_has_pending_cell_delete(cur, cfg) {
                out.insert(cur.id);
                found = true;
            }
            continue;
        }
        for child in &cur.children {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    found
}

pub(super) fn resolve_table_revisions(
    elem: &Arc<OoxmlElement>,
    cfg: ResolveRevisionsCfg<'_>,
    cx_state: &mut CustomXmlResolveState,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<ElementResolveOut, StoreRejection> {
    let mut changed = false;
    let mut del_row_ids = BTreeSet::new();
    let mut del_cell_ids = BTreeSet::new();
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if collect_pending_deleted_cells_in_elem(ce, cfg, &mut del_cell_ids) {
            changed = true;
        }
        let sub = resolve_element_revisions(ce, cfg, cx_state, builder, alloc)?;
        if sub.changed {
            changed = true;
        }
        if ce.kind == NodeKind::TableRow && sub.delete_row {
            changed = true;
            for n in &sub.nodes {
                if let Some(re) = n.as_element() {
                    del_row_ids.insert(re.id);
                }
            }
        }
        next_children.extend(sub.nodes);
    }
    let mut tbl_elem = if changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    };
    if !del_row_ids.is_empty() {
        tbl_elem = remove_rows_from_table(&tbl_elem, &del_row_ids, builder, alloc)?;
    }
    if !del_cell_ids.is_empty() {
        tbl_elem = remove_cells_from_table(&tbl_elem, &del_cell_ids, builder, alloc)?;
    }
    Ok(ElementResolveOut {
        nodes: vec![OoxmlNode::Element(tbl_elem)],
        changed,
        merge_with_next: false,
        delete_row: false,
        delete_cell: false,
        unwrap_deleted_leaves: false,
    })
}

pub(super) fn tc_has_pending_cell_delete(tc: &OoxmlElement, cfg: ResolveRevisionsCfg<'_>) -> bool {
    let Some(tcpr) = find_tc_pr(tc) else {
        return false;
    };
    tcpr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|c| {
            ((cfg.accept && c.is_wml("cellDel")) || (!cfg.accept && c.is_wml("cellIns")))
                && is_matching_id(c, cfg.target_ids)
        })
}

pub(super) fn is_story_xml_part(part: &OoxmlPart) -> bool {
    !part.part_id.as_str().ends_with(".rels")
        && part.root.namespace == XmlNamespace::Wml
        && matches!(
            part.root.local_name.as_ref(),
            "document" | "hdr" | "ftr" | "footnotes" | "endnotes" | "comments"
        )
}
