use super::{
    AppliedOpSummary, Arc, DEFAULT_COL_WIDTH_TWIPS, ImpactClass, InsertTableArgs,
    MAX_PAGE_SIZE_TWIPS, MAX_TABLE_CELLS, MAX_TABLE_COLS, MAX_TABLE_ROWS, NodeId, NodeIdAllocator,
    NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId, PartIndex, StoreRejection,
    TableBorderEdge, TableMatrix, VMergeKind, WmlBuilder, ancestor_sdt_lock,
    clone_subtree_fresh_ids, collect_subtree_ids, commit_part_to_package, find_element_indexed,
    governing_content_width_twips, is_story_root_elem, parse_i32_bytes, replace_element_in_part,
    sort_property_children, subtree_has_locked_sdt, subtree_has_revision_markup,
    validate_non_empty_xml,
};

pub(crate) fn find_wml_child<'a>(
    elem: &'a OoxmlElement,
    local: &str,
) -> Option<&'a Arc<OoxmlElement>> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
}

pub(crate) fn find_tc_pr(tc: &OoxmlElement) -> Option<&Arc<OoxmlElement>> {
    find_wml_child(tc, "tcPr")
}

pub(crate) fn find_tr_pr(tr: &OoxmlElement) -> Option<&Arc<OoxmlElement>> {
    find_wml_child(tr, "trPr")
}

pub(crate) fn find_tbl_pr(tbl: &OoxmlElement) -> Option<&Arc<OoxmlElement>> {
    tbl.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::TableProperties || e.is_wml("tblPr"))
}

pub(crate) fn find_tbl_grid(tbl: &OoxmlElement) -> Option<&Arc<OoxmlElement>> {
    tbl.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::TableGrid || e.is_wml("tblGrid"))
}

pub(super) fn cell_grid_span(tc: &OoxmlElement) -> usize {
    find_tc_pr(tc)
        .and_then(|pr| find_wml_child(pr, "gridSpan"))
        .and_then(|gs| gs.wml_attr("val"))
        .and_then(|v| parse_i32_bytes(v.as_bytes()))
        .map_or(1, |n| usize::try_from(n.clamp(1, 1024)).unwrap_or(1))
}

pub(super) fn cell_vmerge(tc: &OoxmlElement) -> Option<VMergeKind> {
    let vm = find_tc_pr(tc).and_then(|pr| find_wml_child(pr, "vMerge"))?;
    match vm.wml_attr("val") {
        Some("restart") => Some(VMergeKind::Restart),
        _ => Some(VMergeKind::Continue),
    }
}

pub(super) fn row_grid_before(tr: &OoxmlElement) -> usize {
    find_tr_pr(tr)
        .and_then(|pr| find_wml_child(pr, "gridBefore"))
        .and_then(|gb| gb.wml_attr("val"))
        .and_then(|v| parse_i32_bytes(v.as_bytes()))
        .map_or(0, |n| usize::try_from(n.clamp(0, 1024)).unwrap_or(0))
}

pub(super) fn row_has_tbl_header(tr: &OoxmlElement) -> bool {
    find_tr_pr(tr)
        .and_then(|pr| find_wml_child(pr, "tblHeader"))
        .is_some_and(|th| {
            th.wml_attr("val")
                .is_none_or(|v| !matches!(v, "0" | "false" | "off"))
        })
}

pub(super) fn read_grid_widths(tbl: &OoxmlElement) -> Vec<i32> {
    let Some(grid) = find_tbl_grid(tbl) else {
        return Vec::new();
    };
    grid.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("gridCol"))
        .map(|col| {
            col.wml_attr("w")
                .and_then(|v| parse_i32_bytes(v.as_bytes()))
                .filter(|&w| w > 0)
                .unwrap_or(DEFAULT_COL_WIDTH_TWIPS)
        })
        .collect()
}

pub(crate) fn require_table_editable<'a>(
    part: &'a OoxmlPart,
    index: &PartIndex,
    table_id: NodeId,
    check_wrapper_lock: bool,
) -> Result<&'a Arc<OoxmlElement>, StoreRejection> {
    let tbl = find_element_indexed(part, index, table_id).ok_or(StoreRejection::NodeNotFound)?;
    if tbl.kind != NodeKind::Table {
        return Err(StoreRejection::InvalidOperation(
            "target node is not a table".to_owned(),
        ));
    }
    if subtree_has_revision_markup(tbl) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(part, index, table_id);
    if lock.content_locked
        || lock.data_bound
        || (check_wrapper_lock && lock.wrapper_locked)
        || subtree_has_locked_sdt(tbl)
    {
        return Err(StoreRejection::ContentControlLocked);
    }
    Ok(tbl)
}

pub(crate) fn enclosing_table_id(
    part: &OoxmlPart,
    index: &PartIndex,
    node_id: NodeId,
) -> Option<NodeId> {
    let parent_id = index.parent_of(node_id)?;
    let parent = find_element_indexed(part, index, parent_id)?;
    if parent.kind == NodeKind::Table {
        Some(parent.id)
    } else if parent.kind == NodeKind::TableRow {
        let tbl_id = index.parent_of(parent.id)?;
        let tbl = find_element_indexed(part, index, tbl_id)?;
        (tbl.kind == NodeKind::Table).then_some(tbl.id)
    } else {
        None
    }
}

pub(crate) fn update_tc_pr(
    tc: &OoxmlElement,
    mutate: impl FnOnce(Vec<OoxmlNode>, &mut NodeIdAllocator) -> Vec<OoxmlNode>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let existing = find_tc_pr(tc);
    let prior = existing.map_or_else(Vec::new, |p| p.children.to_vec());
    let next_tc_pr_children = sort_property_children("tcPr", mutate(prior, alloc));

    let mut next_children = Vec::with_capacity(tc.children.len() + 1);
    if !next_tc_pr_children.is_empty() {
        let new_pr = match existing {
            Some(prev) => prev.with_children(next_tc_pr_children),
            None => builder.generic_wml(alloc.alloc(), "tcPr", Vec::new(), next_tc_pr_children),
        };
        next_children.push(OoxmlNode::Element(new_pr));
    }
    for child in &tc.children {
        if child.as_element().is_some_and(|e| e.is_wml("tcPr")) {
            continue;
        }
        next_children.push(child.clone());
    }
    tc.with_children(next_children)
}

pub(crate) fn update_tr_pr(
    tr: &OoxmlElement,
    mutate: impl FnOnce(Vec<OoxmlNode>, &mut NodeIdAllocator) -> Vec<OoxmlNode>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let existing = find_tr_pr(tr);
    let prior = existing.map_or_else(Vec::new, |p| p.children.to_vec());
    let next_tr_pr_children = sort_property_children("trPr", mutate(prior, alloc));

    let mut next_children = Vec::with_capacity(tr.children.len() + 1);
    if !next_tr_pr_children.is_empty() {
        let new_pr = match existing {
            Some(prev) => prev.with_children(next_tr_pr_children),
            None => builder.generic_wml(alloc.alloc(), "trPr", Vec::new(), next_tr_pr_children),
        };
        next_children.push(OoxmlNode::Element(new_pr));
    }
    for child in &tr.children {
        if child.as_element().is_some_and(|e| e.is_wml("trPr")) {
            continue;
        }
        next_children.push(child.clone());
    }
    tr.with_children(next_children)
}

pub(crate) fn update_tbl_pr(
    tbl: &OoxmlElement,
    mutate: impl FnOnce(Vec<OoxmlNode>, &mut NodeIdAllocator) -> Vec<OoxmlNode>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let existing = find_tbl_pr(tbl);
    let prior = existing.map_or_else(Vec::new, |p| p.children.to_vec());
    let next_pr_children = sort_property_children("tblPr", mutate(prior, alloc));

    let mut next_children = Vec::with_capacity(tbl.children.len() + 1);
    if !next_pr_children.is_empty() {
        let new_pr = match existing {
            Some(prev) => prev.with_children(next_pr_children),
            None => builder.elem(
                alloc.alloc(),
                NodeKind::TableProperties,
                "tblPr",
                Vec::new(),
                next_pr_children,
            ),
        };
        next_children.push(OoxmlNode::Element(new_pr));
    }
    for child in &tbl.children {
        if child
            .as_element()
            .is_some_and(|e| e.kind == NodeKind::TableProperties || e.is_wml("tblPr"))
        {
            continue;
        }
        next_children.push(child.clone());
    }
    tbl.with_children(next_children)
}

pub(crate) fn replace_tbl_grid(
    tbl: &OoxmlElement,
    widths: &[i32],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let cols: Vec<OoxmlNode> = widths
        .iter()
        .map(|w| {
            OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "gridCol",
                vec![builder.attr("w", w.to_string())],
                Vec::new(),
            ))
        })
        .collect();
    let new_grid = match find_tbl_grid(tbl) {
        Some(prev) => prev.with_children(cols),
        None => builder.elem(
            alloc.alloc(),
            NodeKind::TableGrid,
            "tblGrid",
            Vec::new(),
            cols,
        ),
    };

    let mut next_children = Vec::with_capacity(tbl.children.len() + 1);
    let mut inserted = false;
    for child in &tbl.children {
        if let Some(ce) = child.as_element() {
            if ce.kind == NodeKind::TableGrid || ce.is_wml("tblGrid") {
                if !inserted {
                    next_children.push(OoxmlNode::Element(Arc::clone(&new_grid)));
                    inserted = true;
                }
                continue;
            }
            if !inserted && ce.kind == NodeKind::TableRow {
                next_children.push(OoxmlNode::Element(Arc::clone(&new_grid)));
                inserted = true;
            }
        }
        next_children.push(child.clone());
    }
    if !inserted {
        next_children.push(OoxmlNode::Element(new_grid));
    }
    tbl.with_children(next_children)
}

pub(crate) fn with_tc_w_and_span(
    tc: &OoxmlElement,
    width_twips: Option<i32>,
    grid_span: Option<usize>,
    vmerge: Option<Option<VMergeKind>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    update_tc_pr(
        tc,
        |children, alloc| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| {
                    let Some(e) = n.as_element() else {
                        return true;
                    };
                    if width_twips.is_some() && e.is_wml("tcW") {
                        return false;
                    }
                    if grid_span.is_some() && e.is_wml("gridSpan") {
                        return false;
                    }
                    if vmerge.is_some() && e.is_wml("vMerge") {
                        return false;
                    }
                    true
                })
                .collect();

            if let Some(w) = width_twips {
                out.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "tcW",
                    vec![
                        builder.attr("w", w.to_string()),
                        builder.attr("type", "dxa"),
                    ],
                    Vec::new(),
                )));
            }
            if let Some(span) = grid_span
                && span > 1
            {
                out.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "gridSpan",
                    vec![builder.attr("val", span.to_string())],
                    Vec::new(),
                )));
            }
            if let Some(vm) = vmerge {
                match vm {
                    Some(VMergeKind::Restart) => {
                        out.push(OoxmlNode::Element(builder.generic_wml(
                            alloc.alloc(),
                            "vMerge",
                            vec![builder.attr("val", "restart")],
                            Vec::new(),
                        )));
                    }
                    Some(VMergeKind::Continue) => {
                        out.push(OoxmlNode::Element(builder.generic_wml(
                            alloc.alloc(),
                            "vMerge",
                            Vec::new(),
                            Vec::new(),
                        )));
                    }
                    None => {}
                }
            }
            out
        },
        builder,
        alloc,
    )
}

pub(crate) fn sum_grid_width(widths: &[i32], col_start: usize, col_span: usize) -> i32 {
    let end = (col_start + col_span).min(widths.len());
    widths[col_start.min(end)..end]
        .iter()
        .fold(0i32, |acc, &w| acc.saturating_add(w))
        .max(1)
}

pub(crate) fn build_empty_cell(
    width_twips: i32,
    template_tc: Option<&OoxmlElement>,
    vmerge: Option<VMergeKind>,
    grid_span: usize,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut pr_children = Vec::new();
    if let Some(tmpl) = template_tc
        && let Some(tmpl_pr) = find_tc_pr(tmpl)
    {
        for child in &tmpl_pr.children {
            let Some(ce) = child.as_element() else {
                continue;
            };
            if matches!(
                ce.local_name.as_ref(),
                "tcW"
                    | "gridSpan"
                    | "vMerge"
                    | "hMerge"
                    | "tcPrChange"
                    | "cellIns"
                    | "cellDel"
                    | "cellMerge"
            ) {
                continue;
            }
            pr_children.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)));
        }
    }

    let base_cell = builder.elem(
        alloc.alloc(),
        NodeKind::TableCell,
        "tc",
        Vec::new(),
        vec![
            OoxmlNode::Element(builder.generic_wml(alloc.alloc(), "tcPr", Vec::new(), pr_children)),
            OoxmlNode::Element(builder.elem(
                alloc.alloc(),
                NodeKind::Paragraph,
                "p",
                Vec::new(),
                Vec::new(),
            )),
        ],
    );
    with_tc_w_and_span(
        &base_cell,
        Some(width_twips),
        Some(grid_span),
        Some(vmerge),
        builder,
        alloc,
    )
}

pub(super) fn default_table_borders(
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let children = TableBorderEdge::TBL_ORDER
        .iter()
        .map(|edge| {
            OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                edge.as_wml_local(),
                vec![
                    builder.attr("val", "single"),
                    builder.attr("sz", "4"),
                    builder.attr("space", "0"),
                    builder.attr("color", "auto"),
                ],
                Vec::new(),
            ))
        })
        .collect();
    builder.generic_wml(alloc.alloc(), "tblBorders", Vec::new(), children)
}

pub(super) fn default_tbl_look(
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    builder.generic_wml(
        alloc.alloc(),
        "tblLook",
        vec![
            builder.attr("val", "04A0"),
            builder.attr("firstRow", "1"),
            builder.attr("lastRow", "0"),
            builder.attr("firstColumn", "1"),
            builder.attr("lastColumn", "0"),
            builder.attr("noHBand", "0"),
            builder.attr("noVBand", "1"),
        ],
        Vec::new(),
    )
}

pub(super) fn validate_col_widths(
    widths: Option<&[i32]>,
    cols: usize,
    default_total: i32,
) -> Result<Vec<i32>, StoreRejection> {
    match widths {
        Some(list) => {
            if list.len() != cols {
                return Err(StoreRejection::InvalidArgs(format!(
                    "column_widths_twips length {} must match cols {}",
                    list.len(),
                    cols
                )));
            }
            for &w in list {
                if !(1..=MAX_PAGE_SIZE_TWIPS).contains(&w) {
                    return Err(StoreRejection::InvalidArgs(format!(
                        "column width {w} must be in 1..={MAX_PAGE_SIZE_TWIPS}"
                    )));
                }
            }
            Ok(list.to_vec())
        }
        None => {
            let cols_i32 = i32::try_from(cols).unwrap_or(1).max(1);
            let base = (default_total / cols_i32).max(360);
            let mut out = vec![base; cols];
            let rem = default_total - base.saturating_mul(cols_i32);
            if rem > 0
                && let Some(first) = out.first_mut()
            {
                *first = first.saturating_add(rem);
            }
            Ok(out)
        }
    }
}

pub(crate) fn is_valid_block_container(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::Body
            | NodeKind::TableCell
            | NodeKind::Note
            | NodeKind::Comment
            | NodeKind::ContentControlContent
    ) || elem.is_wml("hdr")
        || elem.is_wml("ftr")
        || elem.is_wml("txbxContent")
        || elem.is_wml("sdtContent")
}

pub(super) fn apply_insert_table(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: InsertTableArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if args.rows == 0 || args.rows > MAX_TABLE_ROWS {
        return Err(StoreRejection::InvalidArgs(format!(
            "table rows {} must be in 1..={MAX_TABLE_ROWS}",
            args.rows
        )));
    }
    if args.cols == 0 || args.cols > MAX_TABLE_COLS {
        return Err(StoreRejection::InvalidArgs(format!(
            "table cols {} must be in 1..={MAX_TABLE_COLS}",
            args.cols
        )));
    }
    if args.rows.saturating_mul(args.cols) > MAX_TABLE_CELLS {
        return Err(StoreRejection::InvalidArgs(format!(
            "table cell count cannot exceed {MAX_TABLE_CELLS}"
        )));
    }
    if let Some(style) = args.style_id {
        validate_non_empty_xml("style_id", style)?;
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let anchor = find_element_indexed(&part, index, args.anchor_block_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    if !matches!(anchor.kind, NodeKind::Paragraph | NodeKind::Table) {
        return Err(StoreRejection::InvalidOperation(
            "InsertTable anchor_block_id must be a paragraph or table".to_owned(),
        ));
    }
    let loc = index
        .location(args.anchor_block_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let parent_id = loc.parent.ok_or(StoreRejection::InvalidOperation(
        "cannot insert table outside a container".to_owned(),
    ))?;
    let parent =
        find_element_indexed(&part, index, parent_id).ok_or(StoreRejection::NodeNotFound)?;
    if !is_valid_block_container(parent) {
        return Err(StoreRejection::InvalidOperation(
            "anchor_block_id parent cannot host block tables".to_owned(),
        ));
    }
    if subtree_has_revision_markup(anchor) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(&part, index, args.anchor_block_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    let default_total = governing_content_width_twips(&part, index, args.anchor_block_id);
    let widths = validate_col_widths(args.column_widths_twips, args.cols, default_total)?;
    let total_width = widths.iter().fold(0i32, |acc, &w| acc.saturating_add(w));

    let builder = WmlBuilder::for_part(&part);
    let mut tbl_pr_children = Vec::new();
    if let Some(style) = args.style_id {
        tbl_pr_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "tblStyle",
            vec![builder.attr("val", style)],
            Vec::new(),
        )));
    }
    tbl_pr_children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "tblW",
        vec![
            builder.attr("w", total_width.to_string()),
            builder.attr("type", "dxa"),
        ],
        Vec::new(),
    )));
    tbl_pr_children.push(OoxmlNode::Element(default_table_borders(&builder, alloc)));
    tbl_pr_children.push(OoxmlNode::Element(default_tbl_look(&builder, alloc)));

    let tbl_pr = builder.elem(
        alloc.alloc(),
        NodeKind::TableProperties,
        "tblPr",
        Vec::new(),
        tbl_pr_children,
    );
    let grid_cols: Vec<OoxmlNode> = widths
        .iter()
        .map(|w| {
            OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "gridCol",
                vec![builder.attr("w", w.to_string())],
                Vec::new(),
            ))
        })
        .collect();
    let tbl_grid = builder.elem(
        alloc.alloc(),
        NodeKind::TableGrid,
        "tblGrid",
        Vec::new(),
        grid_cols,
    );

    let mut tbl_children = Vec::with_capacity(args.rows + 2);
    tbl_children.push(OoxmlNode::Element(tbl_pr));
    tbl_children.push(OoxmlNode::Element(tbl_grid));

    let mut created = Vec::new();
    for _ in 0..args.rows {
        let mut tr_children = Vec::with_capacity(args.cols);
        for &w in &widths {
            let cell = build_empty_cell(w, None, None, 1, &builder, alloc);
            collect_subtree_ids(&cell, &mut created);
            tr_children.push(OoxmlNode::Element(cell));
        }
        let tr_id = alloc.alloc();
        created.push(tr_id);
        let tr = builder.elem(tr_id, NodeKind::TableRow, "tr", Vec::new(), tr_children);
        tbl_children.push(OoxmlNode::Element(tr));
    }

    let tbl_id = alloc.alloc();
    created.push(tbl_id);
    let tbl = builder.elem(tbl_id, NodeKind::Table, "tbl", Vec::new(), tbl_children);

    let insert_idx = if args.insert_after {
        loc.child_index + 1
    } else {
        loc.child_index
    };
    let mut next_parent_children = parent.children.to_vec();
    next_parent_children.insert(insert_idx, OoxmlNode::Element(tbl));

    let has_following_block = next_parent_children[insert_idx + 1..]
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|e| {
            matches!(
                e.kind,
                NodeKind::Paragraph | NodeKind::Table | NodeKind::ContentControl
            )
        });
    if is_story_root_elem(parent) && !has_following_block {
        let trail_id = alloc.alloc();
        created.push(trail_id);
        let trail_p = builder.elem(trail_id, NodeKind::Paragraph, "p", Vec::new(), Vec::new());
        next_parent_children.insert(insert_idx + 1, OoxmlNode::Element(trail_p));
    }

    let updated_parent = parent.with_children(next_parent_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![parent_id],
        created_nodes: created,
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn clone_row_for_insert(
    matrix: &TableMatrix,
    row_index: usize,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (Arc<OoxmlElement>, Vec<NodeId>) {
    let template_idx = if row_index == 0 { 0 } else { row_index - 1 };
    let template_row = &matrix.rows[template_idx];
    let keep_tbl_header =
        row_index < matrix.rows.len() && row_has_tbl_header(&matrix.rows[row_index].elem);

    let mut next_tr_children = Vec::new();
    if let Some(tr_pr) = find_tr_pr(&template_row.elem) {
        let mut pr_kids = Vec::new();
        for child in &tr_pr.children {
            let Some(ce) = child.as_element() else {
                continue;
            };
            if ce.is_wml("trHeight") || (!keep_tbl_header && ce.is_wml("tblHeader")) {
                continue;
            }
            pr_kids.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)));
        }
        if !pr_kids.is_empty() {
            next_tr_children.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "trPr",
                Vec::new(),
                pr_kids,
            )));
        }
    }

    let mut created = Vec::new();
    for cell in &template_row.cells {
        let crosses_vmerge = row_index > 0
            && row_index < matrix.rows.len()
            && matrix.slots[row_index]
                .get(cell.col_start)
                .copied()
                .flatten()
                .is_some_and(|below| {
                    matrix.rows[row_index].cells[below.physical_idx].vmerge
                        == Some(VMergeKind::Continue)
                        && below.anchor_col_start == cell.col_start
                        && below.anchor_col_span == cell.col_span
                });
        let vm = crosses_vmerge.then_some(VMergeKind::Continue);
        let w = sum_grid_width(&matrix.grid_widths, cell.col_start, cell.col_span);
        let new_cell = build_empty_cell(w, Some(&cell.elem), vm, cell.col_span, builder, alloc);
        collect_subtree_ids(&new_cell, &mut created);
        next_tr_children.push(OoxmlNode::Element(new_cell));
    }

    let tr_id = alloc.alloc();
    created.push(tr_id);
    let tr = builder.elem(
        tr_id,
        NodeKind::TableRow,
        "tr",
        Vec::new(),
        next_tr_children,
    );
    (tr, created)
}

pub(super) fn apply_insert_table_row(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    row_index: usize,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable(&part, index, table_id, false)?.clone();
    let matrix = TableMatrix::from_table(&tbl)?;
    if row_index > matrix.rows.len() {
        return Err(StoreRejection::OutOfBounds);
    }
    if matrix.rows.len() >= MAX_TABLE_ROWS {
        return Err(StoreRejection::InvalidArgs(format!(
            "table rows cannot exceed {MAX_TABLE_ROWS}"
        )));
    }

    let builder = WmlBuilder::for_part(&part);
    let (new_row, created) = clone_row_for_insert(&matrix, row_index, &builder, alloc);

    let insert_child_idx = if row_index < matrix.rows.len() {
        matrix.rows[row_index].child_index
    } else {
        matrix
            .rows
            .last()
            .map_or(tbl.children.len(), |r| r.child_index + 1)
    };
    let mut next_children = tbl.children.to_vec();
    next_children.insert(insert_child_idx, OoxmlNode::Element(new_row));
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
