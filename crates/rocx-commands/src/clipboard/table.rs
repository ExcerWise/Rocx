use super::{
    ClipCell, ClipTable, CommandError, GridLayout, MAX_PAGE_SIZE_TWIPS, MAX_TABLE_COLS,
    MAX_TABLE_ROWS, NodeId, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlProperty,
    PasteMode, StoreRejection, StoryScope, TablePlacement, TransactionOptions, TreeDocOp,
    TreePackageStore, find_element_in_part, insert_clip_paragraph, project_final_paragraph_text,
    split_para_at_cursor, story_part, story_part_id,
};

pub(super) fn insert_clip_table(
    store: &mut TreePackageStore,
    story: &StoryScope,
    cursor: (NodeId, usize),
    tbl: &ClipTable,
    dest_rpr: &[OoxmlProperty],
    mode: PasteMode,
    need_trailing_para: bool,
) -> Result<(NodeId, usize), CommandError> {
    if tbl.rows.is_empty() {
        return Ok(cursor);
    }
    let grid = compute_html_grid_layout(tbl);
    let cols = grid.cols.clamp(1, MAX_TABLE_COLS);
    let rows = grid.rows.clamp(1, MAX_TABLE_ROWS);
    let widths = (tbl.column_widths_twips.len() == cols
        && tbl
            .column_widths_twips
            .iter()
            .all(|&w| (1..=MAX_PAGE_SIZE_TWIPS).contains(&w)))
    .then(|| tbl.column_widths_twips.clone());

    let trailing_para = split_trailing_if_needed(store, story, cursor, need_trailing_para)?;

    let change = store.transact_story(
        story.clone(),
        [TreeDocOp::InsertTable {
            anchor_block_id: cursor.0,
            insert_after: true,
            rows,
            cols,
            column_widths_twips: widths,
            style_id: None,
        }],
        TransactionOptions::with_history(false),
    )?;

    let tbl_id = find_created_table_id(store.package(), story, &change.created_nodes)?;
    let cell_grid = collect_table_cell_grid(store.package(), story, tbl_id)?;
    populate_table_grid(store, story, tbl_id, &cell_grid, &grid, dest_rpr, mode)?;

    if let Some(next_pid) = trailing_para {
        Ok((next_pid, 0))
    } else {
        Ok(resolve_post_table_cursor(
            store.package(),
            story,
            tbl_id,
            &cell_grid,
            &grid,
            cursor,
        ))
    }
}

pub(super) fn resolve_post_table_cursor(
    pkg: &OoxmlPackage,
    story: &StoryScope,
    tbl_id: NodeId,
    cell_grid: &[Vec<(NodeId, NodeId)>],
    layout: &GridLayout,
    fallback: (NodeId, usize),
) -> (NodeId, usize) {
    let Some(part) = story_part(pkg, story) else {
        return fallback;
    };
    let Some(tbl) = find_element_in_part(part, tbl_id) else {
        return fallback;
    };
    let target_row = layout.rows.saturating_sub(1);
    let target_col = layout.cols.saturating_sub(1);
    let anchor_cell_id = layout
        .placements
        .iter()
        .find(|p| {
            target_row >= p.row
                && target_row < p.row + p.cell.rowspan
                && target_col >= p.col
                && target_col < p.col + p.cell.colspan
        })
        .or_else(|| {
            layout
                .placements
                .iter()
                .filter(|p| target_row >= p.row && target_row < p.row + p.cell.rowspan)
                .max_by_key(|p| p.col + p.cell.colspan)
        })
        .and_then(|p| cell_grid.get(p.row).and_then(|r| r.get(p.col)))
        .map(|&(cid, _)| cid);

    let target_cell = anchor_cell_id
        .and_then(|cid| find_cell_in_table(tbl, cid))
        .or_else(|| find_last_non_continue_cell_in_table(tbl));
    if let Some(tc) = target_cell
        && let Some(p) = tc
            .children
            .iter()
            .rev()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::Paragraph)
    {
        let len16 = project_final_paragraph_text(p).encode_utf16().count();
        return (p.id, len16);
    }
    fallback
}

pub(super) fn find_cell_in_table(tbl: &OoxmlElement, cell_id: NodeId) -> Option<&OoxmlElement> {
    for tr in tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow)
    {
        for tc in tr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::TableCell)
        {
            if tc.id == cell_id {
                return Some(tc);
            }
        }
    }
    None
}

pub(super) fn is_vmerge_continue_cell(tc: &OoxmlElement) -> bool {
    tc.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tcPr"))
        .and_then(|pr| {
            pr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("vMerge"))
        })
        .is_some_and(|vm| vm.wml_attr("val") != Some("restart"))
}

pub(super) fn find_last_non_continue_cell_in_table(tbl: &OoxmlElement) -> Option<&OoxmlElement> {
    for tr in tbl
        .children
        .iter()
        .rev()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow)
    {
        for tc in tr
            .children
            .iter()
            .rev()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::TableCell)
        {
            if !is_vmerge_continue_cell(tc) {
                return Some(tc);
            }
        }
    }
    None
}

pub(super) fn compute_html_grid_layout(tbl: &ClipTable) -> GridLayout {
    let mut occupied: Vec<Vec<bool>> = Vec::new();
    let mut max_cols = 1usize;
    let mut placements = Vec::new();

    for (r_idx, src_row) in tbl.rows.iter().enumerate() {
        if r_idx >= MAX_TABLE_ROWS {
            break;
        }
        if occupied.len() <= r_idx {
            occupied.resize(r_idx + 1, Vec::new());
        }
        let mut c_cursor = 0usize;
        for src_cell in src_row {
            while c_cursor < occupied[r_idx].len() && occupied[r_idx][c_cursor] {
                c_cursor += 1;
            }
            if c_cursor >= MAX_TABLE_COLS {
                break;
            }
            let cspan = src_cell
                .colspan
                .min(MAX_TABLE_COLS.saturating_sub(c_cursor))
                .max(1);
            let rspan = src_cell
                .rowspan
                .min(MAX_TABLE_ROWS.saturating_sub(r_idx))
                .max(1);
            if occupied.len() < r_idx + rspan {
                occupied.resize(r_idx + rspan, Vec::new());
            }
            for row_occ in &mut occupied[r_idx..r_idx + rspan] {
                if row_occ.len() < c_cursor + cspan {
                    row_occ.resize(c_cursor + cspan, false);
                }
                for slot in &mut row_occ[c_cursor..c_cursor + cspan] {
                    *slot = true;
                }
            }
            max_cols = max_cols.max(c_cursor + cspan);
            placements.push(TablePlacement {
                row: r_idx,
                col: c_cursor,
                cell: ClipCell {
                    colspan: cspan,
                    rowspan: rspan,
                    fill_hex: src_cell.fill_hex.clone(),
                    v_align: src_cell.v_align,
                    paragraphs: src_cell.paragraphs.clone(),
                },
            });
            c_cursor += cspan;
        }
    }

    GridLayout {
        rows: occupied.len().max(tbl.rows.len()).min(MAX_TABLE_ROWS),
        cols: max_cols.clamp(1, MAX_TABLE_COLS),
        placements,
    }
}

pub(super) fn split_trailing_if_needed(
    store: &mut TreePackageStore,
    story: &StoryScope,
    cursor: (NodeId, usize),
    need_trailing_para: bool,
) -> Result<Option<NodeId>, CommandError> {
    let part = story_part(store.package(), story)
        .ok_or_else(|| CommandError::BadRequest("missing story part".to_owned()))?;
    let cur_len = find_element_in_part(part, cursor.0).map_or(0, |p| {
        project_final_paragraph_text(p).encode_utf16().count()
    });
    let part_id = story_part_id(store.package(), story)
        .ok_or_else(|| CommandError::BadRequest("missing story part".to_owned()))?;
    if cursor.1 < cur_len || need_trailing_para {
        let (next_pid, _) = split_para_at_cursor(store, story, &part_id, cursor, None)?;
        return Ok(Some(next_pid));
    }
    Ok(None)
}

pub(super) fn find_created_table_id(
    pkg: &OoxmlPackage,
    story: &StoryScope,
    created: &[NodeId],
) -> Result<NodeId, CommandError> {
    let part = story_part(pkg, story)
        .ok_or_else(|| CommandError::BadRequest("missing story part".to_owned()))?;
    created
        .iter()
        .copied()
        .find(|&id| find_element_in_part(part, id).is_some_and(|e| e.kind == NodeKind::Table))
        .ok_or_else(|| CommandError::InternalError("inserted table id not found".to_owned()))
}

pub(super) fn collect_table_cell_grid(
    pkg: &OoxmlPackage,
    story: &StoryScope,
    tbl_id: NodeId,
) -> Result<Vec<Vec<(NodeId, NodeId)>>, CommandError> {
    let part = story_part(pkg, story)
        .ok_or_else(|| CommandError::BadRequest("missing story part".to_owned()))?;
    let tbl = find_element_in_part(part, tbl_id)
        .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?;
    let mut rows = Vec::new();
    for tr_node in &tbl.children {
        let Some(tr) = tr_node
            .as_element()
            .filter(|e| e.kind == NodeKind::TableRow)
        else {
            continue;
        };
        let mut row = Vec::new();
        for tc_node in &tr.children {
            let Some(tc) = tc_node
                .as_element()
                .filter(|e| e.kind == NodeKind::TableCell)
            else {
                continue;
            };
            let first_p = tc
                .children
                .iter()
                .find_map(|c| c.as_element().filter(|e| e.kind == NodeKind::Paragraph))
                .map(|p| p.id)
                .ok_or_else(|| {
                    CommandError::InternalError("table cell missing paragraph".to_owned())
                })?;
            row.push((tc.id, first_p));
        }
        rows.push(row);
    }
    Ok(rows)
}

pub(super) fn populate_table_grid(
    store: &mut TreePackageStore,
    story: &StoryScope,
    tbl_id: NodeId,
    cell_grid: &[Vec<(NodeId, NodeId)>],
    layout: &GridLayout,
    dest_rpr: &[OoxmlProperty],
    mode: PasteMode,
) -> Result<(), CommandError> {
    let part_id = story_part_id(store.package(), story)
        .ok_or_else(|| CommandError::BadRequest("missing story part".to_owned()))?;
    for p_info in &layout.placements {
        let Some(&(cell_id, first_pid)) = cell_grid.get(p_info.row).and_then(|r| r.get(p_info.col))
        else {
            continue;
        };
        let mut cell_cursor = (first_pid, 0usize);
        for (idx, cp) in p_info.cell.paragraphs.iter().enumerate() {
            if idx > 0 {
                cell_cursor = split_para_at_cursor(store, story, &part_id, cell_cursor, None)?;
            }
            let _ = insert_clip_paragraph(
                store,
                story,
                &mut cell_cursor,
                cp,
                dest_rpr,
                (mode, idx > 0),
                None,
            )?;
        }

        let mut cell_ops = Vec::new();
        if let Some(fill) = &p_info.cell.fill_hex {
            cell_ops.push(TreeDocOp::SetTableCellFill {
                cell_ids: vec![cell_id],
                fill_hex: Some(fill.clone()),
            });
        }
        if let Some(va) = p_info.cell.v_align {
            cell_ops.push(TreeDocOp::SetTableCellVerticalAlignment {
                cell_ids: vec![cell_id],
                alignment: Some(va),
            });
        }
        if !cell_ops.is_empty() {
            store.transact_story(
                story.clone(),
                cell_ops,
                TransactionOptions::with_history(false),
            )?;
        }
    }

    for p_info in &layout.placements {
        if p_info.cell.colspan <= 1 && p_info.cell.rowspan <= 1 {
            continue;
        }
        let mut merge_ids = Vec::new();
        for rr in p_info.row..p_info.row + p_info.cell.rowspan {
            for cc in p_info.col..p_info.col + p_info.cell.colspan {
                if let Some(&(cid, _)) = cell_grid.get(rr).and_then(|r| r.get(cc)) {
                    merge_ids.push(cid);
                }
            }
        }
        if merge_ids.len() > 1 {
            store.transact_story(
                story.clone(),
                [TreeDocOp::MergeTableCells {
                    table_id: tbl_id,
                    cell_ids: merge_ids,
                }],
                TransactionOptions::with_history(false),
            )?;
        }
    }
    Ok(())
}
