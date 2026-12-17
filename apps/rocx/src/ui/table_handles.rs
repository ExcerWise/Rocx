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

mod table;
use self::table::{active_story_part_id, can_edit_target_table, collect_page_tables};
pub use self::table::{
    active_table_id_in_layout, commit_table_insert, commit_table_resize, commit_table_select_all,
    extract_visible_table_handles, hit_test_table_handle, hovered_pill_for_table_handle,
    hovered_table_and_inserter, is_table_handles_suppressed, preview_table_resize,
};

mod nearest_edge_inserter;
use self::nearest_edge_inserter::{
    build_col_inserters, build_col_x_edges, build_column_borders, build_row_borders,
    build_row_inserters, extract_xml_table_meta, hit_test_single_table, nearest_edge_inserter,
    point_in_rect, rects_overlap_with_margin, resolve_table_column_widths,
};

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

#[cfg(test)]
mod tests;
