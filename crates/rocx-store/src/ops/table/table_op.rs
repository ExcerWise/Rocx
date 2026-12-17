use super::{
    AppliedOpSummary, Arc, BTreeSet, ImpactClass, InsertTableArgs, MAX_TABLE_CELLS, MAX_TABLE_COLS,
    MAX_TABLE_ROWS, NodeId, NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage,
    OoxmlPart, PartId, PartIndex, SetTableCellPropsArgs, SetTableColumnPropsArgs, SetTableLookArgs,
    SetTableRowPropsArgs, StoreRejection, TableMatrix, TablePropsArgs, TextTableSeparator,
    TreeDocOp, WmlBuilder, ancestor_sdt_lock, apply_delete_table_column, apply_delete_table_row,
    apply_insert_table, apply_insert_table_column, apply_insert_table_row, apply_merge_table_cells,
    apply_set_table_bidi_visual, apply_set_table_cell_borders, apply_set_table_cell_fill,
    apply_set_table_cell_properties, apply_set_table_cell_vertical_alignment,
    apply_set_table_column_properties, apply_set_table_column_widths,
    apply_set_table_look_and_options, apply_set_table_properties, apply_set_table_row_height,
    apply_set_table_row_properties, apply_sort_table_rows, apply_split_table_cell,
    collect_cell_text, collect_subtree_ids, commit_part_to_package, contains_section_mark,
    default_table_borders, default_tbl_look, find_element_indexed, governing_content_width_twips,
    is_story_root_elem, is_valid_block_container, is_valid_xml_text, project_final_paragraph_text,
    replace_element_in_part, require_table_editable, subtree_has_locked_sdt,
    subtree_has_revision_markup, validate_col_widths,
};

pub(super) fn push_text_segment(
    run_children: &mut Vec<OoxmlNode>,
    buf: &mut String,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    if !buf.is_empty() {
        run_children.push(OoxmlNode::Element(builder.text_elem(alloc, buf)));
        buf.clear();
    }
}

pub(super) fn build_paragraph_from_text(
    text: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    if text.is_empty() {
        return builder.elem(
            alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            Vec::new(),
        );
    }
    let mut run_children = Vec::new();
    let mut buf = String::new();
    for ch in text.chars() {
        match ch {
            '\t' => {
                push_text_segment(&mut run_children, &mut buf, builder, alloc);
                run_children.push(OoxmlNode::Element(builder.elem(
                    alloc.alloc(),
                    NodeKind::Tab,
                    "tab",
                    Vec::new(),
                    Vec::new(),
                )));
            }
            '\n' => {
                push_text_segment(&mut run_children, &mut buf, builder, alloc);
                run_children.push(OoxmlNode::Element(builder.elem(
                    alloc.alloc(),
                    NodeKind::HardBreak,
                    "br",
                    Vec::new(),
                    Vec::new(),
                )));
            }
            '\u{000C}' => {
                push_text_segment(&mut run_children, &mut buf, builder, alloc);
                run_children.push(OoxmlNode::Element(builder.elem(
                    alloc.alloc(),
                    NodeKind::HardBreak,
                    "br",
                    vec![builder.attr("type", "page")],
                    Vec::new(),
                )));
            }
            other if is_valid_xml_text(&other.to_string()) => buf.push(other),
            _ => {}
        }
    }
    push_text_segment(&mut run_children, &mut buf, builder, alloc);
    let p_children = if run_children.is_empty() {
        Vec::new()
    } else {
        let r = builder.elem(alloc.alloc(), NodeKind::Run, "r", Vec::new(), run_children);
        vec![OoxmlNode::Element(r)]
    };
    builder.elem(
        alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        p_children,
    )
}

pub(super) fn build_text_cell(
    width_twips: i32,
    text: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let tc_w = builder.generic_wml(
        alloc.alloc(),
        "tcW",
        vec![
            builder.attr("w", width_twips.to_string()),
            builder.attr("type", "dxa"),
        ],
        Vec::new(),
    );
    let tc_pr = builder.generic_wml(
        alloc.alloc(),
        "tcPr",
        Vec::new(),
        vec![OoxmlNode::Element(tc_w)],
    );
    let para = build_paragraph_from_text(text, builder, alloc);
    builder.elem(
        alloc.alloc(),
        NodeKind::TableCell,
        "tc",
        Vec::new(),
        vec![OoxmlNode::Element(tc_pr), OoxmlNode::Element(para)],
    )
}

pub(super) const fn separator_char(sep: TextTableSeparator) -> Option<char> {
    match sep {
        TextTableSeparator::Tab => Some('\t'),
        TextTableSeparator::Comma => Some(','),
        TextTableSeparator::Other(ch) => Some(ch),
        TextTableSeparator::Paragraph => None,
    }
}

pub(super) fn build_rows_matrix_from_paragraphs(
    para_texts: Vec<String>,
    separator: TextTableSeparator,
    column_count: Option<usize>,
) -> Result<(Vec<Vec<String>>, usize), StoreRejection> {
    if let Some(cols) = column_count
        && (cols == 0 || cols > MAX_TABLE_COLS)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "table cols {cols} must be in 1..={MAX_TABLE_COLS}"
        )));
    }
    let rows_text: Vec<Vec<String>> = match separator_char(separator) {
        None => {
            let cols = column_count.unwrap_or(1);
            para_texts
                .chunks(cols)
                .map(|chunk| {
                    let mut row = chunk.to_vec();
                    row.resize(cols, String::new());
                    row
                })
                .collect()
        }
        Some(delim) => {
            let split_rows: Vec<Vec<String>> = para_texts
                .iter()
                .map(|t| t.split(delim).map(ToOwned::to_owned).collect())
                .collect();
            let max_split = split_rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
            let cols = column_count.unwrap_or(max_split);
            if cols > MAX_TABLE_COLS {
                return Err(StoreRejection::InvalidArgs(format!(
                    "table cols {cols} must be in 1..={MAX_TABLE_COLS}"
                )));
            }
            let sep_str = delim.to_string();
            split_rows
                .into_iter()
                .map(|mut row| {
                    if row.len() > cols {
                        let tail = row.split_off(cols - 1).join(&sep_str);
                        row.push(tail);
                    } else if row.len() < cols {
                        row.resize(cols, String::new());
                    }
                    row
                })
                .collect()
        }
    };
    let cols = rows_text.first().map_or(1, Vec::len);
    let rows = rows_text.len();
    if rows == 0 || rows > MAX_TABLE_ROWS {
        return Err(StoreRejection::InvalidArgs(format!(
            "table rows {rows} must be in 1..={MAX_TABLE_ROWS}"
        )));
    }
    if rows.saturating_mul(cols) > MAX_TABLE_CELLS {
        return Err(StoreRejection::InvalidArgs(format!(
            "table cell count cannot exceed {MAX_TABLE_CELLS}"
        )));
    }
    Ok((rows_text, cols))
}

pub(super) fn validate_contiguous_source_paragraphs(
    part: &OoxmlPart,
    index: &PartIndex,
    paragraph_ids: &[NodeId],
) -> Result<(NodeId, Vec<String>, Vec<NodeId>, usize), StoreRejection> {
    if paragraph_ids.is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "paragraph_ids cannot be empty".to_owned(),
        ));
    }
    let mut seen = BTreeSet::new();
    let mut parent_id: Option<NodeId> = None;
    let mut positions = Vec::with_capacity(paragraph_ids.len());
    let mut para_texts = Vec::with_capacity(paragraph_ids.len());
    let mut deleted = Vec::new();

    for &pid in paragraph_ids {
        if !seen.insert(pid) {
            return Err(StoreRejection::InvalidArgs(
                "paragraph_ids cannot contain duplicates".to_owned(),
            ));
        }
        let elem = find_element_indexed(part, index, pid).ok_or(StoreRejection::NodeNotFound)?;
        if elem.kind != NodeKind::Paragraph {
            return Err(StoreRejection::InvalidOperation(
                "ConvertTextToTable requires paragraph nodes".to_owned(),
            ));
        }
        if subtree_has_revision_markup(elem) {
            return Err(StoreRejection::TrackedChangesUnsupported);
        }
        let lock = ancestor_sdt_lock(part, index, pid);
        if lock.content_locked
            || lock.wrapper_locked
            || lock.data_bound
            || subtree_has_locked_sdt(elem)
        {
            return Err(StoreRejection::ContentControlLocked);
        }
        if contains_section_mark(elem) {
            return Err(StoreRejection::InvalidOperation(
                "cannot convert paragraph containing section mark".to_owned(),
            ));
        }
        let loc = index.location(pid).ok_or(StoreRejection::NodeNotFound)?;
        let pid_parent = loc.parent.ok_or(StoreRejection::InvalidOperation(
            "cannot convert paragraphs outside a container".to_owned(),
        ))?;
        match parent_id {
            Some(expected) if expected != pid_parent => {
                return Err(StoreRejection::InvalidOperation(
                    "paragraphs must belong to the same container".to_owned(),
                ));
            }
            None => parent_id = Some(pid_parent),
            _ => {}
        }
        positions.push(loc.child_index);
        para_texts.push(project_final_paragraph_text(elem));
        collect_subtree_ids(elem, &mut deleted);
    }

    let parent_id = parent_id.ok_or(StoreRejection::InvalidArgs(
        "paragraph_ids cannot be empty".to_owned(),
    ))?;
    let parent =
        find_element_indexed(part, index, parent_id).ok_or(StoreRejection::NodeNotFound)?;
    if !is_valid_block_container(parent) {
        return Err(StoreRejection::InvalidOperation(
            "parent container cannot host tables".to_owned(),
        ));
    }
    if !positions.windows(2).all(|w| w[0] < w[1]) {
        return Err(StoreRejection::InvalidOperation(
            "paragraphs must be contiguous and in document order".to_owned(),
        ));
    }
    let first_idx = positions[0];
    let last_idx = *positions.last().unwrap_or(&first_idx);
    let has_gap = parent.children[first_idx..=last_idx]
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|e| {
            matches!(
                e.kind,
                NodeKind::Paragraph | NodeKind::Table | NodeKind::ContentControl | NodeKind::SubDoc
            ) && !seen.contains(&e.id)
        });
    if has_gap {
        return Err(StoreRejection::InvalidOperation(
            "selected paragraphs must be contiguous".to_owned(),
        ));
    }
    Ok((parent_id, para_texts, deleted, first_idx))
}

pub(super) fn build_converted_table_element(
    rows_text: &[Vec<String>],
    widths: &[i32],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (Arc<OoxmlElement>, Vec<NodeId>) {
    let total_width = widths.iter().fold(0i32, |acc, &w| acc.saturating_add(w));
    let tbl_pr = builder.elem(
        alloc.alloc(),
        NodeKind::TableProperties,
        "tblPr",
        Vec::new(),
        vec![
            OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "tblW",
                vec![
                    builder.attr("w", total_width.to_string()),
                    builder.attr("type", "dxa"),
                ],
                Vec::new(),
            )),
            OoxmlNode::Element(default_table_borders(builder, alloc)),
            OoxmlNode::Element(default_tbl_look(builder, alloc)),
        ],
    );
    let grid_cols = widths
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

    let mut tbl_children = Vec::with_capacity(rows_text.len() + 2);
    tbl_children.push(OoxmlNode::Element(tbl_pr));
    tbl_children.push(OoxmlNode::Element(tbl_grid));

    let mut created = Vec::new();
    for row in rows_text {
        let mut tr_children = Vec::with_capacity(widths.len());
        for (col_idx, &w) in widths.iter().enumerate() {
            let text = row.get(col_idx).map_or("", String::as_str);
            let cell = build_text_cell(w, text, builder, alloc);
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
    (tbl, created)
}

pub(super) fn apply_convert_text_to_table(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_ids: &[NodeId],
    separator: TextTableSeparator,
    column_count: Option<usize>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    separator
        .validate()
        .map_err(|e| StoreRejection::InvalidArgs(e.to_string()))?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let (parent_id, para_texts, deleted_nodes, first_idx) =
        validate_contiguous_source_paragraphs(&part, index, paragraph_ids)?;
    let (rows_text, cols) = build_rows_matrix_from_paragraphs(para_texts, separator, column_count)?;

    let default_total = governing_content_width_twips(&part, index, paragraph_ids[0]);
    let widths = validate_col_widths(None, cols, default_total)?;
    let parent =
        find_element_indexed(&part, index, parent_id).ok_or(StoreRejection::NodeNotFound)?;
    let builder = WmlBuilder::for_part(&part);
    let (tbl, mut created_nodes) =
        build_converted_table_element(&rows_text, &widths, &builder, alloc);

    let pid_set: BTreeSet<NodeId> = paragraph_ids.iter().copied().collect();
    let mut next_children = Vec::with_capacity(parent.children.len());
    let mut inserted = false;
    for (idx, child) in parent.children.iter().enumerate() {
        if child.as_element().is_some_and(|e| pid_set.contains(&e.id)) {
            if !inserted && idx == first_idx {
                next_children.push(OoxmlNode::Element(Arc::clone(&tbl)));
                inserted = true;
            }
            continue;
        }
        next_children.push(child.clone());
    }
    if !inserted {
        next_children.push(OoxmlNode::Element(tbl));
    }

    let last_block_pos = next_children.iter().rposition(|n| {
        n.as_element().is_some_and(|e| {
            matches!(
                e.kind,
                NodeKind::Paragraph | NodeKind::Table | NodeKind::ContentControl | NodeKind::SubDoc
            )
        })
    });
    if (is_story_root_elem(parent) || parent.kind == NodeKind::TableCell)
        && let Some(pos) = last_block_pos
        && next_children[pos]
            .as_element()
            .is_some_and(|e| e.kind == NodeKind::Table)
    {
        let trail_id = alloc.alloc();
        created_nodes.push(trail_id);
        let trail_p = builder.elem(trail_id, NodeKind::Paragraph, "p", Vec::new(), Vec::new());
        next_children.insert(pos + 1, OoxmlNode::Element(trail_p));
    }

    let updated_parent = parent.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![parent_id],
        created_nodes,
        deleted_nodes,
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn apply_convert_table_to_text(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    separator: TextTableSeparator,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    separator
        .validate()
        .map_err(|e| StoreRejection::InvalidArgs(e.to_string()))?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable(&part, index, table_id, true)?.clone();
    if contains_section_mark(&tbl) {
        return Err(StoreRejection::InvalidOperation(
            "cannot convert table containing section mark to text".to_owned(),
        ));
    }
    let loc = index
        .location(table_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let parent_id = loc.parent.ok_or(StoreRejection::InvalidOperation(
        "cannot convert table outside a container".to_owned(),
    ))?;
    let parent =
        find_element_indexed(&part, index, parent_id).ok_or(StoreRejection::NodeNotFound)?;
    if !is_valid_block_container(parent) {
        return Err(StoreRejection::InvalidOperation(
            "table parent cannot host paragraphs".to_owned(),
        ));
    }

    let matrix = TableMatrix::from_table(&tbl)?;
    let builder = WmlBuilder::for_part(&part);
    let mut paragraphs = Vec::new();
    let mut created_nodes = Vec::new();

    match separator_char(separator) {
        None => {
            for row in &matrix.rows {
                for cell in &row.cells {
                    let text = collect_cell_text(&cell.elem);
                    let p = build_paragraph_from_text(&text, &builder, alloc);
                    collect_subtree_ids(&p, &mut created_nodes);
                    paragraphs.push(OoxmlNode::Element(p));
                }
            }
        }
        Some(ch) => {
            let sep_str = ch.to_string();
            for row in &matrix.rows {
                let row_texts: Vec<String> = row
                    .cells
                    .iter()
                    .map(|c| collect_cell_text(&c.elem))
                    .collect();
                let joined = row_texts.join(&sep_str);
                let p = build_paragraph_from_text(&joined, &builder, alloc);
                collect_subtree_ids(&p, &mut created_nodes);
                paragraphs.push(OoxmlNode::Element(p));
            }
        }
    }

    if paragraphs.is_empty() {
        let p = build_paragraph_from_text("", &builder, alloc);
        collect_subtree_ids(&p, &mut created_nodes);
        paragraphs.push(OoxmlNode::Element(p));
    }

    let mut deleted_nodes = Vec::new();
    collect_subtree_ids(&tbl, &mut deleted_nodes);

    let mut next_children = parent.children.to_vec();
    next_children.splice(loc.child_index..=loc.child_index, paragraphs);
    let updated_parent = parent.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![parent_id],
        created_nodes,
        deleted_nodes,
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn apply_table_op(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op: &TreeDocOp,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    match op {
        TreeDocOp::InsertTable {
            anchor_block_id,
            insert_after,
            rows,
            cols,
            column_widths_twips,
            style_id,
        } => apply_insert_table(
            pkg,
            index,
            target_part,
            InsertTableArgs {
                anchor_block_id: *anchor_block_id,
                insert_after: *insert_after,
                rows: *rows,
                cols: *cols,
                column_widths_twips: column_widths_twips.as_deref(),
                style_id: style_id.as_deref(),
            },
            alloc,
        ),
        TreeDocOp::InsertTableRow {
            table_id,
            row_index,
        } => apply_insert_table_row(pkg, index, target_part, *table_id, *row_index, alloc),
        TreeDocOp::DeleteTableRow { row_id } => {
            apply_delete_table_row(pkg, index, target_part, *row_id, alloc)
        }
        TreeDocOp::InsertTableColumn {
            table_id,
            col_index,
            width_twips,
        } => apply_insert_table_column(
            pkg,
            index,
            target_part,
            *table_id,
            *col_index,
            *width_twips,
            alloc,
        ),
        TreeDocOp::DeleteTableColumn {
            table_id,
            col_index,
        } => apply_delete_table_column(pkg, index, target_part, *table_id, *col_index, alloc),
        TreeDocOp::MergeTableCells { table_id, cell_ids } => {
            apply_merge_table_cells(pkg, index, target_part, *table_id, cell_ids, alloc)
        }
        TreeDocOp::SplitTableCell {
            cell_id,
            rows,
            cols,
        } => apply_split_table_cell(pkg, index, target_part, *cell_id, *rows, *cols, alloc),
        TreeDocOp::SetTableColumnWidths {
            table_id,
            widths_twips,
        } => apply_set_table_column_widths(pkg, index, target_part, *table_id, widths_twips, alloc),
        TreeDocOp::SetTableRowHeight {
            row_id,
            height_twips,
            rule,
        } => apply_set_table_row_height(
            pkg,
            index,
            target_part,
            *row_id,
            *height_twips,
            *rule,
            alloc,
        ),
        TreeDocOp::SetTableProperties {
            table_id,
            style_id,
            alignment,
            width_twips,
            borders,
            header_row_count,
        } => apply_set_table_properties(
            pkg,
            index,
            target_part,
            TablePropsArgs {
                table_id: *table_id,
                style_id: style_id.as_ref(),
                alignment: *alignment,
                width_twips: *width_twips,
                borders: borders.as_deref(),
                header_row_count: *header_row_count,
            },
            alloc,
        ),
        TreeDocOp::SetTableCellBorders { cell_ids, borders } => {
            apply_set_table_cell_borders(pkg, index, target_part, cell_ids, borders, alloc)
        }
        TreeDocOp::SetTableCellFill { cell_ids, fill_hex } => apply_set_table_cell_fill(
            pkg,
            index,
            target_part,
            cell_ids,
            fill_hex.as_deref(),
            alloc,
        ),
        TreeDocOp::SetTableCellVerticalAlignment {
            cell_ids,
            alignment,
        } => apply_set_table_cell_vertical_alignment(
            pkg,
            index,
            target_part,
            cell_ids,
            *alignment,
            alloc,
        ),
        TreeDocOp::SetTableLookAndOptions {
            table_id,
            look,
            auto_fit,
            width,
            indent_twips,
            default_cell_margins,
            cell_spacing_twips,
            floating_position,
            caption,
            description,
        } => apply_set_table_look_and_options(
            pkg,
            index,
            target_part,
            SetTableLookArgs {
                table_id: *table_id,
                look: *look,
                auto_fit: *auto_fit,
                width: *width,
                indent_twips: *indent_twips,
                default_cell_margins: *default_cell_margins,
                cell_spacing_twips: *cell_spacing_twips,
                floating_position: floating_position.as_ref(),
                caption: caption.as_ref(),
                description: description.as_ref(),
            },
            alloc,
        ),
        TreeDocOp::SetTableBidiVisual {
            table_id,
            bidi_visual,
        } => apply_set_table_bidi_visual(pkg, index, target_part, *table_id, *bidi_visual, alloc),
        TreeDocOp::SetTableRowProperties {
            row_ids,
            height_twips,
            height_rule,
            cant_split,
            is_header,
            row_alignment,
            cell_h_align,
            cell_v_align,
        } => apply_set_table_row_properties(
            pkg,
            index,
            target_part,
            SetTableRowPropsArgs {
                row_ids,
                height_twips: *height_twips,
                height_rule: *height_rule,
                cant_split: *cant_split,
                is_header: *is_header,
                row_alignment: *row_alignment,
                cell_h_align: *cell_h_align,
                cell_v_align: *cell_v_align,
            },
            alloc,
        ),
        TreeDocOp::SetTableColumnProperties {
            table_id,
            col_index,
            width,
            cell_h_align,
            cell_v_align,
        } => apply_set_table_column_properties(
            pkg,
            index,
            target_part,
            SetTableColumnPropsArgs {
                table_id: *table_id,
                col_index: *col_index,
                width: *width,
                cell_h_align: *cell_h_align,
                cell_v_align: *cell_v_align,
            },
            alloc,
        ),
        TreeDocOp::SetTableCellProperties {
            cell_ids,
            width,
            margins,
            wrap_text,
            v_align,
            h_align,
        } => apply_set_table_cell_properties(
            pkg,
            index,
            target_part,
            SetTableCellPropsArgs {
                cell_ids,
                width: *width,
                margins: *margins,
                wrap_text: *wrap_text,
                v_align: *v_align,
                h_align: *h_align,
            },
            alloc,
        ),
        TreeDocOp::SortTableRows { table_id, spec } => {
            apply_sort_table_rows(pkg, index, target_part, *table_id, spec, alloc)
        }
        TreeDocOp::ConvertTextToTable {
            paragraph_ids,
            separator,
            column_count,
        } => apply_convert_text_to_table(
            pkg,
            index,
            target_part,
            paragraph_ids,
            *separator,
            *column_count,
            alloc,
        ),
        TreeDocOp::ConvertTableToText {
            table_id,
            separator,
        } => apply_convert_table_to_text(pkg, index, target_part, *table_id, *separator, alloc),
        _ => Err(StoreRejection::InvalidOperation(
            "unexpected non-table op in apply_table_op".to_owned(),
        )),
    }
}
