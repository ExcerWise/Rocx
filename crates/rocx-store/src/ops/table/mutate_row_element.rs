use super::{
    AppliedOpSummary, Arc, HashSet, ImpactClass, MAX_TWIPS_SIGNED, NodeId, NodeIdAllocator,
    NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, Ordering, PartId, PartIndex,
    SetTableCellPropsArgs, SetTableColumnPropsArgs, SetTableRowPropsArgs, SortKeyValue,
    StoreRejection, TableCellVerticalAlignment, TableMatrix, TableRowHeightRule,
    TableSortDirection, TableSortSpec, TableSortType, TableWidthUnit, VMergeKind, WmlBuilder,
    ancestor_sdt_lock, build_cell_margins_elem, build_width_elem, collect_cell_text,
    commit_part_to_package, find_element_indexed, replace_cells_in_tr, replace_element_in_part,
    replace_tbl_grid, require_table_editable, row_has_tbl_header, subtree_has_revision_markup,
    update_cell_paragraphs_h_align, update_tc_pr, update_tr_pr, validate_and_mutate_cells,
    validate_margins_spec, validate_table_width, with_tc_v_align,
};

pub(crate) fn validate_row_props_args(
    args: &SetTableRowPropsArgs<'_>,
) -> Result<(), StoreRejection> {
    if args.row_ids.is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "row_ids cannot be empty".to_owned(),
        ));
    }
    if let Some(Some(h)) = args.height_twips
        && !(0..=MAX_TWIPS_SIGNED).contains(&h)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "row height {h} must be in 0..={MAX_TWIPS_SIGNED}"
        )));
    }
    if args.height_twips == Some(Some(0))
        && matches!(
            args.height_rule,
            Some(TableRowHeightRule::Exact | TableRowHeightRule::AtLeast)
        )
    {
        return Err(StoreRejection::InvalidArgs(
            "Exact or AtLeast row height must be positive".to_owned(),
        ));
    }
    Ok(())
}

pub(crate) fn mutate_row_element_props(
    row: &OoxmlElement,
    args: &SetTableRowPropsArgs<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let tr_updated = update_tr_pr(
        row,
        |children, alloc| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| {
                    n.as_element().is_none_or(|e| {
                        let drop_h = (args.height_twips.is_some() || args.height_rule.is_some())
                            && e.is_wml("trHeight");
                        let drop_cs = args.cant_split.is_some() && e.is_wml("cantSplit");
                        let drop_hdr = args.is_header.is_some() && e.is_wml("tblHeader");
                        let drop_jc = args.row_alignment.is_some() && e.is_wml("jc");
                        !(drop_h || drop_cs || drop_hdr || drop_jc)
                    })
                })
                .collect();
            if args.height_twips.is_some() || args.height_rule.is_some() {
                let h_val = args.height_twips.flatten();
                if h_val.is_some()
                    || (args.height_twips != Some(None) && args.height_rule.is_some())
                {
                    let mut attrs = Vec::new();
                    if let Some(h) = h_val {
                        attrs.push(builder.attr("val", h.to_string()));
                    }
                    if let Some(r) = args.height_rule {
                        attrs.push(builder.attr("hRule", r.as_wml_str()));
                    }
                    out.push(OoxmlNode::Element(builder.generic_wml(
                        alloc.alloc(),
                        "trHeight",
                        attrs,
                        Vec::new(),
                    )));
                }
            }
            if args.cant_split == Some(true) {
                out.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "cantSplit",
                    Vec::new(),
                    Vec::new(),
                )));
            }
            if args.is_header == Some(true) {
                out.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "tblHeader",
                    Vec::new(),
                    Vec::new(),
                )));
            }
            if let Some(Some(align)) = args.row_alignment {
                out.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "jc",
                    vec![builder.attr("val", align.as_wml_str())],
                    Vec::new(),
                )));
            }
            out
        },
        builder,
        alloc,
    );

    if args.cell_v_align.is_none() && args.cell_h_align.is_none() {
        return tr_updated;
    }
    let next_cells: Vec<Arc<OoxmlElement>> = tr_updated
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableCell)
        .map(|cell| {
            let mut next = Arc::clone(cell);
            if let Some(v_align) = args.cell_v_align {
                next = update_tc_pr(
                    &next,
                    |children, alloc| with_tc_v_align(children, v_align, builder, alloc),
                    builder,
                    alloc,
                );
            }
            if let Some(h_align) = args.cell_h_align {
                next = update_cell_paragraphs_h_align(&next, h_align, builder, alloc);
            }
            next
        })
        .collect();
    replace_cells_in_tr(&tr_updated, next_cells)
}

pub(super) fn apply_set_table_row_properties(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: SetTableRowPropsArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_row_props_args(&args)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    let mut unique_ids = Vec::with_capacity(args.row_ids.len());
    let mut seen = HashSet::with_capacity(args.row_ids.len());
    for &rid in args.row_ids {
        if seen.insert(rid) {
            let row =
                find_element_indexed(&part, index, rid).ok_or(StoreRejection::NodeNotFound)?;
            if row.kind != NodeKind::TableRow {
                return Err(StoreRejection::InvalidOperation(
                    "SetTableRowProperties target must be a table row".to_owned(),
                ));
            }
            if subtree_has_revision_markup(row) {
                return Err(StoreRejection::TrackedChangesUnsupported);
            }
            let lock = ancestor_sdt_lock(&part, index, rid);
            if lock.content_locked || lock.data_bound {
                return Err(StoreRejection::ContentControlLocked);
            }
            unique_ids.push(rid);
        }
    }

    let builder = WmlBuilder::for_part(&part);
    let mut updated_part = part;
    let mut working_index = index.clone();
    for &rid in &unique_ids {
        let row = find_element_indexed(&updated_part, &working_index, rid)
            .ok_or(StoreRejection::NodeNotFound)?
            .clone();
        let next_row = mutate_row_element_props(&row, &args, &builder, alloc);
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

pub(super) fn mutate_column_cell(
    cell: &OoxmlElement,
    col_span: usize,
    args: &SetTableColumnPropsArgs,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut next = Arc::new(cell.clone());
    if let Some((w, unit)) = args.width {
        let scaled = if unit == TableWidthUnit::Auto {
            0
        } else {
            w.saturating_mul(col_span as i32)
        };
        next = update_tc_pr(
            &next,
            |children, alloc| {
                let mut out: Vec<OoxmlNode> = children
                    .into_iter()
                    .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("tcW")))
                    .collect();
                out.push(OoxmlNode::Element(build_width_elem(
                    "tcW", scaled, unit, builder, alloc,
                )));
                out
            },
            builder,
            alloc,
        );
    }
    if let Some(v_align) = args.cell_v_align {
        next = update_tc_pr(
            &next,
            |children, alloc| with_tc_v_align(children, v_align, builder, alloc),
            builder,
            alloc,
        );
    }
    if let Some(h_align) = args.cell_h_align {
        next = update_cell_paragraphs_h_align(&next, h_align, builder, alloc);
    }
    next
}

pub(super) fn apply_set_table_column_properties(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: SetTableColumnPropsArgs,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if let Some((w, unit)) = args.width {
        validate_table_width(w, unit)?;
        if unit == TableWidthUnit::Dxa && w <= 0 {
            return Err(StoreRejection::InvalidArgs(
                "dxa column width must be positive".to_owned(),
            ));
        }
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable(&part, index, args.table_id, false)?.clone();
    let matrix = TableMatrix::from_table(&tbl)?;
    if args.col_index >= matrix.num_cols {
        return Err(StoreRejection::InvalidArgs(format!(
            "col_index {} out of bounds ({})",
            args.col_index, matrix.num_cols
        )));
    }
    let builder = WmlBuilder::for_part(&part);

    let mut next_rows = Vec::with_capacity(matrix.rows.len());
    for row in &matrix.rows {
        let next_cells: Vec<Arc<OoxmlElement>> = row
            .cells
            .iter()
            .map(|cell| {
                let covers_col = cell.col_start <= args.col_index
                    && args.col_index < cell.col_start + cell.col_span;
                if covers_col {
                    mutate_column_cell(&cell.elem, cell.col_span, &args, &builder, alloc)
                } else {
                    Arc::clone(&cell.elem)
                }
            })
            .collect();
        next_rows.push(replace_cells_in_tr(&row.elem, next_cells));
    }

    let mut row_iter = next_rows.into_iter();
    let mut next_children = Vec::with_capacity(tbl.children.len());
    for child in &tbl.children {
        if child
            .as_element()
            .is_some_and(|e| e.kind == NodeKind::TableRow)
        {
            if let Some(r_elem) = row_iter.next() {
                next_children.push(OoxmlNode::Element(r_elem));
            }
        } else {
            next_children.push(child.clone());
        }
    }
    let mut updated_tbl = tbl.with_children(next_children);
    if let Some((w, TableWidthUnit::Dxa)) = args.width {
        let mut widths = matrix.grid_widths;
        if widths.len() > args.col_index {
            widths[args.col_index] = w;
            updated_tbl = replace_tbl_grid(&updated_tbl, &widths, &builder, alloc);
        }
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

pub(crate) fn validate_cell_props_args(
    args: &SetTableCellPropsArgs<'_>,
) -> Result<(), StoreRejection> {
    if let Some((w, unit)) = args.width {
        validate_table_width(w, unit)?;
    }
    if let Some(Some(m)) = args.margins {
        validate_margins_spec(&m)?;
    }
    Ok(())
}

pub(crate) fn mutate_single_cell_props(
    cell: &OoxmlElement,
    args: &SetTableCellPropsArgs<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut next = update_tc_pr(
        cell,
        |children, alloc| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| {
                    n.as_element().is_none_or(|e| {
                        let drop_w = args.width.is_some() && e.is_wml("tcW");
                        let drop_m = args.margins.is_some() && e.is_wml("tcMar");
                        let drop_nw = args.wrap_text.is_some() && e.is_wml("noWrap");
                        !(drop_w || drop_m || drop_nw)
                    })
                })
                .collect();
            if let Some((w, unit)) = args.width {
                out.push(OoxmlNode::Element(build_width_elem(
                    "tcW", w, unit, builder, alloc,
                )));
            }
            if let Some(Some(m)) = args.margins {
                out.push(OoxmlNode::Element(build_cell_margins_elem(
                    "tcMar", &m, builder, alloc,
                )));
            }
            if args.wrap_text == Some(false) {
                out.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "noWrap",
                    Vec::new(),
                    Vec::new(),
                )));
            }
            if let Some(v_align) = args.v_align {
                out = with_tc_v_align(out, v_align, builder, alloc);
            }
            out
        },
        builder,
        alloc,
    );
    if let Some(h_align) = args.h_align {
        next = update_cell_paragraphs_h_align(&next, h_align, builder, alloc);
    }
    next
}

pub(super) fn apply_set_table_cell_properties(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: SetTableCellPropsArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_cell_props_args(&args)?;
    validate_and_mutate_cells(
        pkg,
        index,
        target_part,
        args.cell_ids,
        alloc,
        |cell, builder, alloc| mutate_single_cell_props(cell, &args, builder, alloc),
    )
}

pub(super) fn apply_set_table_cell_vertical_alignment(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    cell_ids: &[NodeId],
    alignment: Option<TableCellVerticalAlignment>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_and_mutate_cells(
        pkg,
        index,
        target_part,
        cell_ids,
        alloc,
        |cell, builder, alloc| {
            update_tc_pr(
                cell,
                |children, alloc| with_tc_v_align(children, alignment, builder, alloc),
                builder,
                alloc,
            )
        },
    )
}

pub(super) fn row_participates_in_vmerge(matrix: &TableMatrix, row_idx: usize) -> bool {
    let row = &matrix.rows[row_idx];
    if row
        .cells
        .iter()
        .any(|c| c.vmerge == Some(VMergeKind::Continue))
    {
        return true;
    }
    if matrix.slots[row_idx]
        .iter()
        .flatten()
        .any(|slot| slot.anchor_row != row_idx)
    {
        return true;
    }
    let Some(next_slots) = matrix.slots.get(row_idx + 1) else {
        return false;
    };
    row.cells.iter().any(|c| {
        c.vmerge == Some(VMergeKind::Restart)
            && next_slots
                .iter()
                .flatten()
                .any(|slot| slot.anchor_cell_id == c.elem.id)
    })
}

pub(super) fn data_rows_have_active_vmerge(matrix: &TableMatrix, header_count: usize) -> bool {
    (header_count..matrix.rows.len()).any(|r| row_participates_in_vmerge(matrix, r))
}

pub(super) fn parse_sort_number(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (negative, body) =
        if let Some(inner) = trimmed.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
            (true, inner.trim())
        } else {
            (false, trimmed)
        };
    let cleaned: String = body
        .chars()
        .filter(|&ch| !matches!(ch, ',' | '$' | '%' | ' '))
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    let parsed = cleaned.parse::<f64>().ok()?;
    if !parsed.is_finite() {
        return None;
    }
    let signed = if negative { -parsed } else { parsed };
    Some(if signed == 0.0 { 0.0 } else { signed })
}

pub(super) fn is_leap_year(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

pub(super) fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

pub(super) fn validate_ymd(year: i32, month: u8, day: u8) -> Option<(i32, u8, u8)> {
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    let max_day = days_in_month(year, month);
    if day == 0 || day > max_day {
        return None;
    }
    Some((year, month, day))
}

pub(super) fn parse_date_triple(token: &str, sep: char) -> Option<(&str, &str, &str)> {
    let mut parts = token.split(sep);
    let a = parts.next()?;
    let b = parts.next()?;
    let c = parts.next()?;
    if parts.next().is_some() || a.is_empty() || b.is_empty() || c.is_empty() {
        return None;
    }
    Some((a, b, c))
}

pub(super) fn parse_ascii_digits_bounded(s: &str, min_len: usize, max_len: usize) -> Option<i32> {
    if !(min_len..=max_len).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<i32>().ok()
}

pub(super) fn parse_sort_date(raw: &str) -> Option<(i32, u8, u8)> {
    let token = raw.split_whitespace().next()?;
    let (y_s, m_s, d_s) = if let Some((y, m, d)) = parse_date_triple(token, '-') {
        (y, m, d)
    } else if let Some((m, d, y)) = parse_date_triple(token, '/') {
        (y, m, d)
    } else if let Some((d, m, y)) = parse_date_triple(token, '.') {
        (y, m, d)
    } else {
        return None;
    };
    let y = parse_ascii_digits_bounded(y_s, 4, 4)?;
    let m = u8::try_from(parse_ascii_digits_bounded(m_s, 1, 2)?).ok()?;
    let d = u8::try_from(parse_ascii_digits_bounded(d_s, 1, 2)?).ok()?;
    validate_ymd(y, m, d)
}

pub(super) fn build_sort_key_value(raw: String, sort_type: TableSortType) -> SortKeyValue {
    let folded = raw.to_lowercase();
    match sort_type {
        TableSortType::Text => SortKeyValue::Text { raw, folded },
        TableSortType::Number => {
            let parsed = parse_sort_number(&raw);
            SortKeyValue::Number {
                parsed,
                raw,
                folded,
            }
        }
        TableSortType::Date => {
            let parsed = parse_sort_date(&raw);
            SortKeyValue::Date {
                parsed,
                raw,
                folded,
            }
        }
    }
}

pub(super) fn compare_text_values(
    a_raw: &str,
    a_folded: &str,
    b_raw: &str,
    b_folded: &str,
    case_sensitive: bool,
) -> Ordering {
    if case_sensitive {
        a_raw.cmp(b_raw)
    } else {
        a_folded.cmp(b_folded)
    }
}

pub(super) fn apply_direction(ord: Ordering, direction: TableSortDirection) -> Ordering {
    match direction {
        TableSortDirection::Ascending => ord,
        TableSortDirection::Descending => ord.reverse(),
    }
}

pub(super) fn compare_single_key(
    a: &SortKeyValue,
    b: &SortKeyValue,
    direction: TableSortDirection,
    case_sensitive: bool,
) -> Ordering {
    match (a, b) {
        (
            SortKeyValue::Text {
                raw: ar,
                folded: af,
            },
            SortKeyValue::Text {
                raw: br,
                folded: bf,
            },
        ) => apply_direction(
            compare_text_values(ar, af, br, bf, case_sensitive),
            direction,
        ),
        (
            SortKeyValue::Number {
                parsed: ap,
                raw: ar,
                folded: af,
            },
            SortKeyValue::Number {
                parsed: bp,
                raw: br,
                folded: bf,
            },
        ) => match (ap, bp) {
            (Some(av), Some(bv)) => apply_direction(av.total_cmp(bv), direction),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => apply_direction(
                compare_text_values(ar, af, br, bf, case_sensitive),
                direction,
            ),
        },
        (
            SortKeyValue::Date {
                parsed: ap,
                raw: ar,
                folded: af,
            },
            SortKeyValue::Date {
                parsed: bp,
                raw: br,
                folded: bf,
            },
        ) => match (ap, bp) {
            (Some(ad), Some(bd)) => apply_direction(ad.cmp(bd), direction),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => apply_direction(
                compare_text_values(ar, af, br, bf, case_sensitive),
                direction,
            ),
        },
        _ => Ordering::Equal,
    }
}

pub(super) fn compare_row_keys(
    a_keys: &[SortKeyValue],
    b_keys: &[SortKeyValue],
    spec: &TableSortSpec,
) -> Ordering {
    for (idx, key) in spec.keys.iter().enumerate() {
        let ord = compare_single_key(
            &a_keys[idx],
            &b_keys[idx],
            key.direction,
            spec.case_sensitive,
        );
        if ord != Ordering::Equal {
            return ord;
        }
    }
    Ordering::Equal
}

pub(super) fn row_cell_text_at_col(matrix: &TableMatrix, row_idx: usize, col_idx: usize) -> String {
    let Some(slot) = matrix
        .slots
        .get(row_idx)
        .and_then(|r| r.get(col_idx))
        .copied()
        .flatten()
    else {
        return String::new();
    };
    collect_cell_text(&matrix.rows[row_idx].cells[slot.physical_idx].elem)
}

pub(super) fn apply_sort_table_rows(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    spec: &TableSortSpec,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let _ = alloc;
    spec.validate()?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable(&part, index, table_id, false)?.clone();
    let matrix = TableMatrix::from_table(&tbl)?;

    for key in &spec.keys {
        if key.column_index >= matrix.num_cols {
            return Err(StoreRejection::InvalidArgs(format!(
                "sort column_index {} out of bounds for table with {} columns",
                key.column_index, matrix.num_cols
            )));
        }
    }

    let leading_tbl_headers = matrix
        .rows
        .iter()
        .take_while(|r| row_has_tbl_header(&r.elem))
        .count();
    let header_count = if leading_tbl_headers > 0 {
        leading_tbl_headers
    } else if spec.has_header_row {
        1
    } else {
        0
    }
    .min(matrix.rows.len());

    if data_rows_have_active_vmerge(&matrix, header_count) {
        return Err(StoreRejection::InvalidOperation(
            "cannot sort table containing active vertical cell merges in sortable rows".to_owned(),
        ));
    }

    let data_len = matrix.rows.len().saturating_sub(header_count);
    if data_len <= 1 {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::FlowStructural,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }

    let row_keys: Vec<Vec<SortKeyValue>> = (header_count..matrix.rows.len())
        .map(|r| {
            spec.keys
                .iter()
                .map(|k| {
                    build_sort_key_value(
                        row_cell_text_at_col(&matrix, r, k.column_index),
                        k.sort_type,
                    )
                })
                .collect()
        })
        .collect();

    let mut data_order: Vec<usize> = (header_count..matrix.rows.len()).collect();
    data_order.sort_by(|&a, &b| {
        compare_row_keys(
            &row_keys[a - header_count],
            &row_keys[b - header_count],
            spec,
        )
    });

    let mut next_children = tbl.children.to_vec();
    for (slot_pos, src_row_idx) in (0..header_count).chain(data_order).enumerate() {
        let child_idx = matrix.rows[slot_pos].child_index;
        next_children[child_idx] = OoxmlNode::Element(Arc::clone(&matrix.rows[src_row_idx].elem));
    }
    let updated_tbl = tbl.with_children(next_children);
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
