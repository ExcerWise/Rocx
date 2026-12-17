use super::{
    BTreeMap, BlockBox, CaretPosition, CommandError, CommandId, CommandRequest, DocumentLayout,
    DocumentProtectionEdit, DocumentSelection, DocumentViewMode, EditorSession,
    MAX_NESTED_TABLE_DEPTH, MAX_TABLE_ROW_HEIGHT_PT, MIN_TABLE_COL_WIDTH_PT,
    MIN_TABLE_ROW_HEIGHT_PT, NodeId, NodeKind, OoxmlElement, PageLayout, PartId, PartIndex,
    REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES, StoryScope, TABLE_HANDLE_HIT_TOLERANCE_PX,
    TABLE_HOVER_MARGIN_PX, TABLE_INSERTER_SIZE_PX, TableBox, TableHandleKind, TableInserterPill,
    TableOverlayHandles, TableResizePreview, find_element_in_part, hit_test_single_table,
    is_canvas_read_only, is_paragraph_forms_protected, json, nearest_edge_inserter,
    part_id_to_story_scope, point_in_rect, read_document_protection, read_tracking_settings,
    snap_pt_to_grid,
};

/// Returns `true` when global viewer/protection/track-changes state suppresses all table canvas handles.
#[must_use]
pub fn is_table_handles_suppressed(session: &EditorSession) -> bool {
    if is_canvas_read_only(session) || session.view_mode() == DocumentViewMode::Outline {
        return true;
    }
    let prot = read_document_protection(session.package());
    if prot.enforced
        && matches!(
            prot.edit,
            DocumentProtectionEdit::ReadOnly | DocumentProtectionEdit::Comments
        )
    {
        return true;
    }
    let tracking = read_tracking_settings(session.package());
    if tracking.track_revisions || tracking.restricted_to_tracked_changes {
        return true;
    }
    for cmd_name in [
        "table.columnWidths",
        "table.rowHeight",
        "table.insertRow",
        "table.insertColumn",
    ] {
        if let Ok(cmd_id) = CommandId::new(cmd_name) {
            let st = session.can_execute(&cmd_id);
            if !st.enabled
                && matches!(
                    st.reason_key,
                    Some("disabledReason.trackedOnly" | "disabledReason.notWired")
                )
            {
                return true;
            }
        }
    }
    false
}

/// Extracts handles for all visible pages in a viewport, preserving page order.
#[must_use]
pub fn extract_visible_table_handles(
    session: &EditorSession,
    layout: &DocumentLayout,
    visible_pages: &[usize],
    band_by_page: &BTreeMap<usize, (f64, f64)>,
    zoom: f64,
    suppressed_drawing_rect: Option<(usize, kurbo::Rect)>,
) -> Vec<TableOverlayHandles> {
    if is_table_handles_suppressed(session) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for &page_index in visible_pages {
        let Some(page) = layout.pages.get(page_index) else {
            continue;
        };
        let band = band_by_page
            .get(&page_index)
            .copied()
            .unwrap_or((0.0, page.height_pt));
        out.extend(TableOverlayHandles::from_session_page(
            session,
            layout,
            page_index,
            band,
            zoom,
            suppressed_drawing_rect,
        ));
    }
    out
}

/// Resolves the innermost `TableBox` node ID enclosing `target_para` in `layout`, if any.
#[must_use]
pub fn active_table_id_in_layout(layout: &DocumentLayout, target_para: NodeId) -> Option<NodeId> {
    if !layout.has_tables() {
        return None;
    }
    for &page_idx in layout.page_indices_for_paragraph(target_para) {
        let Some(page) = layout.pages.get(page_idx) else {
            continue;
        };
        for col in page.columns.iter() {
            if let Some(id) = find_innermost_table_id_in_blocks(&col.blocks, target_para, 0) {
                return Some(id);
            }
        }
        for hf in page.headers.iter().chain(page.footers.iter()) {
            if let Some(id) = find_innermost_table_id_in_blocks(&hf.blocks, target_para, 0) {
                return Some(id);
            }
        }
        if let Some(id) = find_innermost_table_id_in_blocks(&page.footnotes, target_para, 0)
            .or_else(|| find_innermost_table_id_in_blocks(&page.endnotes, target_para, 0))
        {
            return Some(id);
        }
    }
    None
}

pub(super) fn find_innermost_table_id_in_blocks(
    blocks: &[BlockBox],
    target_para: NodeId,
    depth: usize,
) -> Option<NodeId> {
    if depth >= MAX_NESTED_TABLE_DEPTH {
        return None;
    }
    for blk in blocks {
        if let BlockBox::Table(tbl) = blk {
            for row in tbl.rows.iter() {
                for cell in row.cells.iter() {
                    if let Some(deeper) =
                        find_innermost_table_id_in_blocks(&cell.blocks, target_para, depth + 1)
                    {
                        return Some(deeper);
                    }
                    if cell_contains_para(&cell.blocks, target_para, depth + 1) {
                        return Some(tbl.node_id);
                    }
                }
            }
        }
    }
    None
}

pub(super) fn cell_contains_para(blocks: &[BlockBox], target_para: NodeId, depth: usize) -> bool {
    if depth >= MAX_NESTED_TABLE_DEPTH {
        return false;
    }
    blocks.iter().any(|blk| match blk {
        BlockBox::Paragraph(p) => p.paragraph_id == target_para,
        BlockBox::Table(t) => t
            .rows
            .iter()
            .flat_map(|r| r.cells.iter())
            .any(|c| cell_contains_para(&c.blocks, target_para, depth + 1)),
        BlockBox::SubDocument(_) => false,
    })
}

/// Resolves `TableInserterPill` on `page_index` for an active hovered `InsertRow` or `InsertColumn` handle.
#[must_use]
pub fn hovered_pill_for_table_handle(
    handles: &[TableOverlayHandles],
    page_index: usize,
    kind: TableHandleKind,
) -> Option<TableInserterPill> {
    match kind {
        TableHandleKind::InsertRow {
            table_id,
            row_index,
        } => handles
            .iter()
            .filter(|h| h.table_id == table_id && h.page_index == page_index)
            .find_map(|h| {
                h.row_inserters
                    .iter()
                    .find(|p| p.index == row_index)
                    .copied()
            }),
        TableHandleKind::InsertColumn {
            table_id,
            col_index,
        } => handles
            .iter()
            .filter(|h| h.table_id == table_id && h.page_index == page_index)
            .find_map(|h| {
                h.col_inserters
                    .iter()
                    .find(|p| p.index == col_index)
                    .copied()
            }),
        _ => None,
    }
}

/// Hit-tests table borders, Select-All grip, and inline `+` inserters at `page_pt` (`±4 px` tolerance).
#[must_use]
pub fn hit_test_table_handle(
    handles: &[TableOverlayHandles],
    page_index: usize,
    page_pt: (f64, f64),
    zoom: f64,
    suppressed: bool,
) -> Option<TableHandleKind> {
    if suppressed || !page_pt.0.is_finite() || !page_pt.1.is_finite() {
        return None;
    }
    let z = zoom.max(0.1);
    let tol_pt = TABLE_HANDLE_HIT_TOLERANCE_PX / z;
    let pill_r_pt = (TABLE_INSERTER_SIZE_PX * 0.5) / z;

    for tbl in handles.iter().filter(|h| h.page_index == page_index) {
        if let Some(hit) = hit_test_single_table(tbl, page_pt, tol_pt, pill_r_pt, z) {
            return Some(hit);
        }
    }
    None
}

/// Resolves hovered table and nearest/active edge inline `+` inserter for canvas hover feedback.
#[must_use]
pub fn hovered_table_and_inserter(
    handles: &[TableOverlayHandles],
    page_index: usize,
    page_pt: (f64, f64),
    zoom: f64,
) -> Option<(NodeId, Option<TableHandleKind>)> {
    if !page_pt.0.is_finite() || !page_pt.1.is_finite() {
        return None;
    }
    let z = zoom.max(0.1);
    let hover_margin = TABLE_HOVER_MARGIN_PX / z;
    let tol_pt = TABLE_HANDLE_HIT_TOLERANCE_PX / z;
    let pill_r_pt = (TABLE_INSERTER_SIZE_PX * 0.5) / z;

    for tbl in handles.iter().filter(|h| h.page_index == page_index) {
        if let Some(hit) = hit_test_single_table(tbl, page_pt, tol_pt, pill_r_pt, z) {
            match hit {
                TableHandleKind::InsertRow { .. } | TableHandleKind::InsertColumn { .. } => {
                    return Some((tbl.table_id, Some(hit)));
                }
                TableHandleKind::SelectAll { .. } => {
                    return Some((tbl.table_id, None));
                }
                TableHandleKind::ColumnBorder { .. } | TableHandleKind::RowBorder { .. } => {
                    let edge_inserter = nearest_edge_inserter(tbl, page_pt, z);
                    return Some((tbl.table_id, edge_inserter));
                }
            }
        }
        let expanded = kurbo::Rect::new(
            tbl.table_rect.x0 - hover_margin,
            tbl.table_rect.y0 - hover_margin,
            tbl.table_rect.x1 + 8.0 / z,
            tbl.table_rect.y1 + 8.0 / z,
        );
        if point_in_rect(page_pt, expanded) || point_in_rect(page_pt, tbl.select_all_rect_pt) {
            let edge_inserter = nearest_edge_inserter(tbl, page_pt, z);
            return Some((tbl.table_id, edge_inserter));
        }
    }
    None
}

/// Computes live clamped/snapped resize preview for a column or row divider drag.
#[must_use]
pub fn preview_table_resize(
    handles: &TableOverlayHandles,
    handle: TableHandleKind,
    pointer_pt: (f64, f64),
    snap_enabled: bool,
    grid_spacing_pt: f64,
    alt_bypass: bool,
) -> Option<TableResizePreview> {
    match handle {
        TableHandleKind::ColumnBorder {
            table_id,
            col_index,
        } => {
            if table_id != handles.table_id || col_index >= handles.col_widths_pt.len() {
                return None;
            }
            let col_left =
                handles.table_rect.x0 + handles.col_widths_pt[..col_index].iter().sum::<f64>();
            let cur_x = col_left + handles.col_widths_pt[col_index];
            let raw_x = if pointer_pt.0.is_finite() {
                pointer_pt.0
            } else {
                cur_x
            };
            let snapped_x = handles.grid_origin_pt.0
                + snap_pt_to_grid(
                    raw_x - handles.grid_origin_pt.0,
                    grid_spacing_pt,
                    snap_enabled,
                    alt_bypass,
                );
            let mut widths_pt = handles.col_widths_pt.clone();
            let new_w = if col_index + 1 < widths_pt.len() {
                let combined = (widths_pt[col_index] + widths_pt[col_index + 1]).max(2.0);
                let min_w = MIN_TABLE_COL_WIDTH_PT.min(combined * 0.5);
                let w = (snapped_x - col_left).clamp(min_w, (combined - min_w).max(min_w));
                widths_pt[col_index] = w;
                widths_pt[col_index + 1] = (combined - w).max(min_w);
                w
            } else {
                let max_w = (handles.page_width_pt - col_left).max(MIN_TABLE_COL_WIDTH_PT);
                let w = (snapped_x - col_left).clamp(MIN_TABLE_COL_WIDTH_PT, max_w);
                widths_pt[col_index] = w;
                w
            };
            Some(TableResizePreview::Column {
                table_id,
                col_index,
                guide_x_pt: col_left + new_w,
                widths_pt,
                readout_pt: new_w,
            })
        }
        TableHandleKind::RowBorder {
            table_id,
            row_id,
            row_index,
        } => {
            if table_id != handles.table_id {
                return None;
            }
            let row = handles
                .row_borders
                .iter()
                .find(|r| r.row_id == row_id && r.row_index == row_index)
                .or_else(|| handles.row_borders.iter().find(|r| r.row_id == row_id))?;
            let raw_y = if pointer_pt.1.is_finite() {
                pointer_pt.1
            } else {
                row.bottom_pt
            };
            let snapped_y = handles.grid_origin_pt.1
                + snap_pt_to_grid(
                    raw_y - handles.grid_origin_pt.1,
                    grid_spacing_pt,
                    snap_enabled,
                    alt_bypass,
                );
            let max_h = (handles.page_height_pt - row.top_pt)
                .clamp(MIN_TABLE_ROW_HEIGHT_PT, MAX_TABLE_ROW_HEIGHT_PT);
            let new_h = (snapped_y - row.top_pt).clamp(MIN_TABLE_ROW_HEIGHT_PT, max_h);
            Some(TableResizePreview::Row {
                table_id,
                row_id,
                row_index: row.row_index,
                guide_y_pt: row.top_pt + new_h,
                height_pt: new_h,
            })
        }
        TableHandleKind::SelectAll { .. }
        | TableHandleKind::InsertRow { .. }
        | TableHandleKind::InsertColumn { .. } => None,
    }
}

/// Commits a table column width or row height resize atomically with a single undo step.
pub fn commit_table_resize(
    session: &mut EditorSession,
    handles: &TableOverlayHandles,
    preview: &TableResizePreview,
) -> Result<bool, CommandError> {
    if !can_edit_target_table(session, &handles.part_id, handles.table_id) {
        return Ok(false);
    }
    match preview {
        TableResizePreview::Column {
            table_id,
            col_index,
            widths_pt,
            ..
        } => {
            if *table_id != handles.table_id || widths_pt.len() != handles.col_widths_pt.len() {
                return Ok(false);
            }
            ensure_story_aligned_to_table(session, handles, None)?;
            let widths_twips = build_committed_widths_twips(handles, *col_index, widths_pt);
            let cmd = CommandId::new("table.columnWidths")?;
            let out = session.execute_command(CommandRequest::new(
                cmd,
                json!({
                    "tableId": table_id.0,
                    "widthsTwips": widths_twips,
                }),
            ))?;
            Ok(out.changed)
        }
        TableResizePreview::Row {
            table_id,
            row_id,
            row_index,
            height_pt,
            ..
        } => {
            if *table_id != handles.table_id {
                return Ok(false);
            }
            ensure_story_aligned_to_table(session, handles, Some(*row_index))?;
            #[allow(clippy::cast_possible_truncation)]
            let height_twips = ((height_pt * 20.0).round() as i64).clamp(240, 31_680);
            let cmd = CommandId::new("table.rowHeight")?;
            let out = session.execute_command(CommandRequest::new(
                cmd,
                json!({
                    "rowId": row_id.0,
                    "heightTwips": height_twips,
                    "rule": "exact",
                }),
            ))?;
            Ok(out.changed)
        }
    }
}

/// Selects the entire table from its first paragraph offset 0 to its last paragraph end offset.
pub fn commit_table_select_all(
    session: &mut EditorSession,
    handles: &TableOverlayHandles,
) -> Result<bool, CommandError> {
    if is_table_handles_suppressed(session) {
        return Ok(false);
    }
    let Some(story) = part_id_to_story_scope(session.package(), &handles.part_id) else {
        return Ok(false);
    };
    let (Some(first_p), Some(last_p)) = (handles.first_para_id, handles.last_para_id) else {
        return Ok(false);
    };
    let mut sel = DocumentSelection::new(
        story,
        CaretPosition {
            part_id: handles.part_id.clone(),
            paragraph_id: first_p,
            utf16_offset: 0,
        },
        CaretPosition {
            part_id: handles.part_id.clone(),
            paragraph_id: last_p,
            utf16_offset: handles.last_para_utf16_len,
        },
    )?;
    sel.set_table_cells(handles.cell_ids.clone());
    session.set_selection(sel)?;
    Ok(true)
}

/// Executes an inline `+` row or column insertion at the targeted index cleanly with single undo.
pub fn commit_table_insert(
    session: &mut EditorSession,
    handles: &TableOverlayHandles,
    handle: TableHandleKind,
) -> Result<bool, CommandError> {
    if !can_edit_target_table(session, &handles.part_id, handles.table_id) {
        return Ok(false);
    }
    match handle {
        TableHandleKind::InsertRow {
            table_id,
            row_index,
        } => {
            if table_id != handles.table_id {
                return Ok(false);
            }
            let target_row = row_index.saturating_sub(1);
            ensure_story_aligned_to_table(session, handles, Some(target_row))?;
            let out = session.execute_command(CommandRequest::new(
                CommandId::new("table.insertRow")?,
                json!({
                    "tableId": table_id.0,
                    "rowIndex": row_index,
                }),
            ))?;
            Ok(out.changed)
        }
        TableHandleKind::InsertColumn {
            table_id,
            col_index,
        } => {
            if table_id != handles.table_id {
                return Ok(false);
            }
            ensure_story_aligned_to_table(session, handles, None)?;
            let out = session.execute_command(CommandRequest::new(
                CommandId::new("table.insertColumn")?,
                json!({
                    "tableId": table_id.0,
                    "colIndex": col_index,
                }),
            ))?;
            Ok(out.changed)
        }
        _ => Ok(false),
    }
}

pub(super) fn build_committed_widths_twips(
    handles: &TableOverlayHandles,
    col_index: usize,
    widths_pt: &[f64],
) -> Vec<i64> {
    let mut widths_twips: Vec<i64> = handles
        .orig_widths_twips
        .iter()
        .map(|&tw| i64::from(tw).clamp(1, 63_360))
        .collect();
    if col_index + 1 < widths_twips.len() {
        let orig_pair = (widths_twips[col_index] + widths_twips[col_index + 1]).max(2);
        let min_twips = 360_i64.min(orig_pair / 2).max(1);
        #[allow(clippy::cast_possible_truncation)]
        let new_left = ((widths_pt[col_index] * 20.0).round() as i64)
            .clamp(min_twips, (orig_pair - min_twips).max(min_twips));
        widths_twips[col_index] = new_left;
        widths_twips[col_index + 1] = (orig_pair - new_left).clamp(1, 63_360);
    } else if let Some(&w_pt) = widths_pt.get(col_index) {
        #[allow(clippy::cast_possible_truncation)]
        let new_w = ((w_pt * 20.0).round() as i64).clamp(360, 63_360);
        widths_twips[col_index] = new_w;
    }
    widths_twips
}

pub(super) fn ensure_story_aligned_to_table(
    session: &mut EditorSession,
    handles: &TableOverlayHandles,
    preferred_row: Option<usize>,
) -> Result<(), CommandError> {
    let Some(target_story) = part_id_to_story_scope(session.package(), &handles.part_id) else {
        return Ok(());
    };
    let story_matches = *session.selection().story() == target_story;
    let caret_in_same_editable = story_matches && is_current_selection_editable(session);
    if caret_in_same_editable {
        return Ok(());
    }
    let anchor_para = preferred_row
        .and_then(|r| {
            handles
                .row_anchor_paras
                .get(&r)
                .or_else(|| handles.row_anchor_paras.values().next())
                .copied()
        })
        .or(handles.first_para_id);
    if let Some(pid) = anchor_para {
        session.set_selection(DocumentSelection::collapsed(
            target_story,
            CaretPosition {
                part_id: handles.part_id.clone(),
                paragraph_id: pid,
                utf16_offset: 0,
            },
        ))?;
    }
    Ok(())
}

pub(super) fn is_current_selection_editable(session: &EditorSession) -> bool {
    let story = session.selection().story().clone();
    let Some(part_id) = active_story_part_id(session) else {
        return false;
    };
    let Some(part) = session.package().part(&part_id) else {
        return false;
    };
    let ordered = session.ordered_selection();
    if is_node_content_locked(&part.root, ordered.start.paragraph_id, false) {
        return false;
    }
    let prot = read_document_protection(session.package());
    if prot.enforced && prot.edit == DocumentProtectionEdit::Forms {
        if let Some(ss) = session.store().open_story(&story) {
            return !is_paragraph_forms_protected(
                session.package(),
                &part_id,
                ss.index(),
                ordered.start.paragraph_id,
            );
        }
        let idx = PartIndex::build(part);
        return !is_paragraph_forms_protected(
            session.package(),
            &part_id,
            &idx,
            ordered.start.paragraph_id,
        );
    }
    true
}

pub(super) fn active_story_part_id(session: &EditorSession) -> Option<PartId> {
    let pkg = session.package();
    match session.selection().story() {
        StoryScope::Body => Some(pkg.main_part_id().clone()),
        StoryScope::HeaderFooter { rel_id } => pkg
            .relationships()
            .for_owner(Some(pkg.main_part_id()))
            .iter()
            .find(|r| r.id == *rel_id)
            .and_then(|r| r.resolved_target.clone()),
        StoryScope::NotesPart { note_kind } => {
            let (rel_type, fallback) = match note_kind {
                rocx_store::NoteKind::Footnote => (REL_TYPE_FOOTNOTES, "word/footnotes.xml"),
                rocx_store::NoteKind::Endnote => (REL_TYPE_ENDNOTES, "word/endnotes.xml"),
            };
            pkg.relationships()
                .for_owner(Some(pkg.main_part_id()))
                .iter()
                .find(|r| r.rel_type == rel_type)
                .and_then(|r| r.resolved_target.clone())
                .or_else(|| PartId::new(fallback).ok())
        }
        StoryScope::Comments => PartId::new("word/comments.xml").ok(),
    }
}

pub(super) fn can_edit_target_table(
    session: &EditorSession,
    part_id: &PartId,
    table_id: NodeId,
) -> bool {
    if is_table_handles_suppressed(session) {
        return false;
    }
    let Some(part) = session.package().part(part_id) else {
        return false;
    };
    if is_node_content_locked(&part.root, table_id, false) {
        return false;
    }
    let prot = read_document_protection(session.package());
    if prot.enforced && prot.edit == DocumentProtectionEdit::Forms {
        let Some(tbl_elem) = find_element_in_part(part, table_id) else {
            return false;
        };
        let mut paras = Vec::new();
        collect_paragraphs_in_elem(tbl_elem, &mut paras);
        if paras.is_empty() {
            return false;
        }
        let Some(story) = part_id_to_story_scope(session.package(), part_id) else {
            return false;
        };
        if let Some(ss) = session.store().open_story(&story) {
            return paras.iter().any(|&pid| {
                !is_paragraph_forms_protected(session.package(), part_id, ss.index(), pid)
            });
        }
        let idx = PartIndex::build(part);
        return paras
            .iter()
            .any(|&pid| !is_paragraph_forms_protected(session.package(), part_id, &idx, pid));
    }
    true
}

pub(super) fn is_node_content_locked(
    elem: &OoxmlElement,
    target: NodeId,
    parent_locked: bool,
) -> bool {
    let mut next_locked = parent_locked;
    if elem.is_wml("sdt") && sdt_content_is_locked(elem) {
        next_locked = true;
    }
    if elem.id == target {
        return next_locked;
    }
    elem.children.iter().any(|c| {
        c.as_element()
            .is_some_and(|e| is_node_content_locked(e, target, next_locked))
    })
}

pub(super) fn sdt_content_is_locked(sdt: &OoxmlElement) -> bool {
    sdt.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("sdtPr")))
        .and_then(|pr| {
            pr.children
                .iter()
                .find_map(|c| c.as_element().filter(|e| e.is_wml("lock")))
        })
        .and_then(|l| l.wml_attr("val"))
        .is_some_and(|v| matches!(v, "contentLocked" | "sdtContentLocked"))
}

pub(super) fn collect_paragraphs_in_elem(elem: &OoxmlElement, out: &mut Vec<NodeId>) {
    if elem.kind == NodeKind::Paragraph {
        out.push(elem.id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_paragraphs_in_elem(ce, out);
        }
    }
}

pub(super) fn collect_page_tables<'a>(
    page: &'a PageLayout,
    active_part_id: &PartId,
    out: &mut Vec<&'a TableBox>,
) {
    for col in page.columns.iter() {
        collect_tables_in_blocks(&col.blocks, active_part_id, 0, out);
    }
    for hf in page.headers.iter().chain(page.footers.iter()) {
        collect_tables_in_blocks(&hf.blocks, active_part_id, 0, out);
    }
    collect_tables_in_blocks(&page.footnotes, active_part_id, 0, out);
    collect_tables_in_blocks(&page.endnotes, active_part_id, 0, out);
}

pub(super) fn collect_tables_in_blocks<'a>(
    blocks: &'a [BlockBox],
    active_part_id: &PartId,
    depth: usize,
    out: &mut Vec<&'a TableBox>,
) {
    if depth >= MAX_NESTED_TABLE_DEPTH {
        return;
    }
    for blk in blocks {
        if let BlockBox::Table(tbl) = blk {
            // Recurse first so nested tables receive hit-test priority over enclosing tables.
            for row in tbl.rows.iter() {
                for cell in row.cells.iter() {
                    collect_tables_in_blocks(&cell.blocks, active_part_id, depth + 1, out);
                }
            }
            if &tbl.part_id == active_part_id {
                out.push(tbl.as_ref());
            }
        }
    }
}
