use super::{
    AppliedOpSummary, Arc, BTreeSet, ImpactClass, MAX_PAGE_SIZE_TWIPS, NodeId, NodeIdAllocator,
    NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, PartId, PartIndex, RevisionMeta,
    SetTableCellPropsArgs, SetTableRowPropsArgs, StoreRejection, TableMatrix, TablePropsArgs,
    TrackedContCellSpec, TrackedTableCellPropertiesSpec, TrackedTablePropertiesSpec,
    TrackedTableRowPropertiesSpec, VMergeKind, WmlBuilder, XmlNamespace, ancestor_sdt_lock,
    attach_cell_merge_elem, attach_tc_pr_change, build_merged_anchor_blocks, cell_blocks,
    clone_subtree_fresh_ids, commit_part_to_package, contains_section_mark,
    convert_cell_paragraphs_to_del, convert_cell_paragraphs_to_del_with_marks,
    find_element_indexed, find_tbl_grid, find_tbl_pr, find_tc_pr, find_tr_pr,
    is_meaningful_cell_block, mutate_row_element_props, mutate_single_cell_props,
    mutate_tbl_pr_for_args, read_tracking_settings, replace_cells_in_tr, replace_element_in_part,
    replace_tbl_grid, require_table_editable_for_tracked, sequential_meta, sort_property_children,
    subtree_has_locked_sdt, sum_grid_width, update_tc_pr, update_tr_pr, validate_cell_props_args,
    validate_merge_rectangle, validate_row_props_args, validate_table_props_args,
    with_tc_w_and_span,
};

pub(super) fn build_tracked_continuation_cell(
    cell: &Arc<OoxmlElement>,
    spec: TrackedContCellSpec,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Arc<OoxmlElement> {
    let prior_tc_pr = find_tc_pr(cell).cloned();
    let span_grew = spec.span_cols > spec.old_col_span;
    let mut cont_cell = with_tc_w_and_span(
        cell,
        span_grew.then_some(spec.merged_w),
        span_grew.then_some(spec.span_cols),
        Some(Some(VMergeKind::Continue)),
        builder,
        alloc,
    );
    let (cont_cm, cm_id) = attach_cell_merge_elem(
        &cont_cell,
        VMergeKind::Continue,
        spec.prior_vmerge,
        meta,
        builder,
        alloc,
    );
    created.push(cm_id);
    cont_cell = cont_cm;
    if span_grew {
        cont_cell = attach_tc_pr_change(&cont_cell, prior_tc_pr.as_ref(), meta, builder, alloc);
    }
    convert_cell_paragraphs_to_del_with_marks(&cont_cell, true, meta, builder, alloc, created)
}

pub(super) fn build_tracked_merged_del_cell(
    cell: &Arc<OoxmlElement>,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Arc<OoxmlElement> {
    let del_id = alloc.alloc();
    created.push(del_id);
    let cell_del = builder.generic_wml(del_id, "cellDel", meta.attrs(builder), Vec::new());
    let marked = update_tc_pr(
        cell,
        |children, _| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("cellDel")))
                .collect();
            out.push(OoxmlNode::Element(cell_del));
            out
        },
        builder,
        alloc,
    );
    convert_cell_paragraphs_to_del(&marked, meta, builder, alloc, created)
}

pub(super) fn apply_merge_table_cells_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    cell_ids: &[NodeId],
    rev: (i64, &RevisionMeta),
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let (_base_rev_id, meta) = rev;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable_for_tracked(&part, index, table_id, false)?.clone();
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
    let anchor_placement = &matrix.rows[rect.min_r].cells[anchor_slot.physical_idx];
    let anchor_cell = &anchor_placement.elem;
    let anchor_prior_tc_pr = find_tc_pr(anchor_cell).cloned();

    let mut anchor_blocks: Vec<OoxmlNode> = Vec::new();
    let mut copied_blocks: Vec<OoxmlNode> = Vec::new();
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
            let lock = ancestor_sdt_lock(&part, index, cell.elem.id);
            if lock.content_locked || lock.data_bound || subtree_has_locked_sdt(&cell.elem) {
                return Err(StoreRejection::ContentControlLocked);
            }
            if r == rect.min_r && cell.elem.id == anchor_cell.id {
                anchor_blocks = cell_blocks(&cell.elem);
            } else if cell.vmerge != Some(VMergeKind::Continue) {
                for b in cell_blocks(&cell.elem) {
                    if is_meaningful_cell_block(&b) {
                        let fresh = match &b {
                            OoxmlNode::Element(be) => {
                                OoxmlNode::Element(clone_subtree_fresh_ids(be, alloc))
                            }
                            _ => b,
                        };
                        copied_blocks.push(fresh);
                    }
                }
            }
        }
    }

    let builder = WmlBuilder::for_part(&part);
    let mut created = Vec::new();
    let merged_blocks = build_merged_anchor_blocks(
        anchor_blocks,
        copied_blocks,
        meta,
        &builder,
        alloc,
        &mut created,
    );

    let span_cols = rect.max_c - rect.min_c + 1;
    let span_rows = rect.max_r - rect.min_r + 1;
    let merged_w = sum_grid_width(&matrix.grid_widths, rect.min_c, span_cols);

    let mut updated_anchor = if span_cols > anchor_placement.col_span {
        with_tc_w_and_span(
            anchor_cell,
            Some(merged_w),
            Some(span_cols),
            None,
            &builder,
            alloc,
        )
    } else {
        Arc::clone(anchor_cell)
    };
    if span_rows > 1 {
        let (tc_with_cm, cm_id) = attach_cell_merge_elem(
            &updated_anchor,
            VMergeKind::Restart,
            anchor_placement.vmerge,
            meta,
            &builder,
            alloc,
        );
        created.push(cm_id);
        updated_anchor = tc_with_cm;
    }
    if span_cols > anchor_placement.col_span {
        updated_anchor = attach_tc_pr_change(
            &updated_anchor,
            anchor_prior_tc_pr.as_ref(),
            meta,
            &builder,
            alloc,
        );
    }

    let mut anchor_children = Vec::with_capacity(merged_blocks.len() + 1);
    if let Some(tc_pr) = find_tc_pr(&updated_anchor) {
        anchor_children.push(OoxmlNode::Element(Arc::clone(tc_pr)));
    }
    anchor_children.extend(merged_blocks);
    let final_anchor = updated_anchor.with_children(anchor_children);

    let mut new_rows = Vec::with_capacity(matrix.rows.len());
    for (r, row) in matrix.rows.iter().enumerate() {
        if r < rect.min_r || r > rect.max_r {
            new_rows.push(Arc::clone(&row.elem));
            continue;
        }
        let mut next_cells = Vec::with_capacity(row.cells.len());
        let mut handled_first_col_in_row = false;
        for cell in &row.cells {
            let in_rect = cell.col_start >= rect.min_c && cell.col_start <= rect.max_c;
            if !in_rect {
                next_cells.push(Arc::clone(&cell.elem));
                continue;
            }
            if !handled_first_col_in_row {
                handled_first_col_in_row = true;
                if r == rect.min_r {
                    next_cells.push(Arc::clone(&final_anchor));
                } else {
                    next_cells.push(build_tracked_continuation_cell(
                        &cell.elem,
                        TrackedContCellSpec {
                            prior_vmerge: cell.vmerge,
                            old_col_span: cell.col_span,
                            span_cols,
                            merged_w,
                        },
                        meta,
                        &builder,
                        alloc,
                        &mut created,
                    ));
                }
            } else {
                next_cells.push(build_tracked_merged_del_cell(
                    &cell.elem,
                    meta,
                    &builder,
                    alloc,
                    &mut created,
                ));
            }
        }
        new_rows.push(replace_cells_in_tr(&row.elem, next_cells));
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
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn clean_tbl_or_tr_snapshot_children(
    elem: &OoxmlElement,
    drop_locals: &[&str],
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| {
            !(e.namespace == XmlNamespace::Wml && drop_locals.contains(&e.local_name.as_ref()))
        })
        .map(|e| OoxmlNode::Element(clone_subtree_fresh_ids(e, alloc)))
        .collect()
}

pub(super) fn attach_pr_change_element(
    container: &Arc<OoxmlElement>,
    change_local: &str,
    snapshot_elem: Arc<OoxmlElement>,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let chg = builder.generic_wml(
        alloc.alloc(),
        change_local,
        meta.attrs(builder),
        vec![OoxmlNode::Element(snapshot_elem)],
    );
    let mut children: Vec<OoxmlNode> = container
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml(change_local)))
        .cloned()
        .collect();
    children.push(OoxmlNode::Element(chg));
    let sorted = sort_property_children(&container.local_name, children);
    container.with_children(sorted)
}

pub(super) fn apply_set_table_properties_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    spec: &TrackedTablePropertiesSpec,
    rev: (i64, &RevisionMeta),
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let (base_rev_id, meta) = rev;
    let args = TablePropsArgs {
        table_id,
        style_id: spec.style_id.as_ref(),
        alignment: spec.alignment,
        width_twips: spec.width_twips,
        borders: spec.borders.as_deref(),
        header_row_count: spec.header_row_count,
    };
    validate_table_props_args(&args)?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable_for_tracked(
        &part,
        index,
        table_id,
        spec.header_row_count.is_some(),
    )?
    .clone();
    let matrix = TableMatrix::from_table(&tbl)?;
    if let Some(count) = spec.header_row_count
        && count > matrix.rows.len()
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "header_row_count {count} exceeds table row count {}",
            matrix.rows.len()
        )));
    }

    let builder = WmlBuilder::for_part(&part);
    let track_fmt = !read_tracking_settings(pkg).do_not_track_formatting;
    let prior_tbl_pr = find_tbl_pr(&tbl).cloned();
    let mut updated_tbl = mutate_tbl_pr_for_args(&tbl, &args, &builder, alloc);

    let mut next_offset = 0i64;
    if track_fmt {
        let tbl_meta = sequential_meta(base_rev_id, next_offset, meta);
        next_offset += 1;
        let snap_children = prior_tbl_pr.as_ref().map_or_else(Vec::new, |p| {
            clean_tbl_or_tr_snapshot_children(p, &["tblPrChange"], alloc)
        });
        let snap_pr = builder.elem(
            alloc.alloc(),
            NodeKind::TableProperties,
            "tblPr",
            Vec::new(),
            snap_children,
        );
        let live_pr = find_tbl_pr(&updated_tbl).cloned().unwrap_or_else(|| {
            builder.elem(
                alloc.alloc(),
                NodeKind::TableProperties,
                "tblPr",
                Vec::new(),
                Vec::new(),
            )
        });
        let tracked_pr =
            attach_pr_change_element(&live_pr, "tblPrChange", snap_pr, &tbl_meta, &builder, alloc);
        let mut next_children: Vec<OoxmlNode> = vec![OoxmlNode::Element(tracked_pr)];
        for child in &updated_tbl.children {
            if child
                .as_element()
                .is_none_or(|e| e.kind != NodeKind::TableProperties && !e.is_wml("tblPr"))
            {
                next_children.push(child.clone());
            }
        }
        updated_tbl = updated_tbl.with_children(next_children);
    }

    if let Some(count) = spec.header_row_count {
        let mut row_idx = 0usize;
        let next_children: Vec<OoxmlNode> = updated_tbl
            .children
            .iter()
            .map(|child| {
                let Some(tr) = child.as_element() else {
                    return child.clone();
                };
                if tr.kind != NodeKind::TableRow {
                    return child.clone();
                }
                let is_header = row_idx < count;
                row_idx += 1;
                let prior_tr_pr = find_tr_pr(tr).cloned();
                let mut next_tr = update_tr_pr(
                    tr,
                    |pr_children, alloc| {
                        let mut filtered: Vec<OoxmlNode> = pr_children
                            .into_iter()
                            .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("tblHeader")))
                            .collect();
                        if is_header {
                            filtered.push(OoxmlNode::Element(builder.generic_wml(
                                alloc.alloc(),
                                "tblHeader",
                                Vec::new(),
                                Vec::new(),
                            )));
                        }
                        filtered
                    },
                    &builder,
                    alloc,
                );
                if track_fmt {
                    let tr_meta = sequential_meta(base_rev_id, next_offset, meta);
                    next_offset += 1;
                    next_tr = attach_tr_pr_change(
                        &next_tr,
                        prior_tr_pr.as_ref(),
                        &tr_meta,
                        &builder,
                        alloc,
                    );
                }
                OoxmlNode::Element(next_tr)
            })
            .collect();
        updated_tbl = updated_tbl.with_children(next_children);
    }

    let updated_part = replace_element_in_part(&part, index, table_id, updated_tbl)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![table_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn attach_tr_pr_change(
    tr: &Arc<OoxmlElement>,
    prior_tr_pr: Option<&Arc<OoxmlElement>>,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let snap_children = prior_tr_pr.map_or_else(Vec::new, |p| {
        clean_tbl_or_tr_snapshot_children(p, &["trPrChange", "ins", "del"], alloc)
    });
    let snap = builder.generic_wml(alloc.alloc(), "trPr", Vec::new(), snap_children);
    let live_tr_pr = find_tr_pr(tr)
        .cloned()
        .unwrap_or_else(|| builder.generic_wml(alloc.alloc(), "trPr", Vec::new(), Vec::new()));
    let tracked = attach_pr_change_element(&live_tr_pr, "trPrChange", snap, meta, builder, alloc);
    let mut next_children = vec![OoxmlNode::Element(tracked)];
    for child in &tr.children {
        if child.as_element().is_none_or(|e| !e.is_wml("trPr")) {
            next_children.push(child.clone());
        }
    }
    tr.with_children(next_children)
}

pub(super) fn apply_set_table_row_properties_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    row_ids: &[NodeId],
    spec: &TrackedTableRowPropertiesSpec,
    rev: (i64, &RevisionMeta),
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let (base_rev_id, meta) = rev;
    let args = SetTableRowPropsArgs {
        row_ids,
        height_twips: spec.height_twips,
        height_rule: spec.height_rule,
        cant_split: spec.cant_split,
        is_header: spec.is_header,
        row_alignment: spec.row_alignment,
        cell_h_align: spec.cell_h_align,
        cell_v_align: spec.cell_v_align,
    };
    validate_row_props_args(&args)?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut unique_ids = Vec::with_capacity(row_ids.len());
    let mut seen = BTreeSet::new();
    for &rid in row_ids {
        if seen.insert(rid) {
            let row =
                find_element_indexed(&part, index, rid).ok_or(StoreRejection::NodeNotFound)?;
            if row.kind != NodeKind::TableRow {
                return Err(StoreRejection::InvalidOperation(
                    "SetTableRowPropertiesTracked target must be a table row".to_owned(),
                ));
            }
            let lock = ancestor_sdt_lock(&part, index, rid);
            if lock.content_locked || lock.data_bound {
                return Err(StoreRejection::ContentControlLocked);
            }
            unique_ids.push(rid);
        }
    }

    let builder = WmlBuilder::for_part(&part);
    let track_fmt = !read_tracking_settings(pkg).do_not_track_formatting;
    let mut updated_part = part;
    let mut working_index = index.clone();
    let mut next_offset = 0i64;
    for &rid in &unique_ids {
        let row = find_element_indexed(&updated_part, &working_index, rid)
            .ok_or(StoreRejection::NodeNotFound)?
            .clone();
        let prior_tr_pr = find_tr_pr(&row).cloned();
        let mut next_row = mutate_row_element_props(&row, &args, &builder, alloc);
        if track_fmt {
            let row_meta = sequential_meta(base_rev_id, next_offset, meta);
            next_offset += 1;
            next_row =
                attach_tr_pr_change(&next_row, prior_tr_pr.as_ref(), &row_meta, &builder, alloc);
        }
        updated_part = replace_element_in_part(&updated_part, &working_index, rid, next_row)?;
        working_index = PartIndex::build(&updated_part);
    }
    *index = working_index;
    Arc::make_mut(&mut pkg.parts).insert(updated_part.part_id.clone(), updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: unique_ids,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn apply_set_table_cell_properties_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    cell_ids: &[NodeId],
    spec: &TrackedTableCellPropertiesSpec,
    rev: (i64, &RevisionMeta),
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let (base_rev_id, meta) = rev;
    let args = SetTableCellPropsArgs {
        cell_ids,
        width: spec.width,
        margins: spec.margins,
        wrap_text: spec.wrap_text,
        v_align: spec.v_align,
        h_align: spec.h_align,
    };
    validate_cell_props_args(&args)?;
    if cell_ids.is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "cell_ids cannot be empty".to_owned(),
        ));
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut unique_ids = Vec::with_capacity(cell_ids.len());
    let mut seen = BTreeSet::new();
    for &cid in cell_ids {
        if seen.insert(cid) {
            let cell =
                find_element_indexed(&part, index, cid).ok_or(StoreRejection::NodeNotFound)?;
            if cell.kind != NodeKind::TableCell {
                return Err(StoreRejection::InvalidOperation(
                    "SetTableCellPropertiesTracked target must be a table cell".to_owned(),
                ));
            }
            let lock = ancestor_sdt_lock(&part, index, cid);
            if lock.content_locked || lock.data_bound {
                return Err(StoreRejection::ContentControlLocked);
            }
            unique_ids.push(cid);
        }
    }

    let builder = WmlBuilder::for_part(&part);
    let track_fmt = !read_tracking_settings(pkg).do_not_track_formatting;
    let mut updated_part = part;
    let mut working_index = index.clone();
    let mut next_offset = 0i64;
    for &cid in &unique_ids {
        let cell = find_element_indexed(&updated_part, &working_index, cid)
            .ok_or(StoreRejection::NodeNotFound)?
            .clone();
        let prior_tc_pr = find_tc_pr(&cell).cloned();
        let mut next_cell = mutate_single_cell_props(&cell, &args, &builder, alloc);
        if track_fmt {
            let cell_meta = sequential_meta(base_rev_id, next_offset, meta);
            next_offset += 1;
            next_cell = attach_tc_pr_change(
                &next_cell,
                prior_tc_pr.as_ref(),
                &cell_meta,
                &builder,
                alloc,
            );
        }
        updated_part = replace_element_in_part(&updated_part, &working_index, cid, next_cell)?;
        working_index = PartIndex::build(&updated_part);
    }
    *index = working_index;
    Arc::make_mut(&mut pkg.parts).insert(updated_part.part_id.clone(), updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: unique_ids,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn apply_set_table_column_widths_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    widths_twips: &[i32],
    rev: (i64, &RevisionMeta),
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let (base_rev_id, meta) = rev;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable_for_tracked(&part, index, table_id, true)?.clone();
    let matrix = TableMatrix::from_table(&tbl)?;
    if widths_twips.len() != matrix.num_cols {
        return Err(StoreRejection::InvalidArgs(format!(
            "widths_twips length {} must match table column count {}",
            widths_twips.len(),
            matrix.num_cols
        )));
    }
    for &w in widths_twips {
        if !(1..=MAX_PAGE_SIZE_TWIPS).contains(&w) {
            return Err(StoreRejection::InvalidArgs(format!(
                "column width {w} must be in 1..={MAX_PAGE_SIZE_TWIPS}"
            )));
        }
    }

    let builder = WmlBuilder::for_part(&part);
    let track_fmt = !read_tracking_settings(pkg).do_not_track_formatting;
    let prior_grid = find_tbl_grid(&tbl).cloned();
    let mut next_offset = 0i64;

    let mut next_rows = Vec::with_capacity(matrix.rows.len());
    for row in &matrix.rows {
        let next_cells: Vec<Arc<OoxmlElement>> = row
            .cells
            .iter()
            .map(|cell| {
                let prior_tc_pr = find_tc_pr(&cell.elem).cloned();
                let w = sum_grid_width(widths_twips, cell.col_start, cell.col_span);
                let mut updated_cell =
                    with_tc_w_and_span(&cell.elem, Some(w), None, None, &builder, alloc);
                if track_fmt {
                    let c_meta = sequential_meta(base_rev_id, next_offset, meta);
                    next_offset += 1;
                    updated_cell = attach_tc_pr_change(
                        &updated_cell,
                        prior_tc_pr.as_ref(),
                        &c_meta,
                        &builder,
                        alloc,
                    );
                }
                updated_cell
            })
            .collect();
        next_rows.push(replace_cells_in_tr(&row.elem, next_cells));
    }

    let mut row_iter = next_rows.into_iter();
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
    let mut updated_tbl = replace_tbl_grid(
        &tbl.with_children(next_tbl_children),
        widths_twips,
        &builder,
        alloc,
    );

    if track_fmt && let Some(live_grid) = find_tbl_grid(&updated_tbl).cloned() {
        let grid_meta = sequential_meta(base_rev_id, next_offset, meta);
        let snap_cols = prior_grid.as_ref().map_or_else(Vec::new, |g| {
            clean_tbl_or_tr_snapshot_children(g, &["tblGridChange"], alloc)
        });
        let snap_grid = builder.elem(
            alloc.alloc(),
            NodeKind::TableGrid,
            "tblGrid",
            Vec::new(),
            snap_cols,
        );
        let tracked_grid = attach_pr_change_element(
            &live_grid,
            "tblGridChange",
            snap_grid,
            &grid_meta,
            &builder,
            alloc,
        );
        let next_children: Vec<OoxmlNode> = updated_tbl
            .children
            .iter()
            .map(|c| match c {
                OoxmlNode::Element(ce)
                    if ce.kind == NodeKind::TableGrid || ce.is_wml("tblGrid") =>
                {
                    OoxmlNode::Element(Arc::clone(&tracked_grid))
                }
                _ => c.clone(),
            })
            .collect();
        updated_tbl = updated_tbl.with_children(next_children);
    }

    let updated_part = replace_element_in_part(&part, index, table_id, updated_tbl)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![table_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}
