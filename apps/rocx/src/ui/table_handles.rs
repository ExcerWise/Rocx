#![forbid(unsafe_code)]

//! Direct-canvas table resize borders, Select-All grip, and inline `+` row/column inserters (`L7`).

use std::collections::BTreeMap;

use gpui_kit::CursorStyle;
use rocx_commands::{CommandError, CommandRequest, DocumentSelection, EditorSession};
use rocx_contracts::{CommandId, DocumentViewMode, NodeId, PartId};
use rocx_layout::{BlockBox, CaretPosition, DocumentLayout, PageLayout, TableBox};
use rocx_store::{
    DocumentProtectionEdit, NodeKind, OoxmlElement, OoxmlNode, OoxmlPart, PartIndex,
    REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES, StoryScope, is_paragraph_forms_protected,
    ops::find_element_in_part, project_final_paragraph_text, read_document_protection,
    read_tracking_settings,
};
use serde_json::json;

use crate::ui::canvas_interaction::{is_canvas_read_only, part_id_to_story_scope, snap_pt_to_grid};

/// Pointer hit tolerance around table column/row dividers and outer handle bounds (`±4 px`).
pub const TABLE_HANDLE_HIT_TOLERANCE_PX: f64 = 4.0;

/// Visual width and height of the top-left table Select-All grip (`16×16 px`).
pub const TABLE_GRIP_SIZE_PX: f64 = 16.0;

/// Visual diameter of circular inline `+` row and column inserter pills (`16×16 px`).
pub const TABLE_INSERTER_SIZE_PX: f64 = 16.0;

/// Margin outside table bounds where hovering reveals the table's handles (`28 px`).
pub const TABLE_HOVER_MARGIN_PX: f64 = 28.0;

/// Minimum allowed table column width in points (`>= 18 pt`).
pub const MIN_TABLE_COL_WIDTH_PT: f64 = 18.0;

/// Minimum allowed table row height in points (`>= 12 pt`).
pub const MIN_TABLE_ROW_HEIGHT_PT: f64 = 12.0;

/// Maximum allowed table row height in points (`31680 twips = 1584 pt`).
pub const MAX_TABLE_ROW_HEIGHT_PT: f64 = 1584.0;

const MAX_NESTED_TABLE_DEPTH: usize = 16;

/// Kind of interactive direct-canvas handle on a laid-out table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableHandleKind {
    /// Internal or outer right column divider (`col_index` in `0..num_cols`).
    ColumnBorder { table_id: NodeId, col_index: usize },
    /// Bottom border of a laid-out row (`row_index` in XML table, `row_id` of `<w:tr>`).
    RowBorder {
        table_id: NodeId,
        row_id: NodeId,
        row_index: usize,
    },
    /// Top-left `16×16 px` Select-All grip selecting the table's entire paragraph/cell range.
    SelectAll { table_id: NodeId },
    /// Left-edge `16×16 px` circular `+` pill inserting a row at XML `row_index`.
    InsertRow { table_id: NodeId, row_index: usize },
    /// Top-edge `16×16 px` circular `+` pill inserting a column at logical `col_index`.
    InsertColumn { table_id: NodeId, col_index: usize },
}

impl TableHandleKind {
    /// Returns the GPUI cursor style corresponding to this table handle.
    #[must_use]
    pub const fn cursor_style(self) -> CursorStyle {
        match self {
            Self::ColumnBorder { .. } => CursorStyle::ResizeColumn,
            Self::RowBorder { .. } => CursorStyle::ResizeRow,
            Self::SelectAll { .. } | Self::InsertRow { .. } | Self::InsertColumn { .. } => {
                CursorStyle::PointingHand
            }
        }
    }

    /// Returns the owning `<w:tbl>` [`NodeId`].
    #[must_use]
    pub const fn table_id(self) -> NodeId {
        match self {
            Self::ColumnBorder { table_id, .. }
            | Self::RowBorder { table_id, .. }
            | Self::SelectAll { table_id }
            | Self::InsertRow { table_id, .. }
            | Self::InsertColumn { table_id, .. } => table_id,
        }
    }
}

/// Contiguous divider segment along a column or row edge in page points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TableDividerSegment {
    /// Start coordinate along the perpendicular axis (points).
    pub start_pt: f64,
    /// End coordinate along the perpendicular axis (points).
    pub end_pt: f64,
}

/// Vertical column divider handle across merged/unmerged cell Y segments.
#[derive(Debug, Clone, PartialEq)]
pub struct TableColumnBorderHandle {
    /// Logical column index whose right edge this divider controls (`0..num_cols`).
    pub col_index: usize,
    /// Horizontal position of the divider in page points.
    pub x_pt: f64,
    /// Disjoint vertical intervals where this column boundary actually separates cells.
    pub segments_y_pt: Vec<TableDividerSegment>,
}

/// Horizontal row bottom border handle across merged/unmerged cell X segments.
#[derive(Debug, Clone, PartialEq)]
pub struct TableRowBorderHandle {
    /// Canonical `NodeId` of `<w:tr>`.
    pub row_id: NodeId,
    /// Row index in the XML table or laid-out row list.
    pub row_index: usize,
    /// Top Y coordinate of the row in page points.
    pub top_pt: f64,
    /// Bottom Y coordinate of the row in page points.
    pub bottom_pt: f64,
    /// Horizontal intervals where cells terminate on this row's bottom edge.
    pub segments_x_pt: Vec<TableDividerSegment>,
    /// True when this row is a repeated `w:tblHeader` copy on a continuation page.
    pub is_repeated_header: bool,
}

/// Circular inline `+` inserter pill positioned on a table edge boundary.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TableInserterPill {
    /// Target XML row index (`0..=rows`) or logical column index (`0..=cols`) for insertion.
    pub index: usize,
    /// Center point in page points.
    pub center_pt: (f64, f64),
    /// Bounding rectangle (`16×16 px` mapped into points).
    pub rect_pt: kurbo::Rect,
    /// Perpendicular span `[start_pt, end_pt]` for painting the insertion preview line.
    pub guide_span_pt: (f64, f64),
    /// Boundary coordinate (`y_pt` for row insertion, `x_pt` for column insertion).
    pub boundary_pt: f64,
}

/// Page-level extraction parameters for building [`TableOverlayHandles`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TableExtractContext {
    /// Zero-based page index containing this table fragment.
    pub page_index: usize,
    /// Page width in points.
    pub page_width_pt: f64,
    /// Page height in points.
    pub page_height_pt: f64,
    /// Grid alignment origin `(content_rect.x0, content_rect.y0)` in page points.
    pub grid_origin_pt: (f64, f64),
    /// Visible vertical band `(visible_y_min_pt, visible_y_max_pt)` for Hide Whitespace clamping.
    pub visible_y_band_pt: (f64, f64),
    /// Active viewport zoom factor.
    pub zoom: f64,
}

/// Precomputed direct-canvas handles for one laid-out table fragment on a page.
#[derive(Debug, Clone, PartialEq)]
pub struct TableOverlayHandles {
    /// Canonical `NodeId` of `<w:tbl>`.
    pub table_id: NodeId,
    /// Owning OPC part of the table.
    pub part_id: PartId,
    /// Zero-based page index where this fragment appears.
    pub page_index: usize,
    /// Outer bounding box of this table fragment in page points.
    pub table_rect: kurbo::Rect,
    /// Owning page width in points.
    pub page_width_pt: f64,
    /// Owning page height in points.
    pub page_height_pt: f64,
    /// Layout grid snap origin `(x0, y0)` in page points.
    pub grid_origin_pt: (f64, f64),
    /// Visible vertical page band `(y_min, y_max)` in page points.
    pub visible_y_band_pt: (f64, f64),
    /// Logical column widths in points.
    pub col_widths_pt: Vec<f64>,
    /// Original logical column widths in twips from `tblGrid` or layout fallback.
    pub orig_widths_twips: Vec<i32>,
    /// Hit-testable column dividers (internal + outer right border).
    pub col_borders: Vec<TableColumnBorderHandle>,
    /// Hit-testable row bottom dividers.
    pub row_borders: Vec<TableRowBorderHandle>,
    /// Bounds of the top-left `16×16 px` Select-All grip in page points.
    pub select_all_rect_pt: kurbo::Rect,
    /// Left-edge `+` row insertion pills.
    pub row_inserters: Vec<TableInserterPill>,
    /// Top-edge `+` column insertion pills.
    pub col_inserters: Vec<TableInserterPill>,
    /// First paragraph `NodeId` inside the entire table (for Select-All).
    pub first_para_id: Option<NodeId>,
    /// Last paragraph `NodeId` inside the entire table (for Select-All).
    pub last_para_id: Option<NodeId>,
    /// UTF-16 length of `last_para_id` (clamped on selection normalization).
    pub last_para_utf16_len: u32,
    /// All `<w:tc>` IDs inside the table (for full-table cell selection).
    pub cell_ids: Vec<NodeId>,
    /// Mapping `(xml_row_index, first_para_id)` used to target editable paragraphs per row.
    pub row_anchor_paras: BTreeMap<usize, NodeId>,
}

/// Live resize preview computed while dragging a column or row border.
#[derive(Debug, Clone, PartialEq)]
pub enum TableResizePreview {
    /// Preview state for a column divider drag (`table.columnWidths`).
    Column {
        table_id: NodeId,
        col_index: usize,
        guide_x_pt: f64,
        widths_pt: Vec<f64>,
        readout_pt: f64,
    },
    /// Preview state for a row bottom divider drag (`table.rowHeight`).
    Row {
        table_id: NodeId,
        row_id: NodeId,
        row_index: usize,
        guide_y_pt: f64,
        height_pt: f64,
    },
}

#[derive(Default)]
struct XmlTableMeta {
    grid_twips: Vec<i32>,
    row_indices: BTreeMap<NodeId, usize>,
    row_anchor_paras: BTreeMap<usize, NodeId>,
    cell_ids: Vec<NodeId>,
    first_para_id: Option<NodeId>,
    last_para_id: Option<NodeId>,
    last_para_utf16_len: u32,
}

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

impl TableOverlayHandles {
    /// Extracts all handle geometry for a single laid-out `TableBox`.
    #[must_use]
    pub fn from_table(
        table: &TableBox,
        part: Option<&OoxmlPart>,
        ctx: TableExtractContext,
    ) -> Self {
        let z = ctx.zoom.max(0.1);
        let xml_meta = extract_xml_table_meta(table, part);
        let (col_widths_pt, orig_widths_twips) =
            resolve_table_column_widths(table, &xml_meta.grid_twips);
        let col_xs = build_col_x_edges(table.rect.x0, &col_widths_pt);
        let col_borders = build_column_borders(table, &col_xs);
        let row_borders = build_row_borders(table, &xml_meta.row_indices);

        let grip_pt = TABLE_GRIP_SIZE_PX / z;
        let vis_min = ctx.visible_y_band_pt.0.min(ctx.visible_y_band_pt.1);
        let vis_max = ctx.visible_y_band_pt.1.max(vis_min);
        let grip_x0 = table.rect.x0 - grip_pt - 2.0 / z;
        let grip_y0 =
            (table.rect.y0 - grip_pt - 2.0 / z).clamp(vis_min, (vis_max - grip_pt).max(vis_min));
        let select_all_rect_pt =
            kurbo::Rect::new(grip_x0, grip_y0, grip_x0 + grip_pt, grip_y0 + grip_pt);

        let row_inserters = build_row_inserters(table, &row_borders, (vis_min, vis_max), z);
        let col_inserters = build_col_inserters(table, &col_xs, (vis_min, vis_max), z);

        Self {
            table_id: table.node_id,
            part_id: table.part_id.clone(),
            page_index: ctx.page_index,
            table_rect: table.rect,
            page_width_pt: ctx.page_width_pt.max(MIN_TABLE_COL_WIDTH_PT),
            page_height_pt: ctx.page_height_pt.max(MIN_TABLE_ROW_HEIGHT_PT),
            grid_origin_pt: ctx.grid_origin_pt,
            visible_y_band_pt: (vis_min, vis_max),
            col_widths_pt,
            orig_widths_twips,
            col_borders,
            row_borders,
            select_all_rect_pt,
            row_inserters,
            col_inserters,
            first_para_id: xml_meta.first_para_id,
            last_para_id: xml_meta.last_para_id,
            last_para_utf16_len: xml_meta.last_para_utf16_len,
            cell_ids: xml_meta.cell_ids,
            row_anchor_paras: xml_meta.row_anchor_paras,
        }
    }

    /// Extracts handles for editable tables on `page_index` from `session` and `layout`.
    #[must_use]
    pub fn from_session_page(
        session: &EditorSession,
        layout: &DocumentLayout,
        page_index: usize,
        visible_y_band_pt: (f64, f64),
        zoom: f64,
        suppressed_drawing_rect: Option<(usize, kurbo::Rect)>,
    ) -> Vec<Self> {
        if is_table_handles_suppressed(session) {
            return Vec::new();
        }
        let Some(page) = layout.pages.get(page_index) else {
            return Vec::new();
        };
        let Some(active_part_id) = active_story_part_id(session) else {
            return Vec::new();
        };

        let mut collected: Vec<&TableBox> = Vec::new();
        collect_page_tables(page, &active_part_id, &mut collected);

        let ctx = TableExtractContext {
            page_index,
            page_width_pt: page.width_pt,
            page_height_pt: page.height_pt,
            grid_origin_pt: (page.content_rect.x0, page.content_rect.y0),
            visible_y_band_pt,
            zoom: zoom.max(0.1),
        };
        let margin_pt = TABLE_HOVER_MARGIN_PX / ctx.zoom;
        let vis_min = visible_y_band_pt.0.min(visible_y_band_pt.1);
        let vis_max = visible_y_band_pt.1.max(vis_min);

        let mut out = Vec::new();
        for tbl in collected {
            if tbl.rect.y1 < vis_min - 1.0 || tbl.rect.y0 > vis_max + 1.0 {
                continue;
            }
            if let Some((crop_page, crop_rect)) = suppressed_drawing_rect
                && crop_page == page_index
                && rects_overlap_with_margin(tbl.rect, crop_rect, margin_pt)
            {
                continue;
            }
            if !can_edit_target_table(session, &tbl.part_id, tbl.node_id) {
                continue;
            }
            let part = session.package().part(&tbl.part_id);
            out.push(Self::from_table(tbl, part, ctx));
        }
        out
    }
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

fn find_innermost_table_id_in_blocks(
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

fn cell_contains_para(blocks: &[BlockBox], target_para: NodeId, depth: usize) -> bool {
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

fn build_committed_widths_twips(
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

fn ensure_story_aligned_to_table(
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

fn is_current_selection_editable(session: &EditorSession) -> bool {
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

fn active_story_part_id(session: &EditorSession) -> Option<PartId> {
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

fn can_edit_target_table(session: &EditorSession, part_id: &PartId, table_id: NodeId) -> bool {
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

fn is_node_content_locked(elem: &OoxmlElement, target: NodeId, parent_locked: bool) -> bool {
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

fn sdt_content_is_locked(sdt: &OoxmlElement) -> bool {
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

fn collect_paragraphs_in_elem(elem: &OoxmlElement, out: &mut Vec<NodeId>) {
    if elem.kind == NodeKind::Paragraph {
        out.push(elem.id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_paragraphs_in_elem(ce, out);
        }
    }
}

fn collect_page_tables<'a>(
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

fn collect_tables_in_blocks<'a>(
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

fn extract_xml_table_meta(table: &TableBox, part: Option<&OoxmlPart>) -> XmlTableMeta {
    if let Some(p) = part
        && let Some(tbl_elem) = find_element_in_part(p, table.node_id)
    {
        return extract_meta_from_xml_elem(tbl_elem);
    }
    extract_meta_from_layout_box(table)
}

fn extract_meta_from_xml_elem(tbl_elem: &OoxmlElement) -> XmlTableMeta {
    let mut meta = XmlTableMeta::default();
    if let Some(grid) = tbl_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tblGrid"))
    {
        for gc in grid
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("gridCol"))
        {
            if let Some(tw) = gc.wml_attr("w").and_then(|s| s.trim().parse::<i32>().ok()) {
                meta.grid_twips.push(tw.max(1));
            }
        }
    }

    let mut row_idx = 0usize;
    let mut last_para_elem: Option<&OoxmlElement> = None;
    for child in &tbl_elem.children {
        let Some(tr) = child.as_element().filter(|e| e.is_wml("tr")) else {
            continue;
        };
        meta.row_indices.insert(tr.id, row_idx);
        let mut row_paras = Vec::new();
        for tc in tr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("tc"))
        {
            meta.cell_ids.push(tc.id);
            collect_direct_and_nested_paras(tc, &mut row_paras, &mut last_para_elem);
        }
        if let Some(&first_rp) = row_paras.first() {
            meta.row_anchor_paras.insert(row_idx, first_rp);
            if meta.first_para_id.is_none() {
                meta.first_para_id = Some(first_rp);
            }
        }
        if let Some(&last_rp) = row_paras.last() {
            meta.last_para_id = Some(last_rp);
        }
        row_idx += 1;
    }
    if let Some(lp) = last_para_elem {
        let txt = project_final_paragraph_text(lp);
        meta.last_para_utf16_len = u32::try_from(txt.encode_utf16().count()).unwrap_or(u32::MAX);
    }
    meta
}

fn collect_direct_and_nested_paras<'a>(
    elem: &'a OoxmlElement,
    out: &mut Vec<NodeId>,
    last_elem: &mut Option<&'a OoxmlElement>,
) {
    if elem.kind == NodeKind::Paragraph {
        out.push(elem.id);
        *last_elem = Some(elem);
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_direct_and_nested_paras(ce, out, last_elem);
        }
    }
}

fn extract_meta_from_layout_box(table: &TableBox) -> XmlTableMeta {
    let mut meta = XmlTableMeta::default();
    for (r_idx, row) in table.rows.iter().enumerate() {
        meta.row_indices.insert(row.node_id, r_idx);
        for cell in row.cells.iter() {
            meta.cell_ids.push(cell.node_id);
            for blk in cell.blocks.iter() {
                if let BlockBox::Paragraph(p) = blk {
                    meta.row_anchor_paras.entry(r_idx).or_insert(p.paragraph_id);
                    if meta.first_para_id.is_none() {
                        meta.first_para_id = Some(p.paragraph_id);
                    }
                    meta.last_para_id = Some(p.paragraph_id);
                    meta.last_para_utf16_len = p.utf16_len;
                }
            }
        }
    }
    meta
}

fn resolve_table_column_widths(table: &TableBox, xml_grid: &[i32]) -> (Vec<f64>, Vec<i32>) {
    let cell_max_cols = table
        .rows
        .iter()
        .flat_map(|r| r.cells.iter())
        .map(|c| c.col_index + c.grid_span)
        .max()
        .unwrap_or(0);
    let num_cols = cell_max_cols.max(xml_grid.len());
    if num_cols == 0 {
        return (Vec::new(), Vec::new());
    }

    let mut widths: Vec<Option<f64>> = vec![None; num_cols];
    for row in table.rows.iter() {
        for cell in row.cells.iter() {
            if cell.grid_span == 1 && cell.col_index < num_cols && widths[cell.col_index].is_none()
            {
                let w = cell.rect.width();
                if w.is_finite() && w > 0.0 {
                    widths[cell.col_index] = Some(w);
                }
            }
        }
    }
    for (i, slot) in widths.iter_mut().enumerate() {
        if slot.is_none()
            && let Some(&tw) = xml_grid.get(i)
        {
            *slot = Some((f64::from(tw) / 20.0).max(1.0));
        }
    }
    let resolved_sum: f64 = widths.iter().flatten().sum();
    let missing_count = widths.iter().filter(|w| w.is_none()).count();
    let fallback_w = if missing_count > 0 {
        ((table.rect.width() - resolved_sum).max(MIN_TABLE_COL_WIDTH_PT * missing_count as f64))
            / missing_count as f64
    } else {
        MIN_TABLE_COL_WIDTH_PT
    };

    let widths_pt: Vec<f64> = widths
        .into_iter()
        .map(|opt| opt.unwrap_or(fallback_w).max(1.0))
        .collect();
    let widths_twips: Vec<i32> = widths_pt
        .iter()
        .enumerate()
        .map(|(i, &w)| {
            xml_grid.get(i).copied().unwrap_or_else(|| {
                #[allow(clippy::cast_possible_truncation)]
                let tw = (w * 20.0).round() as i32;
                tw.max(1)
            })
        })
        .collect();
    (widths_pt, widths_twips)
}

fn build_col_x_edges(left_pt: f64, col_widths_pt: &[f64]) -> Vec<f64> {
    let mut xs = Vec::with_capacity(col_widths_pt.len() + 1);
    let mut cur = left_pt;
    xs.push(cur);
    for &w in col_widths_pt {
        cur += w;
        xs.push(cur);
    }
    xs
}

fn build_column_borders(table: &TableBox, col_xs: &[f64]) -> Vec<TableColumnBorderHandle> {
    if col_xs.len() < 2 {
        return Vec::new();
    }
    let num_cols = col_xs.len() - 1;
    let mut by_col: Vec<Vec<(f64, f64)>> = vec![Vec::new(); num_cols];
    for row in table.rows.iter() {
        for cell in row.cells.iter() {
            let right_col = cell.col_index + cell.grid_span;
            if right_col >= 1 && right_col <= num_cols {
                by_col[right_col - 1].push((cell.rect.y0, cell.rect.y1));
            }
        }
    }

    let mut out = Vec::new();
    for (col_index, raw_segs) in by_col.into_iter().enumerate() {
        let segments_y_pt = merge_divider_segments(raw_segs);
        if !segments_y_pt.is_empty() {
            out.push(TableColumnBorderHandle {
                col_index,
                x_pt: col_xs[col_index + 1],
                segments_y_pt,
            });
        }
    }
    out
}

fn build_row_borders(
    table: &TableBox,
    xml_row_indices: &BTreeMap<NodeId, usize>,
) -> Vec<TableRowBorderHandle> {
    let mut out = Vec::with_capacity(table.rows.len());
    for (vis_idx, row) in table.rows.iter().enumerate() {
        let mut raw_segs = Vec::new();
        for scan_row in table.rows.iter() {
            for cell in scan_row.cells.iter() {
                if (cell.rect.y1 - row.rect.y1).abs() <= 0.5 {
                    raw_segs.push((cell.rect.x0, cell.rect.x1));
                }
            }
        }
        let mut segments_x_pt = merge_divider_segments(raw_segs);
        if segments_x_pt.is_empty() {
            segments_x_pt.push(TableDividerSegment {
                start_pt: row.rect.x0,
                end_pt: row.rect.x1,
            });
        }
        out.push(TableRowBorderHandle {
            row_id: row.node_id,
            row_index: xml_row_indices
                .get(&row.node_id)
                .copied()
                .unwrap_or(vis_idx),
            top_pt: row.rect.y0,
            bottom_pt: row.rect.y1,
            segments_x_pt,
            is_repeated_header: row.is_repeated_header,
        });
    }
    out
}

fn merge_divider_segments(mut raw: Vec<(f64, f64)>) -> Vec<TableDividerSegment> {
    if raw.is_empty() {
        return Vec::new();
    }
    raw.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
    let mut merged: Vec<TableDividerSegment> = Vec::new();
    for (s, e) in raw {
        if !s.is_finite() || !e.is_finite() || e <= s {
            continue;
        }
        if let Some(last) = merged.last_mut()
            && s <= last.end_pt + 0.5
        {
            last.end_pt = last.end_pt.max(e);
        } else {
            merged.push(TableDividerSegment {
                start_pt: s,
                end_pt: e,
            });
        }
    }
    merged
}

fn build_row_inserters(
    table: &TableBox,
    row_borders: &[TableRowBorderHandle],
    vis_band: (f64, f64),
    zoom: f64,
) -> Vec<TableInserterPill> {
    let Some(first) = row_borders.first() else {
        return Vec::new();
    };
    let r_pt = (TABLE_INSERTER_SIZE_PX * 0.5) / zoom;
    let cx = table.rect.x0 - 10.0 / zoom;
    let min_cy = vis_band.0 + r_pt;
    let max_cy = (vis_band.1 - r_pt).max(min_cy);
    let mut pills = Vec::with_capacity(row_borders.len() + 1);

    let push_pill = |pills: &mut Vec<TableInserterPill>, idx: usize, boundary_y: f64| {
        let cy = boundary_y.clamp(min_cy, max_cy);
        pills.push(TableInserterPill {
            index: idx,
            center_pt: (cx, cy),
            rect_pt: kurbo::Rect::new(cx - r_pt, cy - r_pt, cx + r_pt, cy + r_pt),
            guide_span_pt: (table.rect.x0, table.rect.x1),
            boundary_pt: boundary_y,
        });
    };

    push_pill(&mut pills, first.row_index, first.top_pt);
    for (i, rb) in row_borders.iter().enumerate() {
        let next_idx = row_borders
            .get(i + 1)
            .map_or(rb.row_index + 1, |next| next.row_index);
        push_pill(&mut pills, next_idx, rb.bottom_pt);
    }
    pills
}

fn build_col_inserters(
    table: &TableBox,
    col_xs: &[f64],
    vis_band: (f64, f64),
    zoom: f64,
) -> Vec<TableInserterPill> {
    let r_pt = (TABLE_INSERTER_SIZE_PX * 0.5) / zoom;
    let min_cy = vis_band.0 + r_pt;
    let max_cy = (vis_band.1 - r_pt).max(min_cy);
    let cy = (table.rect.y0 - 10.0 / zoom).clamp(min_cy, max_cy);

    col_xs
        .iter()
        .enumerate()
        .map(|(col_index, &cx)| TableInserterPill {
            index: col_index,
            center_pt: (cx, cy),
            rect_pt: kurbo::Rect::new(cx - r_pt, cy - r_pt, cx + r_pt, cy + r_pt),
            guide_span_pt: (table.rect.y0, table.rect.y1),
            boundary_pt: cx,
        })
        .collect()
}

fn hit_test_single_table(
    tbl: &TableOverlayHandles,
    page_pt: (f64, f64),
    tol_pt: f64,
    pill_r_pt: f64,
    zoom: f64,
) -> Option<TableHandleKind> {
    if point_in_rect(page_pt, tbl.select_all_rect_pt) {
        return Some(TableHandleKind::SelectAll {
            table_id: tbl.table_id,
        });
    }
    if let Some(pill_hit) = hit_test_pills_exact(tbl, page_pt, pill_r_pt) {
        return Some(pill_hit);
    }

    let strict_interior = page_pt.0 > tbl.table_rect.x0 + 2.0 / zoom
        && page_pt.0 < tbl.table_rect.x1 - 2.0 / zoom
        && page_pt.1 > tbl.table_rect.y0 + 2.0 / zoom
        && page_pt.1 < tbl.table_rect.y1 - 2.0 / zoom;
    if !strict_interior {
        if point_in_inflated_rect(page_pt, tbl.select_all_rect_pt, tol_pt) {
            return Some(TableHandleKind::SelectAll {
                table_id: tbl.table_id,
            });
        }
        if let Some(pill_hit) = hit_test_pills_exact(tbl, page_pt, pill_r_pt + tol_pt) {
            return Some(pill_hit);
        }
    }

    hit_test_table_borders(tbl, page_pt, tol_pt)
}

fn hit_test_pills_exact(
    tbl: &TableOverlayHandles,
    page_pt: (f64, f64),
    radius_pt: f64,
) -> Option<TableHandleKind> {
    let mut best: Option<(TableHandleKind, f64)> = None;
    for pill in &tbl.row_inserters {
        let dist = (page_pt.0 - pill.center_pt.0).hypot(page_pt.1 - pill.center_pt.1);
        if dist <= radius_pt && best.is_none_or(|(_, d)| dist < d) {
            best = Some((
                TableHandleKind::InsertRow {
                    table_id: tbl.table_id,
                    row_index: pill.index,
                },
                dist,
            ));
        }
    }
    for pill in &tbl.col_inserters {
        let dist = (page_pt.0 - pill.center_pt.0).hypot(page_pt.1 - pill.center_pt.1);
        if dist <= radius_pt && best.is_none_or(|(_, d)| dist < d) {
            best = Some((
                TableHandleKind::InsertColumn {
                    table_id: tbl.table_id,
                    col_index: pill.index,
                },
                dist,
            ));
        }
    }
    best.map(|(k, _)| k)
}

fn hit_test_table_borders(
    tbl: &TableOverlayHandles,
    page_pt: (f64, f64),
    tol_pt: f64,
) -> Option<TableHandleKind> {
    let mut best_col: Option<(usize, f64)> = None;
    for b in &tbl.col_borders {
        let dx = (page_pt.0 - b.x_pt).abs();
        if dx <= tol_pt
            && b.segments_y_pt
                .iter()
                .any(|s| page_pt.1 >= s.start_pt - tol_pt && page_pt.1 <= s.end_pt + tol_pt)
            && best_col.is_none_or(|(_, d)| dx < d)
        {
            best_col = Some((b.col_index, dx));
        }
    }

    let mut best_row: Option<(&TableRowBorderHandle, f64)> = None;
    for r in &tbl.row_borders {
        let dy = (page_pt.1 - r.bottom_pt).abs();
        if dy <= tol_pt
            && r.segments_x_pt
                .iter()
                .any(|s| page_pt.0 >= s.start_pt - tol_pt && page_pt.0 <= s.end_pt + tol_pt)
            && best_row.is_none_or(|(_, d)| dy < d)
        {
            best_row = Some((r, dy));
        }
    }

    match (best_col, best_row) {
        (Some((col_index, dx)), Some((row, dy))) => {
            if dx <= dy {
                Some(TableHandleKind::ColumnBorder {
                    table_id: tbl.table_id,
                    col_index,
                })
            } else {
                Some(TableHandleKind::RowBorder {
                    table_id: tbl.table_id,
                    row_id: row.row_id,
                    row_index: row.row_index,
                })
            }
        }
        (Some((col_index, _)), None) => Some(TableHandleKind::ColumnBorder {
            table_id: tbl.table_id,
            col_index,
        }),
        (None, Some((row, _))) => Some(TableHandleKind::RowBorder {
            table_id: tbl.table_id,
            row_id: row.row_id,
            row_index: row.row_index,
        }),
        (None, None) => None,
    }
}

fn nearest_edge_inserter(
    tbl: &TableOverlayHandles,
    page_pt: (f64, f64),
    zoom: f64,
) -> Option<TableHandleKind> {
    let edge_tol = 18.0 / zoom;
    let near_left = (page_pt.0 - tbl.table_rect.x0).abs() <= TABLE_HOVER_MARGIN_PX / zoom;
    let near_top = (page_pt.1 - tbl.table_rect.y0).abs() <= TABLE_HOVER_MARGIN_PX / zoom;

    let row_cand = near_left
        .then(|| {
            tbl.row_inserters
                .iter()
                .filter(|p| (page_pt.1 - p.boundary_pt).abs() <= edge_tol)
                .min_by(|a, b| {
                    (page_pt.1 - a.boundary_pt)
                        .abs()
                        .total_cmp(&(page_pt.1 - b.boundary_pt).abs())
                })
                .map(|p| {
                    (
                        TableHandleKind::InsertRow {
                            table_id: tbl.table_id,
                            row_index: p.index,
                        },
                        (page_pt.0 - p.center_pt.0).hypot(page_pt.1 - p.center_pt.1),
                    )
                })
        })
        .flatten();
    let col_cand = near_top
        .then(|| {
            tbl.col_inserters
                .iter()
                .filter(|p| (page_pt.0 - p.boundary_pt).abs() <= edge_tol)
                .min_by(|a, b| {
                    (page_pt.0 - a.boundary_pt)
                        .abs()
                        .total_cmp(&(page_pt.0 - b.boundary_pt).abs())
                })
                .map(|p| {
                    (
                        TableHandleKind::InsertColumn {
                            table_id: tbl.table_id,
                            col_index: p.index,
                        },
                        (page_pt.0 - p.center_pt.0).hypot(page_pt.1 - p.center_pt.1),
                    )
                })
        })
        .flatten();

    match (row_cand, col_cand) {
        (Some((rk, rd)), Some((ck, cd))) => {
            if rd <= cd {
                Some(rk)
            } else {
                Some(ck)
            }
        }
        (Some((rk, _)), None) => Some(rk),
        (None, Some((ck, _))) => Some(ck),
        (None, None) => None,
    }
}

fn point_in_rect(pt: (f64, f64), rect: kurbo::Rect) -> bool {
    pt.0 >= rect.x0 && pt.0 <= rect.x1 && pt.1 >= rect.y0 && pt.1 <= rect.y1
}

fn point_in_inflated_rect(pt: (f64, f64), rect: kurbo::Rect, pad: f64) -> bool {
    pt.0 >= rect.x0 - pad && pt.0 <= rect.x1 + pad && pt.1 >= rect.y0 - pad && pt.1 <= rect.y1 + pad
}

fn rects_overlap_with_margin(a: kurbo::Rect, b: kurbo::Rect, margin: f64) -> bool {
    a.x0 - margin <= b.x1 && a.x1 + margin >= b.x0 && a.y0 - margin <= b.y1 && a.y1 + margin >= b.y0
}

#[cfg(test)]
mod tests {
    use super::*;
    use rocx_commands::{CommandRequest, DocumentSelection, EditorSession, SessionConfig};
    use rocx_contracts::{CommandId, DocumentViewMode, NodeId};
    use rocx_layout::{BlockBox, CaretPosition, TableBox};
    use rocx_store::{OoxmlNode, StoryScope, ops::find_element_in_part};
    use serde_json::json;

    fn first_table_box(layout: &DocumentLayout, page_index: usize) -> &TableBox {
        layout.pages[page_index]
            .columns
            .iter()
            .flat_map(|c| c.blocks.iter())
            .find_map(|b| match b {
                BlockBox::Table(t) => Some(t.as_ref()),
                BlockBox::Paragraph(_) | BlockBox::SubDocument(_) => None,
            })
            .expect("expected laid-out TableBox")
    }

    fn setup_table_session(rows: usize, cols: usize) -> EditorSession {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Above table" }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("table.insert").unwrap(),
                json!({ "rows": rows, "cols": cols }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "CellA" }),
            ))
            .unwrap();
        let _ = session.ensure_layout().unwrap();
        session
    }

    fn xml_tbl_grid_widths_pt(session: &EditorSession, table_id: NodeId) -> Vec<f64> {
        let part = session.package().main_part();
        let tbl = find_element_in_part(part, table_id).expect("tbl");
        let grid = tbl
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("tblGrid"))
            .expect("tblGrid");
        grid.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("gridCol"))
            .map(|gc| gc.wml_attr("w").unwrap().parse::<f64>().unwrap() / 20.0)
            .collect()
    }

    fn xml_row_count(session: &EditorSession, table_id: NodeId) -> usize {
        let part = session.package().main_part();
        let tbl = find_element_in_part(part, table_id).expect("tbl");
        tbl.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("tr"))
            .count()
    }

    fn xml_col_count(session: &EditorSession, table_id: NodeId) -> usize {
        xml_tbl_grid_widths_pt(session, table_id).len()
    }

    fn assert_basic_handle_hits(handles: &[TableOverlayHandles], tbl_id: NodeId, zoom: f64) {
        let h = &handles[0];
        let col0_x = h.col_borders[0].x_pt;
        let row0_mid_y = (h.row_borders[0].top_pt + h.row_borders[0].bottom_pt) * 0.5;
        let hit_col0 = hit_test_table_handle(handles, 0, (col0_x + 3.5, row0_mid_y), zoom, false);
        assert_eq!(
            hit_col0,
            Some(TableHandleKind::ColumnBorder {
                table_id: tbl_id,
                col_index: 0,
            })
        );
        assert_eq!(hit_col0.unwrap().cursor_style(), CursorStyle::ResizeColumn);
        assert_eq!(
            hit_test_table_handle(handles, 0, (col0_x + 6.0, row0_mid_y), zoom, false),
            None
        );

        let outer_x = h.col_borders[2].x_pt;
        assert_eq!(
            hit_test_table_handle(handles, 0, (outer_x - 3.0, row0_mid_y), zoom, false),
            Some(TableHandleKind::ColumnBorder {
                table_id: tbl_id,
                col_index: 2,
            })
        );

        let row0_y = h.row_borders[0].bottom_pt;
        let col0_mid_x = h.table_rect.x0 + h.col_widths_pt[0] * 0.5;
        let hit_row0 = hit_test_table_handle(handles, 0, (col0_mid_x, row0_y - 3.5), zoom, false);
        assert_eq!(
            hit_row0,
            Some(TableHandleKind::RowBorder {
                table_id: tbl_id,
                row_id: h.row_borders[0].row_id,
                row_index: 0,
            })
        );
        assert_eq!(hit_row0.unwrap().cursor_style(), CursorStyle::ResizeRow);

        let grip_c = (
            (h.select_all_rect_pt.x0 + h.select_all_rect_pt.x1) * 0.5,
            (h.select_all_rect_pt.y0 + h.select_all_rect_pt.y1) * 0.5,
        );
        assert_eq!(
            hit_test_table_handle(handles, 0, grip_c, zoom, false),
            Some(TableHandleKind::SelectAll { table_id: tbl_id })
        );

        let row_pill = &h.row_inserters[1];
        assert_eq!(
            hit_test_table_handle(
                handles,
                0,
                (row_pill.center_pt.0 - 3.0, row_pill.center_pt.1),
                zoom,
                false
            ),
            Some(TableHandleKind::InsertRow {
                table_id: tbl_id,
                row_index: 1,
            })
        );
        let col_pill = &h.col_inserters[1];
        assert_eq!(
            hit_test_table_handle(
                handles,
                0,
                (col_pill.center_pt.0, col_pill.center_pt.1 - 3.0),
                zoom,
                false
            ),
            Some(TableHandleKind::InsertColumn {
                table_id: tbl_id,
                col_index: 1,
            })
        );
    }

    fn assert_suppressed_modes(
        session: &mut EditorSession,
        layout: &DocumentLayout,
        handles: &[TableOverlayHandles],
        page_h: f64,
    ) {
        let h = &handles[0];
        let row0_mid_y = (h.row_borders[0].top_pt + h.row_borders[0].bottom_pt) * 0.5;
        assert_eq!(
            hit_test_table_handle(handles, 0, (h.col_borders[0].x_pt, row0_mid_y), 1.0, true),
            None
        );
        for mode in [
            DocumentViewMode::ReadMode,
            DocumentViewMode::PrintPreview,
            DocumentViewMode::Outline,
        ] {
            session.set_view_mode(mode);
            assert!(
                TableOverlayHandles::from_session_page(
                    session,
                    layout,
                    0,
                    (0.0, page_h),
                    1.0,
                    None
                )
                .is_empty()
            );
        }
        session.set_view_mode(DocumentViewMode::PrintLayout);
        for edit in ["readOnly", "comments"] {
            session
                .execute_command(CommandRequest::new(
                    CommandId::new("review.setDocumentProtection").unwrap(),
                    json!({ "edit": edit, "enforced": true }),
                ))
                .unwrap();
            assert!(
                TableOverlayHandles::from_session_page(
                    session,
                    layout,
                    0,
                    (0.0, page_h),
                    1.0,
                    None
                )
                .is_empty()
            );
        }
        session
            .execute_command(CommandRequest::new(
                CommandId::new("review.setDocumentProtection").unwrap(),
                json!({ "edit": "none", "enforced": false }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("review.toggleTrackChanges").unwrap(),
                json!({ "enabled": true }),
            ))
            .unwrap();
        assert!(
            TableOverlayHandles::from_session_page(session, layout, 0, (0.0, page_h), 1.0, None)
                .is_empty()
        );
        session
            .execute_command(CommandRequest::new(
                CommandId::new("review.toggleTrackChanges").unwrap(),
                json!({ "enabled": false }),
            ))
            .unwrap();
    }

    fn assert_col_and_row_resize_with_undo(
        session: &mut EditorSession,
        tbl_id: NodeId,
        page_h: f64,
    ) {
        let layout = session.ensure_layout().unwrap().clone();
        let handles =
            TableOverlayHandles::from_session_page(session, &layout, 0, (0.0, page_h), 1.0, None);
        let h = &handles[0];
        let orig_widths = xml_tbl_grid_widths_pt(session, tbl_id);
        let row0_mid_y = (h.row_borders[0].top_pt + h.row_borders[0].bottom_pt) * 0.5;
        let col_preview = preview_table_resize(
            h,
            TableHandleKind::ColumnBorder {
                table_id: tbl_id,
                col_index: 0,
            },
            (h.table_rect.x0 + 4.0, row0_mid_y),
            false,
            18.0,
            false,
        )
        .expect("col preview");
        if let TableResizePreview::Column { widths_pt, .. } = &col_preview {
            assert!((widths_pt[0] - 18.0).abs() < 0.05);
            assert!(
                ((widths_pt[0] + widths_pt[1]) - (orig_widths[0] + orig_widths[1])).abs() < 0.1
            );
        } else {
            panic!("expected Column preview");
        }
        assert!(commit_table_resize(session, h, &col_preview).unwrap());
        let resized_widths = xml_tbl_grid_widths_pt(session, tbl_id);
        assert!((resized_widths[0] - 18.0).abs() < 0.1);
        assert!((resized_widths[2] - orig_widths[2]).abs() < 0.1);
        assert!(session.undo().is_some());
        let restored = xml_tbl_grid_widths_pt(session, tbl_id);
        assert!((restored[0] - orig_widths[0]).abs() < 0.1);

        let layout2 = session.ensure_layout().unwrap().clone();
        let handles2 =
            TableOverlayHandles::from_session_page(session, &layout2, 0, (0.0, page_h), 1.0, None);
        let h2 = &handles2[0];
        let orig_row0_h = h2.row_borders[0].bottom_pt - h2.row_borders[0].top_pt;
        let col0_mid_x = h2.table_rect.x0 + h2.col_widths_pt[0] * 0.5;
        let min_preview = preview_table_resize(
            h2,
            TableHandleKind::RowBorder {
                table_id: tbl_id,
                row_id: h2.row_borders[0].row_id,
                row_index: 0,
            },
            (col0_mid_x, h2.row_borders[0].top_pt + 3.0),
            false,
            18.0,
            false,
        )
        .expect("min row preview");
        assert!(
            matches!(min_preview, TableResizePreview::Row { height_pt, .. } if (height_pt - 12.0).abs() < 0.05)
        );
        let grow_preview = preview_table_resize(
            h2,
            TableHandleKind::RowBorder {
                table_id: tbl_id,
                row_id: h2.row_borders[0].row_id,
                row_index: 0,
            },
            (col0_mid_x, h2.row_borders[0].top_pt + 54.0),
            false,
            18.0,
            false,
        )
        .expect("grow row preview");
        assert!(commit_table_resize(session, h2, &grow_preview).unwrap());
        let grown = session.ensure_layout().unwrap().clone();
        assert!((first_table_box(&grown, 0).rows[0].rect.height() - 54.0).abs() < 0.25);
        assert!(session.undo().is_some());
        let undone = session.ensure_layout().unwrap().clone();
        assert!((first_table_box(&undone, 0).rows[0].rect.height() - orig_row0_h).abs() < 0.25);
    }

    fn assert_select_all_and_inline_inserts(
        session: &mut EditorSession,
        tbl_id: NodeId,
        page_h: f64,
    ) {
        let layout = session.ensure_layout().unwrap().clone();
        let handles =
            TableOverlayHandles::from_session_page(session, &layout, 0, (0.0, page_h), 1.0, None);
        let h = &handles[0];
        let doc_first_para = session.store().body().index().paragraphs()[0];
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: session.package().main_part_id().clone(),
                    paragraph_id: doc_first_para,
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        assert!(commit_table_select_all(session, h).unwrap());
        let ordered = session.ordered_selection();
        assert_eq!(Some(ordered.start.paragraph_id), h.first_para_id);
        assert_eq!(ordered.start.utf16_offset, 0);
        assert_eq!(Some(ordered.end.paragraph_id), h.last_para_id);
        assert_eq!(ordered.end.utf16_offset, h.last_para_utf16_len);
        assert_eq!(session.selection().table_cells().len(), 6);

        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: session.package().main_part_id().clone(),
                    paragraph_id: doc_first_para,
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        let prev_rows = xml_row_count(session, tbl_id);
        let prev_cols = xml_col_count(session, tbl_id);
        assert!(
            commit_table_insert(
                session,
                h,
                TableHandleKind::InsertRow {
                    table_id: tbl_id,
                    row_index: 1,
                }
            )
            .unwrap()
        );
        assert_eq!(xml_row_count(session, tbl_id), prev_rows + 1);
        assert!(session.undo().is_some());
        assert_eq!(xml_row_count(session, tbl_id), prev_rows);

        assert!(
            commit_table_insert(
                session,
                h,
                TableHandleKind::InsertColumn {
                    table_id: tbl_id,
                    col_index: 1,
                }
            )
            .unwrap()
        );
        assert_eq!(xml_col_count(session, tbl_id), prev_cols + 1);
        assert!(session.undo().is_some());
        assert_eq!(xml_col_count(session, tbl_id), prev_cols);
    }

    #[test]
    fn table_canvas_handles_hit_test_resize_columns_rows_select_all_and_insert_inline() {
        let mut session = setup_table_session(2, 3);
        let layout = session.ensure_layout().unwrap().clone();
        let page_h = layout.pages[0].height_pt;
        let tbl_id = first_table_box(&layout, 0).node_id;
        let handles =
            TableOverlayHandles::from_session_page(&session, &layout, 0, (0.0, page_h), 1.0, None);
        assert_eq!(handles.len(), 1);
        assert_eq!(handles[0].col_borders.len(), 3);
        assert_eq!(handles[0].row_borders.len(), 2);

        assert_basic_handle_hits(&handles, tbl_id, 1.0);
        assert_suppressed_modes(&mut session, &layout, &handles, page_h);
        assert_col_and_row_resize_with_undo(&mut session, tbl_id, page_h);
        assert_select_all_and_inline_inserts(&mut session, tbl_id, page_h);
    }

    #[test]
    fn table_canvas_handles_outer_border_locked_sdt_forms_header_and_nested() {
        // 1. Outer right border resize + single undo + nested table priority.
        let mut session = setup_table_session(2, 2);
        let layout0 = session.ensure_layout().unwrap().clone();
        let page_h = layout0.pages[0].height_pt;
        let outer_tbl_id = first_table_box(&layout0, 0).node_id;
        let handles0 =
            TableOverlayHandles::from_session_page(&session, &layout0, 0, (0.0, page_h), 1.0, None);
        let orig_w = xml_tbl_grid_widths_pt(&session, outer_tbl_id);
        let outer_preview = preview_table_resize(
            &handles0[0],
            TableHandleKind::ColumnBorder {
                table_id: outer_tbl_id,
                col_index: 1,
            },
            (
                handles0[0].col_borders[1].x_pt - 36.0,
                handles0[0].table_rect.y0 + 10.0,
            ),
            false,
            18.0,
            false,
        )
        .expect("outer preview");
        assert!(commit_table_resize(&mut session, &handles0[0], &outer_preview).unwrap());
        let after_outer = xml_tbl_grid_widths_pt(&session, outer_tbl_id);
        assert!((after_outer[0] - orig_w[0]).abs() < 0.1);
        assert!(after_outer[1] < orig_w[1] - 10.0 && after_outer[1] >= 18.0);
        assert!(session.undo().is_some());

        // Insert nested table inside cell 0 and verify nested table handles are emitted before outer table.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("table.insert").unwrap(),
                json!({ "rows": 2, "cols": 2 }),
            ))
            .unwrap();
        let nested_layout = session.ensure_layout().unwrap().clone();
        let nested_handles = TableOverlayHandles::from_session_page(
            &session,
            &nested_layout,
            0,
            (0.0, page_h),
            1.0,
            None,
        );
        assert_eq!(nested_handles.len(), 2);
        assert_ne!(nested_handles[0].table_id, outer_tbl_id);
        assert_eq!(nested_handles[1].table_id, outer_tbl_id);

        // 2. Header/Footer story scoping: header table active only when in HeaderFooter story.
        let mut hf_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        hf_session
            .execute_command(CommandRequest::new(
                CommandId::new("table.insert").unwrap(),
                json!({ "rows": 2, "cols": 2 }),
            ))
            .unwrap();
        let body_tbl_id = first_table_box(hf_session.ensure_layout().unwrap(), 0).node_id;
        hf_session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.headerFooter").unwrap(),
                json!({ "action": "create", "kind": "header", "type": "default" }),
            ))
            .unwrap();
        let main_id = hf_session.package().main_part_id().clone();
        let header_rel_id = hf_session
            .package()
            .relationships()
            .for_owner(Some(&main_id))
            .iter()
            .find(|r| r.rel_type == rocx_store::REL_TYPE_HEADER)
            .expect("header rel")
            .id
            .clone();
        let header_story = StoryScope::HeaderFooter {
            rel_id: header_rel_id,
        };
        hf_session
            .set_story_and_collapse(header_story.clone())
            .unwrap();
        hf_session
            .execute_command(CommandRequest::new(
                CommandId::new("table.insert").unwrap(),
                json!({ "rows": 2, "cols": 2 }),
            ))
            .unwrap();
        let hf_layout = hf_session.ensure_layout().unwrap().clone();
        let hf_handles = TableOverlayHandles::from_session_page(
            &hf_session,
            &hf_layout,
            0,
            (0.0, hf_layout.pages[0].height_pt),
            1.0,
            None,
        );
        assert_eq!(hf_handles.len(), 1);
        assert_ne!(hf_handles[0].table_id, body_tbl_id);

        // Back in Body -> only body table gets handles.
        hf_session.set_story_and_collapse(StoryScope::Body).unwrap();
        let body_only = TableOverlayHandles::from_session_page(
            &hf_session,
            &hf_layout,
            0,
            (0.0, hf_layout.pages[0].height_pt),
            1.0,
            None,
        );
        assert_eq!(body_only.len(), 1);
        assert_eq!(body_only[0].table_id, body_tbl_id);

        // 3. Forms protection & locked SDT suppress target table handles.
        hf_session
            .execute_command(CommandRequest::new(
                CommandId::new("review.setDocumentProtection").unwrap(),
                json!({ "edit": "forms", "enforced": true }),
            ))
            .unwrap();
        assert!(
            TableOverlayHandles::from_session_page(
                &hf_session,
                &hf_layout,
                0,
                (0.0, hf_layout.pages[0].height_pt),
                1.0,
                None
            )
            .is_empty()
        );

        let mut sdt_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        sdt_session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.contentControl").unwrap(),
                json!({ "kind": "richText", "lock": "contentLocked" }),
            ))
            .unwrap();
        let sdt_id = sdt_session.selection().selected_sdt().expect("sdt");
        // Inject a table inside the locked SDT via store directly to verify lock suppression.
        let sdt_elem = find_element_in_part(sdt_session.package().main_part(), sdt_id).unwrap();
        let mut sdt_inner_p = None;
        let sdt_content = sdt_elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("sdtContent"))
            .unwrap();
        for ch in &sdt_content.children {
            if let Some(el) = ch.as_element().filter(|e| e.kind == NodeKind::Paragraph) {
                sdt_inner_p = Some(el.id);
            }
        }
        if let Some(anchor_p) = sdt_inner_p {
            sdt_session
                .store_mut()
                .transact_story(
                    StoryScope::Body,
                    [rocx_store::TreeDocOp::InsertTable {
                        anchor_block_id: anchor_p,
                        insert_after: true,
                        rows: 2,
                        cols: 2,
                        column_widths_twips: None,
                        style_id: None,
                    }],
                    rocx_store::TransactionOptions::interactive(),
                )
                .unwrap();
            let sdt_layout = sdt_session.ensure_layout().unwrap().clone();
            assert!(
                TableOverlayHandles::from_session_page(
                    &sdt_session,
                    &sdt_layout,
                    0,
                    (0.0, sdt_layout.pages[0].height_pt),
                    1.0,
                    None
                )
                .is_empty()
            );
        }
    }

    #[test]
    fn table_canvas_handles_respect_merged_cell_dividers_snap_crop_and_hide_whitespace() {
        let mut session = setup_table_session(2, 3);
        let layout0 = session.ensure_layout().unwrap().clone();
        let tbl0 = first_table_box(&layout0, 0);
        let tbl_id = tbl0.node_id;
        // Horizontally merge (0, 0) & (0, 1).
        let c00 = tbl0.rows[0].cells[0].node_id;
        let c01 = tbl0.rows[0].cells[1].node_id;
        session
            .execute_command(CommandRequest::new(
                CommandId::new("table.mergeCells").unwrap(),
                json!({ "tableId": tbl_id.0, "cellIds": [c00.0, c01.0] }),
            ))
            .unwrap();
        // Vertically merge (0, 2) & (1, 2).
        let layout1 = session.ensure_layout().unwrap().clone();
        let tbl1 = first_table_box(&layout1, 0);
        let c02 = tbl1.rows[0].cells[1].node_id;
        let c12 = tbl1.rows[1].cells[2].node_id;
        session
            .execute_command(CommandRequest::new(
                CommandId::new("table.mergeCells").unwrap(),
                json!({ "tableId": tbl_id.0, "cellIds": [c02.0, c12.0] }),
            ))
            .unwrap();

        let layout = session.ensure_layout().unwrap().clone();
        let page = &layout.pages[0];
        let handles = TableOverlayHandles::from_session_page(
            &session,
            &layout,
            0,
            (0.0, page.height_pt),
            1.0,
            None,
        );
        let h = &handles[0];

        // Divider between col 0 and col 1 must NOT hit in Row 0 (merged horizontally), MUST hit in Row 1!
        let col0_x = h.col_borders[0].x_pt;
        let row0_mid_y = (h.row_borders[0].top_pt + h.row_borders[0].bottom_pt) * 0.5;
        let row1_mid_y = (h.row_borders[1].top_pt + h.row_borders[1].bottom_pt) * 0.5;
        assert_eq!(
            hit_test_table_handle(&handles, 0, (col0_x, row0_mid_y), 1.0, false),
            None
        );
        assert_eq!(
            hit_test_table_handle(&handles, 0, (col0_x, row1_mid_y), 1.0, false),
            Some(TableHandleKind::ColumnBorder {
                table_id: tbl_id,
                col_index: 0,
            })
        );

        // Row 0 bottom border must NOT hit inside col 2 (merged vertically), MUST hit inside col 0!
        let row0_y = h.row_borders[0].bottom_pt;
        let col2_mid_x = h.col_borders[1].x_pt + h.col_widths_pt[2] * 0.5;
        let col0_mid_x = h.table_rect.x0 + h.col_widths_pt[0] * 0.5;
        assert_eq!(
            hit_test_table_handle(&handles, 0, (col2_mid_x, row0_y), 1.0, false),
            None
        );
        assert_eq!(
            hit_test_table_handle(&handles, 0, (col0_mid_x, row0_y), 1.0, false),
            Some(TableHandleKind::RowBorder {
                table_id: tbl_id,
                row_id: h.row_borders[0].row_id,
                row_index: 0,
            })
        );

        // Snap-to-Grid & Alt bypass.
        let snapped = preview_table_resize(
            h,
            TableHandleKind::ColumnBorder {
                table_id: tbl_id,
                col_index: 0,
            },
            (h.grid_origin_pt.0 + 47.0, row1_mid_y),
            true,
            18.0,
            false,
        )
        .expect("snapped");
        match snapped {
            TableResizePreview::Column { guide_x_pt, .. } => {
                assert!((guide_x_pt - (h.grid_origin_pt.0 + 54.0)).abs() < 0.05);
            }
            TableResizePreview::Row { .. } => panic!("expected Column"),
        }
        let alt_unsnapped = preview_table_resize(
            h,
            TableHandleKind::ColumnBorder {
                table_id: tbl_id,
                col_index: 0,
            },
            (h.grid_origin_pt.0 + 47.0, row1_mid_y),
            true,
            18.0,
            true,
        )
        .expect("alt unsnapped");
        match alt_unsnapped {
            TableResizePreview::Column { guide_x_pt, .. } => {
                assert!((guide_x_pt - (h.grid_origin_pt.0 + 47.0)).abs() < 0.05);
            }
            TableResizePreview::Row { .. } => panic!("expected Column"),
        }

        // Overlapping image crop mode suppression.
        let suppressed = TableOverlayHandles::from_session_page(
            &session,
            &layout,
            0,
            (0.0, page.height_pt),
            1.0,
            Some((0, h.table_rect)),
        );
        assert!(suppressed.is_empty());

        // Hide Whitespace band clamping keeps Select-All grip & top '+' inside visible band.
        let tbl_top = h.table_rect.y0;
        let hw_handles = TableOverlayHandles::from_session_page(
            &session,
            &layout,
            0,
            (tbl_top, h.table_rect.y1),
            1.0,
            None,
        );
        assert_eq!(hw_handles.len(), 1);
        assert!(hw_handles[0].select_all_rect_pt.y0 >= tbl_top - 1e-6);
        assert!(hw_handles[0].col_inserters[0].rect_pt.y0 >= tbl_top - 1e-6);
    }

    #[test]
    fn table_canvas_handles_edge_hover_away_from_corner_and_multipage_pill_page() {
        let mut session = setup_table_session(4, 4);
        let layout = session.ensure_layout().unwrap().clone();
        let page_h = layout.pages[0].height_pt;
        let tbl_id = first_table_box(&layout, 0).node_id;
        for r in 0..4 {
            let row_id = first_table_box(&layout, 0).rows[r].node_id;
            session
                .execute_command(CommandRequest::new(
                    CommandId::new("table.rowHeight").unwrap(),
                    json!({ "rowId": row_id.0, "heightPt": 36.0, "rule": "exact" }),
                ))
                .unwrap();
        }
        let layout = session.ensure_layout().unwrap().clone();
        let handles =
            TableOverlayHandles::from_session_page(&session, &layout, 0, (0.0, page_h), 1.0, None);
        let h = &handles[0];

        // Hover inside left edge at row 3 boundary (x = x0 + 8 -> outside pill circle, near_top == false).
        let row3_y = h.row_borders[2].bottom_pt;
        assert!(row3_y - h.table_rect.y0 > TABLE_HOVER_MARGIN_PX + 10.0);
        assert_eq!(
            hovered_table_and_inserter(&handles, 0, (h.table_rect.x0 + 8.0, row3_y), 1.0),
            Some((
                tbl_id,
                Some(TableHandleKind::InsertRow {
                    table_id: tbl_id,
                    row_index: 3,
                })
            ))
        );

        // Hover inside top edge at col 3 boundary (y = y0 + 8 -> outside pill circle, near_left == false).
        let col3_x = h.col_borders[2].x_pt;
        assert!(col3_x - h.table_rect.x0 > TABLE_HOVER_MARGIN_PX + 10.0);
        assert_eq!(
            hovered_table_and_inserter(&handles, 0, (col3_x, h.table_rect.y0 + 8.0), 1.0),
            Some((
                tbl_id,
                Some(TableHandleKind::InsertColumn {
                    table_id: tbl_id,
                    col_index: 3,
                })
            ))
        );

        // Multi-page split table: hovering a pill on page 1 must resolve page 1's pill, not page 0's.
        let mut mp_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        mp_session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Intro above split table" }),
            ))
            .unwrap();
        mp_session
            .execute_command(CommandRequest::new(
                CommandId::new("table.insert").unwrap(),
                json!({ "rows": 24, "cols": 2 }),
            ))
            .unwrap();
        let mp_layout0 = mp_session.ensure_layout().unwrap().clone();
        let mp_tbl_id = first_table_box(&mp_layout0, 0).node_id;
        for row in first_table_box(&mp_layout0, 0).rows.iter() {
            mp_session
                .execute_command(CommandRequest::new(
                    CommandId::new("table.rowHeight").unwrap(),
                    json!({ "rowId": row.node_id.0, "heightPt": 48.0, "rule": "exact" }),
                ))
                .unwrap();
        }
        let mp_layout = mp_session.ensure_layout().unwrap().clone();
        assert!(
            mp_layout.pages.len() >= 2,
            "expected multi-page split table"
        );
        let band_map: BTreeMap<usize, (f64, f64)> = mp_layout
            .pages
            .iter()
            .map(|p| (p.page_index, (0.0, p.height_pt)))
            .collect();
        let mp_handles =
            extract_visible_table_handles(&mp_session, &mp_layout, &[0, 1], &band_map, 1.0, None);
        assert_eq!(mp_handles.len(), 2);
        assert!((mp_handles[0].table_rect.y0 - mp_handles[1].table_rect.y0).abs() > 5.0);

        let col_kind = TableHandleKind::InsertColumn {
            table_id: mp_tbl_id,
            col_index: 1,
        };
        let p1_expected_pill = mp_handles[1].col_inserters[1];
        let p1_resolved = hovered_pill_for_table_handle(&mp_handles, 1, col_kind)
            .expect("page 1 column inserter pill");
        assert!(
            (p1_resolved.center_pt.1 - p1_expected_pill.center_pt.1).abs() < 1e-6,
            "expected page 1 pill y={}, got y={}",
            p1_expected_pill.center_pt.1,
            p1_resolved.center_pt.1
        );
    }
}
