use super::{
    AppliedOpSummary, Arc, BTreeSet, ImpactClass, InsertTableCellTrackedReq, MAX_PAGE_SIZE_TWIPS,
    NodeId, NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, PartId, PartIndex,
    RevisionMeta, StoreRejection, TableMatrix, VMergeKind, WmlBuilder, XmlNamespace,
    ancestor_sdt_lock, build_empty_cell, cell_is_tracked_deleted, clone_row_for_insert,
    clone_subtree_fresh_ids, collect_subtree_ids, commit_part_to_package, contains_section_mark,
    convert_paragraph_runs_to_del, find_element_indexed, find_tc_pr, find_tr_pr, is_ppr, is_rpr,
    remove_cells_from_table, remove_rows_from_table, replace_element_in_part, replace_tbl_grid,
    require_table_editable_for_tracked, row_is_tracked_deleted, sequential_meta,
    sort_property_children, subtree_has_locked_sdt, update_tc_pr, update_tr_pr, with_tc_w_and_span,
    wrap_paragraph_runs_in_rev,
};

pub(super) fn attach_ppr_rpr_rev_marker(
    para: &Arc<OoxmlElement>,
    marker_local: &str,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Arc<OoxmlElement> {
    let mut ppr_idx = None;
    for (idx, child) in para.children.iter().enumerate() {
        if child.as_element().is_some_and(|e| is_ppr(e)) {
            ppr_idx = Some(idx);
            break;
        }
    }
    let mark_id = alloc.alloc();
    created.push(mark_id);
    let mark_elem = builder.generic_wml(mark_id, marker_local, meta.attrs(builder), Vec::new());

    let existing_ppr = ppr_idx.and_then(|idx| para.children[idx].as_element());
    let mut ppr_children: Vec<OoxmlNode> =
        existing_ppr.map_or_else(Vec::new, |p| p.children.to_vec());
    if let Some(rpr_pos) = ppr_children
        .iter()
        .position(|c| c.as_element().is_some_and(|e| is_rpr(e)))
        && let Some(rpr_elem) = ppr_children[rpr_pos].as_element()
    {
        let mut rpr_children: Vec<OoxmlNode> = rpr_elem
            .children
            .iter()
            .filter(|n| n.as_element().is_none_or(|e| !e.is_wml(marker_local)))
            .cloned()
            .collect();
        rpr_children.push(OoxmlNode::Element(mark_elem));
        rpr_children = sort_property_children("rPr", rpr_children);
        ppr_children[rpr_pos] = OoxmlNode::Element(rpr_elem.with_children(rpr_children));
    } else {
        let rpr_elem = builder.elem(
            alloc.alloc(),
            NodeKind::RunProperties,
            "rPr",
            Vec::new(),
            vec![OoxmlNode::Element(mark_elem)],
        );
        ppr_children.push(OoxmlNode::Element(rpr_elem));
        ppr_children = sort_property_children("pPr", ppr_children);
    }
    let updated_ppr = match existing_ppr {
        Some(ppr) => ppr.with_children(ppr_children),
        None => builder.elem(
            alloc.alloc(),
            NodeKind::ParagraphProperties,
            "pPr",
            Vec::new(),
            ppr_children,
        ),
    };
    let mut next_children = para.children.to_vec();
    if let Some(idx) = ppr_idx {
        next_children[idx] = OoxmlNode::Element(updated_ppr);
    } else {
        next_children.insert(0, OoxmlNode::Element(updated_ppr));
    }
    para.with_children(next_children)
}

pub(super) fn convert_cell_paragraphs_to_del_with_marks(
    cell: &Arc<OoxmlElement>,
    mark_multi_para_breaks: bool,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Arc<OoxmlElement> {
    let para_indices: Vec<usize> = cell
        .children
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            c.as_element()
                .is_some_and(|e| e.kind == NodeKind::Paragraph)
                .then_some(i)
        })
        .collect();
    let last_para_idx = para_indices.last().copied();
    let next_children: Vec<OoxmlNode> = cell
        .children
        .iter()
        .enumerate()
        .map(|(idx, c)| match c {
            OoxmlNode::Element(ce) if ce.kind == NodeKind::Paragraph => {
                let mut del_p = convert_paragraph_runs_to_del(ce, meta, builder, alloc, created);
                if mark_multi_para_breaks && Some(idx) != last_para_idx {
                    del_p = attach_ppr_rpr_rev_marker(&del_p, "del", meta, builder, alloc, created);
                }
                OoxmlNode::Element(del_p)
            }
            _ => c.clone(),
        })
        .collect();
    cell.with_children(next_children)
}

pub(super) fn convert_cell_paragraphs_to_del(
    cell: &Arc<OoxmlElement>,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Arc<OoxmlElement> {
    convert_cell_paragraphs_to_del_with_marks(cell, false, meta, builder, alloc, created)
}

pub(super) fn apply_insert_table_row_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    row_index: usize,
    meta: &RevisionMeta,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable_for_tracked(&part, index, table_id, false)?.clone();
    let matrix = TableMatrix::from_table(&tbl)?;
    if row_index > matrix.rows.len() {
        return Err(StoreRejection::OutOfBounds);
    }

    let builder = WmlBuilder::for_part(&part);
    let (cloned_row, mut created) = clone_row_for_insert(&matrix, row_index, &builder, alloc);
    let ins_id = alloc.alloc();
    created.push(ins_id);
    let ins_elem = builder.generic_wml(ins_id, "ins", meta.attrs(&builder), Vec::new());
    let tracked_row = update_tr_pr(
        &cloned_row,
        |children, _| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| {
                    n.as_element().is_none_or(|e| {
                        !matches!(e.local_name.as_ref(), "ins" | "del" | "trPrChange")
                    })
                })
                .collect();
            out.push(OoxmlNode::Element(ins_elem));
            out
        },
        &builder,
        alloc,
    );

    let insert_child_idx = if row_index < matrix.rows.len() {
        matrix.rows[row_index].child_index
    } else {
        matrix
            .rows
            .last()
            .map_or(tbl.children.len(), |r| r.child_index + 1)
    };
    let mut next_children = tbl.children.to_vec();
    next_children.insert(insert_child_idx, OoxmlNode::Element(tracked_row));
    let updated_tbl = tbl.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, table_id, updated_tbl)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![table_id],
        created_nodes: created,
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn apply_delete_table_row_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    row_id: NodeId,
    base_rev_id: i64,
    meta: &RevisionMeta,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let row = find_element_indexed(&part, index, row_id).ok_or(StoreRejection::NodeNotFound)?;
    if row.kind != NodeKind::TableRow {
        return Err(StoreRejection::InvalidOperation(
            "DeleteTableRowTracked target must be a table row".to_owned(),
        ));
    }
    let table_id = index
        .parent_of(row_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let tbl = require_table_editable_for_tracked(&part, index, table_id, false)?.clone();
    let row_lock = ancestor_sdt_lock(&part, index, row_id);
    if row_lock.content_locked || row_lock.data_bound || subtree_has_locked_sdt(row) {
        return Err(StoreRejection::ContentControlLocked);
    }
    if contains_section_mark(row) {
        return Err(StoreRejection::InvalidOperation(
            "cannot delete table row containing section mark".to_owned(),
        ));
    }

    let matrix = TableMatrix::from_table(&tbl)?;
    let live_rows = matrix
        .rows
        .iter()
        .filter(|r| !row_is_tracked_deleted(&r.elem))
        .count();
    if live_rows <= 1 && !row_is_tracked_deleted(row) {
        return Err(StoreRejection::BlockRequired);
    }

    let same_author_ins = find_tr_pr(row).is_some_and(|trpr| {
        trpr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| c.is_wml("ins") && c.wml_attr("author") == Some(meta.author.as_str()))
    });
    let builder = WmlBuilder::for_part(&part);
    if same_author_ins && matrix.rows.len() > 1 {
        let updated_tbl = remove_rows_from_table(&tbl, &BTreeSet::from([row_id]), &builder, alloc)?;
        let updated_part = replace_element_in_part(&part, index, table_id, updated_tbl)?;
        commit_part_to_package(pkg, index, updated_part);
        return Ok(AppliedOpSummary {
            impact: ImpactClass::FlowStructural,
            dirty_nodes: vec![table_id],
            created_nodes: Vec::new(),
            deleted_nodes: vec![row_id],
            touched_parts: vec![target_part.clone()],
        });
    }

    let mut created = Vec::new();
    let del_id = alloc.alloc();
    created.push(del_id);
    let row_del_elem = builder.generic_wml(del_id, "del", meta.attrs(&builder), Vec::new());
    let mut updated_row = update_tr_pr(
        row,
        |children, _| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("del")))
                .collect();
            out.push(OoxmlNode::Element(row_del_elem));
            out
        },
        &builder,
        alloc,
    );

    let mut next_offset = 1i64;
    let next_row_children: Vec<OoxmlNode> = updated_row
        .children
        .iter()
        .map(|c| match c {
            OoxmlNode::Element(ce) if ce.kind == NodeKind::TableCell => {
                let cell_meta = sequential_meta(base_rev_id, next_offset, meta);
                next_offset += 1;
                OoxmlNode::Element(convert_cell_paragraphs_to_del(
                    ce,
                    &cell_meta,
                    &builder,
                    alloc,
                    &mut created,
                ))
            }
            _ => c.clone(),
        })
        .collect();
    updated_row = updated_row.with_children(next_row_children);

    let updated_part = replace_element_in_part(&part, index, row_id, updated_row)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![table_id, row_id],
        created_nodes: created,
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn apply_insert_table_cell_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    req: &InsertTableCellTrackedReq<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if let Some(w) = req.width_twips
        && !(1..=MAX_PAGE_SIZE_TWIPS).contains(&w)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "cell width {w} must be in 1..={MAX_PAGE_SIZE_TWIPS}"
        )));
    }
    let part = pkg
        .part(req.part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let row = find_element_indexed(&part, index, req.row_id).ok_or(StoreRejection::NodeNotFound)?;
    if row.kind != NodeKind::TableRow {
        return Err(StoreRejection::InvalidOperation(
            "InsertTableCellTracked target must be a table row".to_owned(),
        ));
    }
    let table_id = index
        .parent_of(req.row_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let tbl = require_table_editable_for_tracked(&part, index, table_id, false)?.clone();
    let row_lock = ancestor_sdt_lock(&part, index, req.row_id);
    if row_lock.content_locked || row_lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    let matrix = TableMatrix::from_table(&tbl)?;
    let row_info = matrix
        .rows
        .iter()
        .find(|r| r.elem.id == req.row_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    if req.cell_index > row_info.cells.len() {
        return Err(StoreRejection::OutOfBounds);
    }
    let width = req.width_twips.unwrap_or_else(|| {
        let col = row_info
            .cells
            .get(req.cell_index)
            .or_else(|| row_info.cells.last())
            .map_or(0, |c| c.col_start);
        matrix.grid_widths.get(col).copied().unwrap_or(2_400)
    });

    let builder = WmlBuilder::for_part(&part);
    let template_tc = row_info
        .cells
        .get(req.cell_index)
        .or_else(|| row_info.cells.last())
        .map(|c| c.elem.as_ref());
    let mut new_cell = build_empty_cell(width, template_tc, None, 1, &builder, alloc);
    let mut created = Vec::new();
    collect_subtree_ids(&new_cell, &mut created);

    let cell_ins_id = alloc.alloc();
    created.push(cell_ins_id);
    let cell_ins =
        builder.generic_wml(cell_ins_id, "cellIns", req.meta.attrs(&builder), Vec::new());
    new_cell = update_tc_pr(
        &new_cell,
        |mut children, _| {
            children.push(OoxmlNode::Element(cell_ins));
            children
        },
        &builder,
        alloc,
    );

    let mut next_cells: Vec<Arc<OoxmlElement>> =
        row_info.cells.iter().map(|c| Arc::clone(&c.elem)).collect();
    next_cells.insert(req.cell_index, new_cell);
    let mut next_tr_children = Vec::with_capacity(row.children.len() + 1);
    let mut inserted = false;
    let mut cell_pos = 0usize;
    for child in &row.children {
        if child
            .as_element()
            .is_some_and(|e| e.kind == NodeKind::TableCell)
        {
            if cell_pos == req.cell_index {
                next_tr_children.push(OoxmlNode::Element(Arc::clone(&next_cells[req.cell_index])));
                inserted = true;
            }
            next_tr_children.push(child.clone());
            cell_pos += 1;
        } else {
            next_tr_children.push(child.clone());
        }
    }
    if !inserted {
        next_tr_children.push(OoxmlNode::Element(Arc::clone(&next_cells[req.cell_index])));
    }
    let updated_row = row.with_children(next_tr_children);

    let mut updated_tbl = tbl.with_children(
        tbl.children
            .iter()
            .map(|c| match c {
                OoxmlNode::Element(ce) if ce.id == req.row_id => {
                    OoxmlNode::Element(Arc::clone(&updated_row))
                }
                _ => c.clone(),
            })
            .collect(),
    );
    let new_row_cols = row_info.cells.iter().map(|c| c.col_span).sum::<usize>() + 1;
    if new_row_cols > matrix.grid_widths.len() {
        let mut widths = matrix.grid_widths.clone();
        while widths.len() < new_row_cols {
            widths.push(width);
        }
        updated_tbl = replace_tbl_grid(&updated_tbl, &widths, &builder, alloc);
    }

    let updated_part = replace_element_in_part(&part, index, table_id, updated_tbl)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![table_id, req.row_id],
        created_nodes: created,
        deleted_nodes: Vec::new(),
        touched_parts: vec![req.part_id.clone()],
    })
}

pub(super) fn apply_delete_table_cell_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    cell_id: NodeId,
    _base_rev_id: i64,
    meta: &RevisionMeta,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let cell = find_element_indexed(&part, index, cell_id).ok_or(StoreRejection::NodeNotFound)?;
    if cell.kind != NodeKind::TableCell {
        return Err(StoreRejection::InvalidOperation(
            "DeleteTableCellTracked target must be a table cell".to_owned(),
        ));
    }
    let row_id = index
        .parent_of(cell_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let table_id = index
        .parent_of(row_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let tbl = require_table_editable_for_tracked(&part, index, table_id, false)?.clone();
    let row = find_element_indexed(&part, index, row_id).ok_or(StoreRejection::NodeNotFound)?;
    let lock = ancestor_sdt_lock(&part, index, cell_id);
    if lock.content_locked || lock.data_bound || subtree_has_locked_sdt(cell) {
        return Err(StoreRejection::ContentControlLocked);
    }
    if contains_section_mark(cell) {
        return Err(StoreRejection::InvalidOperation(
            "cannot delete table cell containing section mark".to_owned(),
        ));
    }

    let live_cells = row
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableCell && !cell_is_tracked_deleted(e))
        .count();
    if live_cells <= 1 && !cell_is_tracked_deleted(cell) {
        return Err(StoreRejection::BlockRequired);
    }

    let same_author_ins = find_tc_pr(cell).is_some_and(|tcpr| {
        tcpr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| c.is_wml("cellIns") && c.wml_attr("author") == Some(meta.author.as_str()))
    });
    let builder = WmlBuilder::for_part(&part);
    if same_author_ins {
        let updated_tbl =
            remove_cells_from_table(&tbl, &BTreeSet::from([cell_id]), &builder, alloc)?;
        let updated_part = replace_element_in_part(&part, index, table_id, updated_tbl)?;
        commit_part_to_package(pkg, index, updated_part);
        return Ok(AppliedOpSummary {
            impact: ImpactClass::FlowStructural,
            dirty_nodes: vec![table_id, row_id],
            created_nodes: Vec::new(),
            deleted_nodes: vec![cell_id],
            touched_parts: vec![target_part.clone()],
        });
    }

    let mut created = Vec::new();
    let del_id = alloc.alloc();
    created.push(del_id);
    let cell_del = builder.generic_wml(del_id, "cellDel", meta.attrs(&builder), Vec::new());
    let mut updated_cell = update_tc_pr(
        cell,
        |children, _| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("cellDel")))
                .collect();
            out.push(OoxmlNode::Element(cell_del));
            out
        },
        &builder,
        alloc,
    );
    updated_cell =
        convert_cell_paragraphs_to_del(&updated_cell, meta, &builder, alloc, &mut created);

    let updated_part = replace_element_in_part(&part, index, cell_id, updated_cell)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![table_id, row_id, cell_id],
        created_nodes: created,
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn clean_tcpr_snapshot_children(
    tcpr: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    tcpr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| {
            !(e.namespace == XmlNamespace::Wml
                && matches!(
                    e.local_name.as_ref(),
                    "tcPrChange" | "cellIns" | "cellDel" | "cellMerge"
                ))
        })
        .map(|e| OoxmlNode::Element(clone_subtree_fresh_ids(e, alloc)))
        .collect()
}

pub(super) fn attach_cell_merge_elem(
    tc: &OoxmlElement,
    new_vmerge: VMergeKind,
    prior_vmerge: Option<VMergeKind>,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (Arc<OoxmlElement>, NodeId) {
    let updated_tc = with_tc_w_and_span(tc, None, None, Some(Some(new_vmerge)), builder, alloc);
    let merge_id = alloc.alloc();
    let mut attrs = meta.attrs(builder);
    attrs.push(builder.attr(
        "vMerge",
        match new_vmerge {
            VMergeKind::Restart => "rest",
            VMergeKind::Continue => "cont",
        },
    ));
    if let Some(orig) = prior_vmerge {
        attrs.push(builder.attr(
            "vMergeOrig",
            match orig {
                VMergeKind::Restart => "rest",
                VMergeKind::Continue => "cont",
            },
        ));
    }
    let cm_elem = builder.generic_wml(merge_id, "cellMerge", attrs, Vec::new());
    let final_tc = update_tc_pr(
        &updated_tc,
        |children, _| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("cellMerge")))
                .collect();
            out.push(OoxmlNode::Element(cm_elem));
            out
        },
        builder,
        alloc,
    );
    (final_tc, merge_id)
}

pub(super) fn attach_tc_pr_change(
    tc: &Arc<OoxmlElement>,
    prior_tc_pr: Option<&Arc<OoxmlElement>>,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let snap_children =
        prior_tc_pr.map_or_else(Vec::new, |p| clean_tcpr_snapshot_children(p, alloc));
    let snap = builder.generic_wml(alloc.alloc(), "tcPr", Vec::new(), snap_children);
    let chg = builder.generic_wml(
        alloc.alloc(),
        "tcPrChange",
        meta.attrs(builder),
        vec![OoxmlNode::Element(snap)],
    );
    update_tc_pr(
        tc,
        |children, _| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("tcPrChange")))
                .collect();
            out.push(OoxmlNode::Element(chg));
            out
        },
        builder,
        alloc,
    )
}

pub(super) fn build_merged_anchor_blocks(
    mut anchor_blocks: Vec<OoxmlNode>,
    copied_blocks: Vec<OoxmlNode>,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Vec<OoxmlNode> {
    if anchor_blocks.is_empty() {
        anchor_blocks.push(OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            Vec::new(),
        )));
    }
    if copied_blocks.is_empty() {
        return anchor_blocks;
    }

    let mut ins_blocks: Vec<OoxmlNode> = copied_blocks
        .into_iter()
        .map(|node| match node {
            OoxmlNode::Element(ce) if ce.kind == NodeKind::Paragraph => OoxmlNode::Element(
                wrap_paragraph_runs_in_rev(&ce, false, meta, builder, alloc, created),
            ),
            other => other,
        })
        .collect();

    if let Some(OoxmlNode::Element(anchor_last)) = anchor_blocks.last()
        && anchor_last.kind == NodeKind::Paragraph
        && ins_blocks
            .first()
            .and_then(OoxmlNode::as_element)
            .is_some_and(|e| e.kind == NodeKind::Paragraph)
    {
        let marked_last =
            attach_ppr_rpr_rev_marker(anchor_last, "ins", meta, builder, alloc, created);
        if let Some(slot) = anchor_blocks.last_mut() {
            *slot = OoxmlNode::Element(marked_last);
        }
    }

    let ins_len = ins_blocks.len();
    for idx in 0..ins_len.saturating_sub(1) {
        if ins_blocks
            .get(idx + 1)
            .and_then(OoxmlNode::as_element)
            .is_some_and(|e| e.kind == NodeKind::Paragraph)
            && let Some(OoxmlNode::Element(cur_p)) = ins_blocks.get(idx)
            && cur_p.kind == NodeKind::Paragraph
        {
            let marked = attach_ppr_rpr_rev_marker(cur_p, "ins", meta, builder, alloc, created);
            ins_blocks[idx] = OoxmlNode::Element(marked);
        }
    }
    anchor_blocks.extend(ins_blocks);
    anchor_blocks
}
