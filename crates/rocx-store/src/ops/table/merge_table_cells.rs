use super::{
    AppliedOpSummary, Arc, BTreeSet, HashSet, ImpactClass, MAX_PAGE_SIZE_TWIPS, MAX_TABLE_COLS,
    MergeRect, NodeId, NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, PartId,
    PartIndex, RowInfo, StoreRejection, TableMatrix, VMergeKind, WmlBuilder, build_empty_cell,
    clone_subtree_fresh_ids, collect_subtree_ids, commit_part_to_package, contains_section_mark,
    find_element_indexed, find_ppr, find_tc_pr, replace_element_in_part, replace_tbl_grid,
    require_table_editable, sum_grid_width, with_tc_w_and_span,
};

pub(crate) fn cell_blocks(tc: &OoxmlElement) -> Vec<OoxmlNode> {
    tc.children
        .iter()
        .filter(|c| c.as_element().is_none_or(|e| !e.is_wml("tcPr")))
        .cloned()
        .collect()
}

pub(super) fn is_trivial_empty_paragraph(node: &OoxmlNode) -> bool {
    let Some(elem) = node.as_element() else {
        return false;
    };
    elem.kind == NodeKind::Paragraph && elem.children.is_empty()
}

pub(super) fn cell_with_blocks_and_tcpr(
    tc: &OoxmlElement,
    blocks: Vec<OoxmlNode>,
    vmerge: Option<Option<VMergeKind>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let updated_tc = with_tc_w_and_span(tc, None, None, vmerge, builder, alloc);
    let mut next_children = Vec::with_capacity(blocks.len() + 1);
    if let Some(tc_pr) = find_tc_pr(&updated_tc) {
        next_children.push(OoxmlNode::Element(Arc::clone(tc_pr)));
    }
    next_children.extend(blocks);
    updated_tc.with_children(next_children)
}

pub(crate) fn repair_vmerge_for_deleted_row(
    matrix: &TableMatrix,
    del_idx: usize,
    rows_mut: &mut [Arc<OoxmlElement>],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    // 1) If deleting a `Restart` row, promote or unwrap row `del_idx + 1`'s continuation cells.
    if del_idx + 1 < matrix.rows.len() {
        let next_idx = del_idx + 1;
        let mut next_row = rows_mut[next_idx].clone();
        let mut next_children = next_row.children.to_vec();
        let mut changed = false;

        for del_cell in &matrix.rows[del_idx].cells {
            if del_cell.vmerge != Some(VMergeKind::Restart) {
                continue;
            }
            let Some(next_slot) = matrix.slots[next_idx]
                .get(del_cell.col_start)
                .copied()
                .flatten()
            else {
                continue;
            };
            let next_cell = &matrix.rows[next_idx].cells[next_slot.physical_idx];
            if next_cell.vmerge != Some(VMergeKind::Continue)
                || next_cell.col_start != del_cell.col_start
                || next_cell.col_span != del_cell.col_span
            {
                continue;
            }
            let continues_further = del_idx + 2 < matrix.rows.len()
                && matrix.slots[del_idx + 2]
                    .get(del_cell.col_start)
                    .copied()
                    .flatten()
                    .is_some_and(|s2| s2.anchor_cell_id == del_cell.elem.id);

            let new_vm = if continues_further {
                Some(VMergeKind::Restart)
            } else {
                None
            };

            let next_blocks = cell_blocks(&next_cell.elem);
            let del_blocks = cell_blocks(&del_cell.elem);
            let chosen_blocks = if next_blocks.iter().all(is_trivial_empty_paragraph)
                && !del_blocks.iter().all(is_trivial_empty_paragraph)
            {
                del_blocks
                    .iter()
                    .filter_map(|n| {
                        n.as_element()
                            .map(|e| OoxmlNode::Element(clone_subtree_fresh_ids(e, alloc)))
                    })
                    .collect()
            } else {
                next_blocks
            };

            let updated_cell = cell_with_blocks_and_tcpr(
                &next_cell.elem,
                chosen_blocks,
                Some(new_vm),
                builder,
                alloc,
            );
            if let Some(pos) = next_children
                .iter()
                .position(|c| c.as_element().is_some_and(|e| e.id == next_cell.elem.id))
            {
                next_children[pos] = OoxmlNode::Element(updated_cell);
                changed = true;
            }
        }
        if changed {
            next_row = next_row.with_children(next_children);
            rows_mut[next_idx] = next_row;
        }
    }

    // 2) If deleting the final continuation row of an anchor above, clear orphan `Restart`.
    if del_idx > 0 && del_idx + 1 >= matrix.rows.len() {
        let prev_idx = del_idx - 1;
        let mut prev_children = rows_mut[prev_idx].children.to_vec();
        let mut changed = false;
        for prev_cell in &matrix.rows[prev_idx].cells {
            if prev_cell.vmerge == Some(VMergeKind::Restart) {
                let updated_cell =
                    with_tc_w_and_span(&prev_cell.elem, None, None, Some(None), builder, alloc);
                if let Some(pos) = prev_children
                    .iter()
                    .position(|c| c.as_element().is_some_and(|e| e.id == prev_cell.elem.id))
                {
                    prev_children[pos] = OoxmlNode::Element(updated_cell);
                    changed = true;
                }
            }
        }
        if changed {
            rows_mut[prev_idx] = rows_mut[prev_idx].with_children(prev_children);
        }
    } else if del_idx > 0 {
        let prev_idx = del_idx - 1;
        let after_idx = del_idx + 1;
        let mut prev_children = rows_mut[prev_idx].children.to_vec();
        let mut changed = false;
        for prev_cell in &matrix.rows[prev_idx].cells {
            if prev_cell.vmerge != Some(VMergeKind::Restart) {
                continue;
            }
            let still_continues = matrix.slots[after_idx]
                .get(prev_cell.col_start)
                .copied()
                .flatten()
                .is_some_and(|s| s.anchor_cell_id == prev_cell.elem.id);
            if !still_continues {
                let updated_cell =
                    with_tc_w_and_span(&prev_cell.elem, None, None, Some(None), builder, alloc);
                if let Some(pos) = prev_children
                    .iter()
                    .position(|c| c.as_element().is_some_and(|e| e.id == prev_cell.elem.id))
                {
                    prev_children[pos] = OoxmlNode::Element(updated_cell);
                    changed = true;
                }
            }
        }
        if changed {
            rows_mut[prev_idx] = rows_mut[prev_idx].with_children(prev_children);
        }
    }
}

pub(super) fn apply_delete_table_row(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    row_id: NodeId,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let row = find_element_indexed(&part, index, row_id).ok_or(StoreRejection::NodeNotFound)?;
    if row.kind != NodeKind::TableRow {
        return Err(StoreRejection::InvalidOperation(
            "DeleteTableRow target must be a table row".to_owned(),
        ));
    }
    let table_id = index
        .parent_of(row_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let tbl = require_table_editable(&part, index, table_id, false)?.clone();
    let matrix = TableMatrix::from_table(&tbl)?;
    if matrix.rows.len() <= 1 {
        return Err(StoreRejection::BlockRequired);
    }
    let del_idx = matrix
        .rows
        .iter()
        .position(|r| r.elem.id == row_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    if contains_section_mark(&matrix.rows[del_idx].elem) {
        return Err(StoreRejection::InvalidOperation(
            "cannot delete table row containing section mark".to_owned(),
        ));
    }

    let builder = WmlBuilder::for_part(&part);
    let mut rows_mut: Vec<Arc<OoxmlElement>> =
        matrix.rows.iter().map(|r| Arc::clone(&r.elem)).collect();
    repair_vmerge_for_deleted_row(&matrix, del_idx, &mut rows_mut, &builder, alloc);

    let mut doomed = Vec::new();
    collect_subtree_ids(&matrix.rows[del_idx].elem, &mut doomed);

    let mut row_iter = rows_mut.into_iter().enumerate();
    let mut next_tbl_children = Vec::with_capacity(tbl.children.len());
    for child in &tbl.children {
        if child
            .as_element()
            .is_some_and(|e| e.kind == NodeKind::TableRow)
        {
            if let Some((idx, r_elem)) = row_iter.next()
                && idx != del_idx
            {
                next_tbl_children.push(OoxmlNode::Element(r_elem));
            }
        } else {
            next_tbl_children.push(child.clone());
        }
    }

    let updated_tbl = tbl.with_children(next_tbl_children);
    let updated_part = replace_element_in_part(&part, index, table_id, updated_tbl)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![table_id],
        created_nodes: Vec::new(),
        deleted_nodes: doomed,
        touched_parts: vec![target_part.clone()],
    })
}

/// Removes every table row whose [`NodeId`] is in `deleted_row_ids`, repairing `vMerge` spans.
pub(crate) fn remove_rows_from_table(
    tbl: &Arc<OoxmlElement>,
    deleted_row_ids: &BTreeSet<NodeId>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let mut current = Arc::clone(tbl);
    loop {
        let matrix = TableMatrix::from_table(&current)?;
        let Some(del_idx) = matrix
            .rows
            .iter()
            .rposition(|r| deleted_row_ids.contains(&r.elem.id))
        else {
            return Ok(current);
        };
        if matrix.rows.len() <= 1 {
            return Err(StoreRejection::BlockRequired);
        }
        let mut rows_mut: Vec<Arc<OoxmlElement>> =
            matrix.rows.iter().map(|r| Arc::clone(&r.elem)).collect();
        repair_vmerge_for_deleted_row(&matrix, del_idx, &mut rows_mut, builder, alloc);

        let mut row_iter = rows_mut.into_iter().enumerate();
        let mut next_children = Vec::with_capacity(current.children.len());
        for child in &current.children {
            if child
                .as_element()
                .is_some_and(|e| e.kind == NodeKind::TableRow)
            {
                if let Some((idx, r_elem)) = row_iter.next()
                    && idx != del_idx
                {
                    next_children.push(OoxmlNode::Element(r_elem));
                }
            } else {
                next_children.push(child.clone());
            }
        }
        current = current.with_children(next_children);
    }
}

pub(super) fn insert_column_into_row(
    row: &RowInfo,
    col_index: usize,
    width: i32,
    new_widths: &[i32],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (Arc<OoxmlElement>, Vec<NodeId>) {
    let mut created = Vec::new();
    let mut next_cells: Vec<Arc<OoxmlElement>> = Vec::with_capacity(row.cells.len() + 1);
    let mut handled = false;

    for cell in &row.cells {
        let cell_end = cell.col_start + cell.col_span;
        if !handled && col_index > cell.col_start && col_index < cell_end {
            // Spanning cell covers insertion point -> expand its gridSpan by 1.
            let new_span = cell.col_span + 1;
            let new_w = sum_grid_width(new_widths, cell.col_start, new_span);
            let expanded = with_tc_w_and_span(
                &cell.elem,
                Some(new_w),
                Some(new_span),
                None,
                builder,
                alloc,
            );
            next_cells.push(expanded);
            handled = true;
            continue;
        }
        if !handled && col_index <= cell.col_start {
            let new_cell = build_empty_cell(width, Some(&cell.elem), None, 1, builder, alloc);
            collect_subtree_ids(&new_cell, &mut created);
            next_cells.push(new_cell);
            handled = true;
        }
        next_cells.push(Arc::clone(&cell.elem));
    }
    if !handled {
        let tmpl = row.cells.last().map(|c| c.elem.as_ref());
        let new_cell = build_empty_cell(width, tmpl, None, 1, builder, alloc);
        collect_subtree_ids(&new_cell, &mut created);
        next_cells.push(new_cell);
    }

    let mut cell_iter = next_cells.into_iter();
    let mut next_tr_children = Vec::with_capacity(row.elem.children.len() + 1);
    for child in &row.elem.children {
        if child
            .as_element()
            .is_some_and(|e| e.kind == NodeKind::TableCell)
        {
            if let Some(c) = cell_iter.next() {
                next_tr_children.push(OoxmlNode::Element(c));
            }
        } else {
            next_tr_children.push(child.clone());
        }
    }
    for extra in cell_iter {
        next_tr_children.push(OoxmlNode::Element(extra));
    }

    (row.elem.with_children(next_tr_children), created)
}

pub(super) fn apply_insert_table_column(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    col_index: usize,
    width_twips: Option<i32>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable(&part, index, table_id, false)?.clone();
    let matrix = TableMatrix::from_table(&tbl)?;
    if col_index > matrix.num_cols {
        return Err(StoreRejection::OutOfBounds);
    }
    if matrix.num_cols >= MAX_TABLE_COLS {
        return Err(StoreRejection::InvalidArgs(format!(
            "table cols cannot exceed {MAX_TABLE_COLS}"
        )));
    }
    let width = match width_twips {
        Some(w) => {
            if !(1..=MAX_PAGE_SIZE_TWIPS).contains(&w) {
                return Err(StoreRejection::InvalidArgs(format!(
                    "column width {w} must be in 1..={MAX_PAGE_SIZE_TWIPS}"
                )));
            }
            w
        }
        None => {
            let tmpl_col = col_index.min(matrix.num_cols - 1);
            matrix.grid_widths[tmpl_col]
        }
    };

    let mut next_widths = matrix.grid_widths.clone();
    next_widths.insert(col_index, width);

    let builder = WmlBuilder::for_part(&part);
    let mut created = Vec::new();
    let mut new_rows = Vec::with_capacity(matrix.rows.len());
    for row in &matrix.rows {
        let (r_elem, r_created) =
            insert_column_into_row(row, col_index, width, &next_widths, &builder, alloc);
        created.extend(r_created);
        new_rows.push(r_elem);
    }

    let mut row_iter = new_rows.into_iter();
    let mut next_tbl_children = Vec::with_capacity(tbl.children.len());
    for child in &tbl.children {
        if child
            .as_element()
            .is_some_and(|e| e.kind == NodeKind::TableRow)
        {
            if let Some(r_elem) = row_iter.next() {
                next_tbl_children.push(OoxmlNode::Element(r_elem));
            }
        } else {
            next_tbl_children.push(child.clone());
        }
    }
    let with_rows = tbl.with_children(next_tbl_children);
    let updated_tbl = replace_tbl_grid(&with_rows, &next_widths, &builder, alloc);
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

pub(super) fn apply_delete_table_column(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    col_index: usize,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable(&part, index, table_id, false)?.clone();
    let matrix = TableMatrix::from_table(&tbl)?;
    if matrix.num_cols <= 1 {
        return Err(StoreRejection::BlockRequired);
    }
    if col_index >= matrix.num_cols {
        return Err(StoreRejection::OutOfBounds);
    }

    let mut doomed = Vec::new();
    for row in &matrix.rows {
        for cell in &row.cells {
            let cell_end = cell.col_start + cell.col_span;
            if col_index >= cell.col_start
                && col_index < cell_end
                && cell.col_span == 1
                && contains_section_mark(&cell.elem)
            {
                return Err(StoreRejection::InvalidOperation(
                    "cannot delete table column containing section mark".to_owned(),
                ));
            }
        }
    }

    let mut next_widths = matrix.grid_widths.clone();
    next_widths.remove(col_index);

    let builder = WmlBuilder::for_part(&part);
    let mut new_rows = Vec::with_capacity(matrix.rows.len());

    for row in &matrix.rows {
        let mut next_cells = Vec::with_capacity(row.cells.len());
        for cell in &row.cells {
            let cell_end = cell.col_start + cell.col_span;
            if col_index >= cell.col_start && col_index < cell_end {
                if cell.col_span > 1 {
                    let new_span = cell.col_span - 1;
                    let start_after = cell.col_start;
                    let new_w = sum_grid_width(&next_widths, start_after, new_span);
                    next_cells.push(with_tc_w_and_span(
                        &cell.elem,
                        Some(new_w),
                        Some(new_span),
                        None,
                        &builder,
                        alloc,
                    ));
                } else {
                    collect_subtree_ids(&cell.elem, &mut doomed);
                }
            } else {
                next_cells.push(Arc::clone(&cell.elem));
            }
        }

        if next_cells.is_empty() {
            return Err(StoreRejection::BlockRequired);
        }

        let mut cell_iter = next_cells.into_iter();
        let mut next_tr_children = Vec::with_capacity(row.elem.children.len());
        for child in &row.elem.children {
            if child
                .as_element()
                .is_some_and(|e| e.kind == NodeKind::TableCell)
            {
                if let Some(c) = cell_iter.next() {
                    next_tr_children.push(OoxmlNode::Element(c));
                }
            } else {
                next_tr_children.push(child.clone());
            }
        }
        new_rows.push(row.elem.with_children(next_tr_children));
    }

    let mut row_iter = new_rows.into_iter();
    let mut next_tbl_children = Vec::with_capacity(tbl.children.len());
    for child in &tbl.children {
        if child
            .as_element()
            .is_some_and(|e| e.kind == NodeKind::TableRow)
        {
            if let Some(r_elem) = row_iter.next() {
                next_tbl_children.push(OoxmlNode::Element(r_elem));
            }
        } else {
            next_tbl_children.push(child.clone());
        }
    }
    let with_rows = tbl.with_children(next_tbl_children);
    let updated_tbl = replace_tbl_grid(&with_rows, &next_widths, &builder, alloc);
    let updated_part = replace_element_in_part(&part, index, table_id, updated_tbl)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![table_id],
        created_nodes: Vec::new(),
        deleted_nodes: doomed,
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn validate_merge_rectangle(
    matrix: &TableMatrix,
    cell_ids: &[NodeId],
) -> Result<MergeRect, StoreRejection> {
    let mut unique_ids = HashSet::with_capacity(cell_ids.len());
    for &id in cell_ids {
        unique_ids.insert(id);
    }
    if unique_ids.len() < 2 {
        return Err(StoreRejection::InvalidArgs(
            "MergeTableCells requires at least two distinct cells".to_owned(),
        ));
    }

    let mut selected_anchors = HashSet::with_capacity(unique_ids.len());
    for &id in &unique_ids {
        let placement = matrix.find_cell(id).ok_or(StoreRejection::NodeNotFound)?;
        if placement.anchor_cell_id != id && !unique_ids.contains(&placement.anchor_cell_id) {
            return Err(StoreRejection::CellsNotRectangle);
        }
        selected_anchors.insert(placement.anchor_cell_id);
    }

    let mut min_r = usize::MAX;
    let mut max_r = 0usize;
    let mut min_c = usize::MAX;
    let mut max_c = 0usize;
    for (r, row_slots) in matrix.slots.iter().enumerate() {
        for (c, slot_opt) in row_slots.iter().enumerate() {
            if let Some(slot) = slot_opt
                && selected_anchors.contains(&slot.anchor_cell_id)
            {
                min_r = min_r.min(r);
                max_r = max_r.max(r);
                min_c = min_c.min(c);
                max_c = max_c.max(c);
            }
        }
    }
    if min_r > max_r || min_c > max_c {
        return Err(StoreRejection::CellsNotRectangle);
    }

    for row_slots in matrix.slots.iter().take(max_r + 1).skip(min_r) {
        for slot_opt in row_slots.iter().take(max_c + 1).skip(min_c) {
            let Some(slot) = slot_opt else {
                return Err(StoreRejection::CellsNotRectangle);
            };
            if !selected_anchors.contains(&slot.anchor_cell_id) {
                return Err(StoreRejection::CellsNotRectangle);
            }
        }
    }

    Ok(MergeRect {
        min_r,
        max_r,
        min_c,
        max_c,
        selected_anchors,
    })
}

pub(crate) fn is_meaningful_cell_block(node: &OoxmlNode) -> bool {
    let Some(elem) = node.as_element() else {
        return false;
    };
    if elem.kind != NodeKind::Paragraph {
        return true;
    }
    let has_content = elem.children.iter().any(|c| {
        c.as_element()
            .is_some_and(|e| e.kind != NodeKind::ParagraphProperties)
    });
    let has_ppr = find_ppr(elem).is_some_and(|(_, p)| !p.children.is_empty());
    has_content || has_ppr
}

pub(super) fn apply_merge_table_cells(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    cell_ids: &[NodeId],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable(&part, index, table_id, false)?.clone();
    let matrix = TableMatrix::from_table(&tbl)?;
    let rect = validate_merge_rectangle(&matrix, cell_ids)?;
    if rect.selected_anchors.len() < 2 {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::FlowStructural,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }

    let anchor_slot =
        matrix.slots[rect.min_r][rect.min_c].ok_or(StoreRejection::CellsNotRectangle)?;
    let anchor_cell = &matrix.rows[rect.min_r].cells[anchor_slot.physical_idx].elem;

    let mut merged_blocks: Vec<OoxmlNode> = Vec::new();
    let mut doomed = Vec::new();

    for (r, row) in matrix
        .rows
        .iter()
        .enumerate()
        .take(rect.max_r + 1)
        .skip(rect.min_r)
    {
        for cell in &row.cells {
            if cell.col_start < rect.min_c || cell.col_start > rect.max_c {
                continue;
            }
            if contains_section_mark(&cell.elem) {
                return Err(StoreRejection::InvalidOperation(
                    "cannot merge cells containing section marks".to_owned(),
                ));
            }
            if r == rect.min_r && cell.elem.id == anchor_cell.id {
                for b in cell_blocks(&cell.elem) {
                    if is_meaningful_cell_block(&b) {
                        merged_blocks.push(b);
                    }
                }
            } else {
                if cell.vmerge != Some(VMergeKind::Continue) {
                    for b in cell_blocks(&cell.elem) {
                        if is_meaningful_cell_block(&b) {
                            merged_blocks.push(b);
                        }
                    }
                }
                collect_subtree_ids(&cell.elem, &mut doomed);
            }
        }
    }

    let builder = WmlBuilder::for_part(&part);
    if merged_blocks.is_empty() {
        let fallback_p = builder.elem(
            alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            Vec::new(),
        );
        merged_blocks.push(OoxmlNode::Element(fallback_p));
    }

    let span_cols = rect.max_c - rect.min_c + 1;
    let span_rows = rect.max_r - rect.min_r + 1;
    let merged_w = sum_grid_width(&matrix.grid_widths, rect.min_c, span_cols);
    let anchor_vm = (span_rows > 1).then_some(VMergeKind::Restart);

    let updated_anchor = with_tc_w_and_span(
        anchor_cell,
        Some(merged_w),
        Some(span_cols),
        Some(anchor_vm),
        &builder,
        alloc,
    );
    let mut final_anchor_children = Vec::with_capacity(merged_blocks.len() + 1);
    if let Some(tc_pr) = find_tc_pr(&updated_anchor) {
        final_anchor_children.push(OoxmlNode::Element(Arc::clone(tc_pr)));
    }
    final_anchor_children.extend(merged_blocks);
    let final_anchor = updated_anchor.with_children(final_anchor_children);

    let mut created = Vec::new();
    let mut new_rows = Vec::with_capacity(matrix.rows.len());
    for (r, row) in matrix.rows.iter().enumerate() {
        if r < rect.min_r || r > rect.max_r {
            new_rows.push(Arc::clone(&row.elem));
            continue;
        }
        let mut next_cells = Vec::with_capacity(row.cells.len());
        let mut emitted_merged_slot = false;
        for cell in &row.cells {
            let in_rect = cell.col_start >= rect.min_c && cell.col_start <= rect.max_c;
            if !in_rect {
                next_cells.push(Arc::clone(&cell.elem));
                continue;
            }
            if !emitted_merged_slot {
                emitted_merged_slot = true;
                if r == rect.min_r {
                    next_cells.push(Arc::clone(&final_anchor));
                } else {
                    let cont = build_empty_cell(
                        merged_w,
                        Some(anchor_cell),
                        Some(VMergeKind::Continue),
                        span_cols,
                        &builder,
                        alloc,
                    );
                    collect_subtree_ids(&cont, &mut created);
                    next_cells.push(cont);
                }
            }
        }
        let mut cell_iter = next_cells.into_iter();
        let mut next_tr_children = Vec::with_capacity(row.elem.children.len());
        for child in &row.elem.children {
            if child
                .as_element()
                .is_some_and(|e| e.kind == NodeKind::TableCell)
            {
                if let Some(c) = cell_iter.next() {
                    next_tr_children.push(OoxmlNode::Element(c));
                }
            } else {
                next_tr_children.push(child.clone());
            }
        }
        new_rows.push(row.elem.with_children(next_tr_children));
    }

    let mut row_iter = new_rows.into_iter();
    let mut next_tbl_children = Vec::with_capacity(tbl.children.len());
    for child in &tbl.children {
        if child
            .as_element()
            .is_some_and(|e| e.kind == NodeKind::TableRow)
        {
            if let Some(r_elem) = row_iter.next() {
                next_tbl_children.push(OoxmlNode::Element(r_elem));
            }
        } else {
            next_tbl_children.push(child.clone());
        }
    }
    let updated_tbl = tbl.with_children(next_tbl_children);
    let updated_part = replace_element_in_part(&part, index, table_id, updated_tbl)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![table_id],
        created_nodes: created,
        deleted_nodes: doomed,
        touched_parts: vec![target_part.clone()],
    })
}
