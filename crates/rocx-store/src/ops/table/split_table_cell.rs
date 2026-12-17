use super::{
    AppliedOpSummary, Arc, BorderAttrsInput, CellSplitContext, HashSet, ImpactClass,
    MAX_PAGE_SIZE_TWIPS, MAX_SPLIT_DIM, MAX_TABLE_COLS, MAX_TABLE_ROWS, MAX_TWIPS_SIGNED, NodeId,
    NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, PartId, PartIndex,
    StoreRejection, TableBorderEdge, TableBorderWrite, TableMatrix, TablePropsArgs,
    TableRowHeightRule, VMergeKind, WmlBuilder, ancestor_sdt_lock, build_border_elem,
    build_empty_cell, collect_subtree_ids, commit_part_to_package, enclosing_table_id,
    find_element_indexed, replace_element_in_part, replace_tbl_grid, require_table_editable,
    subtree_has_revision_markup, sum_grid_width, update_tbl_pr, update_tr_pr,
    validate_border_attrs, validate_non_empty_xml, with_tc_w_and_span,
};

pub(super) fn gcd_usize(mut a: usize, mut b: usize) -> usize {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a.max(1)
}

pub(super) fn lcm_usize(a: usize, b: usize) -> usize {
    (a / gcd_usize(a, b)).saturating_mul(b)
}

pub(super) fn split_widths_even(total: i32, parts: usize) -> Vec<i32> {
    let n = i32::try_from(parts).unwrap_or(1).max(1);
    let base = (total / n).max(1);
    let mut out = vec![base; parts];
    let rem = total - base.saturating_mul(n);
    if rem > 0
        && let Some(first) = out.first_mut()
    {
        *first = first.saturating_add(rem);
    }
    out
}

pub(super) fn subdivide_grid_for_cell_split(
    matrix: &TableMatrix,
    c0: usize,
    cur_span: usize,
    target_cols: usize,
) -> Result<(Vec<i32>, usize, Vec<usize>), StoreRejection> {
    if cur_span.is_multiple_of(target_cols) {
        return Ok((
            matrix.grid_widths.clone(),
            cur_span / target_cols,
            vec![1; matrix.num_cols],
        ));
    }

    let lcm = lcm_usize(cur_span, target_cols);
    let factor = lcm / cur_span;
    let new_total_cols = matrix
        .num_cols
        .saturating_sub(cur_span)
        .saturating_add(cur_span.saturating_mul(factor));
    if new_total_cols > MAX_TABLE_COLS {
        return Err(StoreRejection::InvalidArgs(format!(
            "splitting cell would exceed {MAX_TABLE_COLS} columns"
        )));
    }

    let mut new_widths = Vec::with_capacity(new_total_cols);
    let mut col_multipliers = vec![1usize; matrix.num_cols];
    for (idx, &w) in matrix.grid_widths.iter().enumerate() {
        if idx >= c0 && idx < c0 + cur_span {
            col_multipliers[idx] = factor;
            new_widths.extend(split_widths_even(w, factor));
        } else {
            new_widths.push(w);
        }
    }
    let sub_span = lcm / target_cols;
    Ok((new_widths, sub_span, col_multipliers))
}

pub(super) fn mapped_col_start(c: usize, col_multipliers: &[usize]) -> usize {
    col_multipliers[..c.min(col_multipliers.len())].iter().sum()
}

pub(super) fn mapped_col_span(c: usize, span: usize, col_multipliers: &[usize]) -> usize {
    let end = (c + span).min(col_multipliers.len());
    col_multipliers[c.min(end)..end]
        .iter()
        .sum::<usize>()
        .max(1)
}

pub(crate) fn replace_cells_in_tr(
    tr: &OoxmlElement,
    next_cells: Vec<Arc<OoxmlElement>>,
) -> Arc<OoxmlElement> {
    let mut cell_iter = next_cells.into_iter();
    let mut next_tr_children = Vec::with_capacity(tr.children.len() + 4);
    for child in &tr.children {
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
    tr.with_children(next_tr_children)
}

pub(super) fn apply_split_table_cell(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    cell_id: NodeId,
    target_rows: usize,
    target_cols: usize,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if target_rows == 0
        || target_cols == 0
        || (target_rows == 1 && target_cols == 1)
        || target_rows > MAX_SPLIT_DIM
        || target_cols > MAX_SPLIT_DIM
    {
        return Err(StoreRejection::InvalidArgs(
            "SplitTableCell requires rows >= 1, cols >= 1, and rows * cols > 1 (<= 64 each)"
                .to_owned(),
        ));
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let cell_elem =
        find_element_indexed(&part, index, cell_id).ok_or(StoreRejection::NodeNotFound)?;
    if cell_elem.kind != NodeKind::TableCell {
        return Err(StoreRejection::InvalidOperation(
            "SplitTableCell target must be a table cell".to_owned(),
        ));
    }
    let table_id = enclosing_table_id(&part, index, cell_id).ok_or(StoreRejection::NodeNotFound)?;
    let tbl = require_table_editable(&part, index, table_id, false)?.clone();
    let matrix = TableMatrix::from_table(&tbl)?;

    let placement = matrix
        .find_cell(cell_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if placement.anchor_cell_id != cell_id {
        return Err(StoreRejection::InvalidOperation(
            "cannot split a vertical-merge continuation cell directly".to_owned(),
        ));
    }
    let r0 = placement.row_idx;
    let c0 = placement.col_start;
    let cur_col_span = placement.col_span;
    let cur_row_span = matrix.cell_row_span(r0, c0, cell_id);

    if cur_row_span > 1 && target_rows > cur_row_span && !target_rows.is_multiple_of(cur_row_span) {
        return Err(StoreRejection::InvalidOperation(
            "cannot split vertically merged cell into an incompatible row count".to_owned(),
        ));
    }

    let (new_widths, sub_col_span, col_multipliers) =
        subdivide_grid_for_cell_split(&matrix, c0, cur_col_span, target_cols)?;
    let split_ctx = CellSplitContext {
        c0,
        cur_col_span,
        target_cols,
        sub_col_span,
        new_widths: &new_widths,
        anchor_cell: &placement.elem,
    };

    let builder = WmlBuilder::for_part(&part);
    let mut created = Vec::new();
    let mut doomed = Vec::new();
    let mut next_rows: Vec<Arc<OoxmlElement>> = Vec::with_capacity(matrix.rows.len() + target_rows);

    let insert_sub_rows = if cur_row_span == 1 && target_rows > 1 {
        target_rows - 1
    } else if cur_row_span > 1 && target_rows > cur_row_span {
        target_rows - cur_row_span
    } else {
        0
    };
    if matrix.rows.len() + insert_sub_rows > MAX_TABLE_ROWS {
        return Err(StoreRejection::InvalidArgs(format!(
            "splitting cell would exceed {MAX_TABLE_ROWS} rows"
        )));
    }

    let row_group_size = if target_rows < cur_row_span && cur_row_span % target_rows == 0 {
        cur_row_span / target_rows
    } else {
        1
    };
    if cur_row_span > 1 && target_rows < cur_row_span && cur_row_span % target_rows != 0 {
        return Err(StoreRejection::InvalidOperation(
            "cannot split vertically merged cell into an uneven row divisor".to_owned(),
        ));
    }

    let new_c0 = mapped_col_start(c0, &col_multipliers);
    for (r, row) in matrix.rows.iter().enumerate() {
        let in_target_rows = r >= r0 && r < r0 + cur_row_span;
        let mut next_cells = Vec::new();

        for cell in &row.cells {
            let new_cs = mapped_col_start(cell.col_start, &col_multipliers);
            let new_sp = mapped_col_span(cell.col_start, cell.col_span, &col_multipliers);
            let is_target_cell = in_target_rows
                && cell.col_start >= split_ctx.c0
                && cell.col_start < split_ctx.c0 + split_ctx.cur_col_span;

            if !is_target_cell {
                let needs_vmerge_restart =
                    r == r0 + cur_row_span - 1 && insert_sub_rows > 0 && cell.vmerge.is_none();
                let vm_override = if needs_vmerge_restart {
                    Some(Some(VMergeKind::Restart))
                } else {
                    None
                };
                let new_w = sum_grid_width(split_ctx.new_widths, new_cs, new_sp);
                let span_override =
                    (new_sp != cell.col_span || cell.col_span > 1).then_some(new_sp);
                if span_override.is_some()
                    || vm_override.is_some()
                    || col_multipliers.iter().any(|&m| m > 1)
                {
                    next_cells.push(with_tc_w_and_span(
                        &cell.elem,
                        Some(new_w),
                        Some(new_sp),
                        vm_override,
                        &builder,
                        alloc,
                    ));
                } else {
                    next_cells.push(Arc::clone(&cell.elem));
                }
                continue;
            }

            if r > r0 {
                collect_subtree_ids(&cell.elem, &mut doomed);
            }
            let rel_r = r - r0;
            let vm = if row_group_size > 1 {
                if rel_r % row_group_size == 0 {
                    Some(VMergeKind::Restart)
                } else {
                    Some(VMergeKind::Continue)
                }
            } else {
                None
            };
            for sub_c in 0..split_ctx.target_cols {
                let sc_start = new_c0 + sub_c * split_ctx.sub_col_span;
                let sw = sum_grid_width(split_ctx.new_widths, sc_start, split_ctx.sub_col_span);
                if r == r0 && sub_c == 0 {
                    next_cells.push(with_tc_w_and_span(
                        &cell.elem,
                        Some(sw),
                        Some(split_ctx.sub_col_span),
                        Some(vm),
                        &builder,
                        alloc,
                    ));
                } else {
                    let sub_cell = build_empty_cell(
                        sw,
                        Some(split_ctx.anchor_cell),
                        vm,
                        split_ctx.sub_col_span,
                        &builder,
                        alloc,
                    );
                    collect_subtree_ids(&sub_cell, &mut created);
                    next_cells.push(sub_cell);
                }
            }
        }
        next_rows.push(replace_cells_in_tr(&row.elem, next_cells));

        if insert_sub_rows > 0 && r == r0 + cur_row_span - 1 {
            for _ in 0..insert_sub_rows {
                let mut sub_row_cells = Vec::new();
                for cell in &row.cells {
                    let new_cs = mapped_col_start(cell.col_start, &col_multipliers);
                    let new_sp = mapped_col_span(cell.col_start, cell.col_span, &col_multipliers);
                    let is_target_col = cell.col_start >= split_ctx.c0
                        && cell.col_start < split_ctx.c0 + split_ctx.cur_col_span;
                    if is_target_col {
                        for sub_c in 0..split_ctx.target_cols {
                            let sc_start = new_c0 + sub_c * split_ctx.sub_col_span;
                            let sw = sum_grid_width(
                                split_ctx.new_widths,
                                sc_start,
                                split_ctx.sub_col_span,
                            );
                            let sc = build_empty_cell(
                                sw,
                                Some(split_ctx.anchor_cell),
                                None,
                                split_ctx.sub_col_span,
                                &builder,
                                alloc,
                            );
                            collect_subtree_ids(&sc, &mut created);
                            sub_row_cells.push(sc);
                        }
                    } else {
                        let cw = sum_grid_width(split_ctx.new_widths, new_cs, new_sp);
                        let cc = build_empty_cell(
                            cw,
                            Some(&cell.elem),
                            Some(VMergeKind::Continue),
                            new_sp,
                            &builder,
                            alloc,
                        );
                        collect_subtree_ids(&cc, &mut created);
                        sub_row_cells.push(cc);
                    }
                }
                let tr_id = alloc.alloc();
                created.push(tr_id);
                let sub_tr_children: Vec<OoxmlNode> =
                    sub_row_cells.into_iter().map(OoxmlNode::Element).collect();
                next_rows.push(builder.elem(
                    tr_id,
                    NodeKind::TableRow,
                    "tr",
                    Vec::new(),
                    sub_tr_children,
                ));
            }
        }
    }

    let mut next_tbl_children: Vec<OoxmlNode> = tbl
        .children
        .iter()
        .filter(|c| c.as_element().is_none_or(|e| e.kind != NodeKind::TableRow))
        .cloned()
        .collect();
    next_tbl_children.extend(next_rows.into_iter().map(OoxmlNode::Element));
    let with_rows = tbl.with_children(next_tbl_children);
    let updated_tbl = replace_tbl_grid(&with_rows, &new_widths, &builder, alloc);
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

pub(super) fn apply_set_table_column_widths(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    widths_twips: &[i32],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable(&part, index, table_id, false)?.clone();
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
    let mut next_rows = Vec::with_capacity(matrix.rows.len());
    for row in &matrix.rows {
        let next_cells: Vec<Arc<OoxmlElement>> = row
            .cells
            .iter()
            .map(|cell| {
                let w = sum_grid_width(widths_twips, cell.col_start, cell.col_span);
                with_tc_w_and_span(&cell.elem, Some(w), None, None, &builder, alloc)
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

    let with_rows = tbl.with_children(next_tbl_children);
    let with_grid = replace_tbl_grid(&with_rows, widths_twips, &builder, alloc);
    let total_w = widths_twips
        .iter()
        .fold(0i32, |acc, &w| acc.saturating_add(w));
    let updated_tbl = update_tbl_pr(
        &with_grid,
        |children, alloc| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("tblW")))
                .collect();
            out.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "tblW",
                vec![
                    builder.attr("w", total_w.to_string()),
                    builder.attr("type", "dxa"),
                ],
                Vec::new(),
            )));
            out
        },
        &builder,
        alloc,
    );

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

pub(super) fn apply_set_table_row_height(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    row_id: NodeId,
    height_twips: Option<i32>,
    rule: Option<TableRowHeightRule>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if let Some(h) = height_twips
        && !(0..=MAX_TWIPS_SIGNED).contains(&h)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "row height {h} must be in 0..={MAX_TWIPS_SIGNED}"
        )));
    }
    if height_twips == Some(0)
        && matches!(
            rule,
            Some(TableRowHeightRule::Exact | TableRowHeightRule::AtLeast)
        )
    {
        return Err(StoreRejection::InvalidArgs(
            "Exact or AtLeast row height must be positive".to_owned(),
        ));
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let row = find_element_indexed(&part, index, row_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if row.kind != NodeKind::TableRow {
        return Err(StoreRejection::InvalidOperation(
            "SetTableRowHeight target must be a table row".to_owned(),
        ));
    }
    if subtree_has_revision_markup(&row) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(&part, index, row_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    let builder = WmlBuilder::for_part(&part);
    let updated_row = update_tr_pr(
        &row,
        |children, alloc| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("trHeight")))
                .collect();
            if height_twips.is_some() || rule.is_some() {
                let mut attrs = Vec::new();
                if let Some(h) = height_twips {
                    attrs.push(builder.attr("val", h.to_string()));
                }
                if let Some(r) = rule {
                    attrs.push(builder.attr("hRule", r.as_wml_str()));
                }
                out.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "trHeight",
                    attrs,
                    Vec::new(),
                )));
            }
            out
        },
        &builder,
        alloc,
    );

    let updated_part = replace_element_in_part(&part, index, row_id, updated_row)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![row_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn table_border_input(border: &TableBorderWrite) -> BorderAttrsInput<'_> {
    BorderAttrsInput {
        local_name: border.edge.as_wml_local(),
        val: border.val.as_str(),
        size_eighths_pt: border.size_eighths_pt,
        space_pt: border.space_pt,
        color: border.color.as_deref(),
        theme_color: border.theme_color.as_deref(),
        theme_tint: border.theme_tint.as_deref(),
        theme_shade: border.theme_shade.as_deref(),
        shadow: border.shadow,
        frame: border.frame,
    }
}

pub(crate) fn validate_table_borders(
    borders: &[TableBorderWrite],
    allow_diagonal: bool,
) -> Result<(), StoreRejection> {
    let mut seen = HashSet::with_capacity(borders.len());
    for border in borders {
        if !allow_diagonal && matches!(border.edge, TableBorderEdge::Tl2Br | TableBorderEdge::Tr2Bl)
        {
            return Err(StoreRejection::InvalidArgs(
                "diagonal borders are only valid on table cells, not w:tblBorders".to_owned(),
            ));
        }
        if !seen.insert(border.edge) {
            return Err(StoreRejection::InvalidArgs(format!(
                "duplicate table border edge {:?}",
                border.edge
            )));
        }
        validate_border_attrs(&table_border_input(border))?;
    }
    Ok(())
}

pub(crate) fn build_borders_container(
    container_local: &str,
    borders: &[TableBorderWrite],
    order: &[TableBorderEdge],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut children = Vec::with_capacity(borders.len());
    for &edge in order {
        if let Some(spec) = borders.iter().find(|b| b.edge == edge) {
            children.push(OoxmlNode::Element(build_border_elem(
                &table_border_input(spec),
                builder,
                alloc,
            )));
        }
    }
    builder.generic_wml(alloc.alloc(), container_local, Vec::new(), children)
}

pub(crate) fn validate_table_props_args(args: &TablePropsArgs<'_>) -> Result<(), StoreRejection> {
    if let Some(Some(style)) = args.style_id {
        validate_non_empty_xml("style_id", style)?;
    }
    if let Some(Some(w)) = args.width_twips
        && !(1..=MAX_PAGE_SIZE_TWIPS).contains(&w)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "table width {w} must be in 1..={MAX_PAGE_SIZE_TWIPS}"
        )));
    }
    if let Some(borders) = args.borders {
        validate_table_borders(borders, false)?;
    }
    Ok(())
}

pub(crate) fn mutate_tbl_pr_for_args(
    tbl: &OoxmlElement,
    args: &TablePropsArgs<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    update_tbl_pr(
        tbl,
        |children, alloc| {
            let mut out = children;
            if let Some(style_opt) = args.style_id {
                out.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("tblStyle")));
                if let Some(s) = style_opt {
                    out.push(OoxmlNode::Element(builder.generic_wml(
                        alloc.alloc(),
                        "tblStyle",
                        vec![builder.attr("val", s.as_str())],
                        Vec::new(),
                    )));
                }
            }
            if let Some(align_opt) = args.alignment {
                out.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("jc")));
                if let Some(a) = align_opt {
                    out.push(OoxmlNode::Element(builder.generic_wml(
                        alloc.alloc(),
                        "jc",
                        vec![builder.attr("val", a.as_wml_str())],
                        Vec::new(),
                    )));
                }
            }
            if let Some(width_opt) = args.width_twips {
                out.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("tblW")));
                let (w_str, type_str) = match width_opt {
                    Some(w) => (w.to_string(), "dxa"),
                    None => ("0".to_owned(), "auto"),
                };
                out.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "tblW",
                    vec![builder.attr("w", w_str), builder.attr("type", type_str)],
                    Vec::new(),
                )));
            }
            if let Some(borders) = args.borders {
                out.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("tblBorders")));
                if !borders.is_empty() {
                    out.push(OoxmlNode::Element(build_borders_container(
                        "tblBorders",
                        borders,
                        &TableBorderEdge::TBL_ORDER,
                        builder,
                        alloc,
                    )));
                }
            }
            out
        },
        builder,
        alloc,
    )
}

pub(super) fn apply_set_table_properties(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: TablePropsArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_table_props_args(&args)?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable(&part, index, args.table_id, false)?.clone();
    let matrix = TableMatrix::from_table(&tbl)?;

    if let Some(count) = args.header_row_count
        && count > matrix.rows.len()
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "header_row_count {count} exceeds table row count {}",
            matrix.rows.len()
        )));
    }

    let builder = WmlBuilder::for_part(&part);
    let mut updated_tbl = mutate_tbl_pr_for_args(&tbl, &args, &builder, alloc);

    if let Some(count) = args.header_row_count {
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
                let next_tr = update_tr_pr(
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
                OoxmlNode::Element(next_tr)
            })
            .collect();
        updated_tbl = updated_tbl.with_children(next_children);
    }

    let updated_part = replace_element_in_part(&part, index, args.table_id, updated_tbl)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![args.table_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}
