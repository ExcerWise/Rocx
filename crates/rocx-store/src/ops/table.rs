//! Table grid, merge/split, sizing, borders, shading, and alignment operations.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use rocx_contracts::{NodeId, PartId, TableSortDirection, TableSortType, TextTableSeparator};
use serde::{Deserialize, Serialize};

use crate::errors::StoreRejection;
use crate::ops::formatting::{
    BorderAttrsInput, build_border_elem, sort_property_children, validate_border_attrs,
};
use crate::ops::section::{governing_content_width_twips, upsert_wml_attr};
use crate::ops::text::{contains_section_mark, is_story_root_elem};
use crate::ops::{
    AppliedOpSummary, ImpactClass, MAX_PAGE_SIZE_TWIPS, MAX_TWIPS_SIGNED, TreeDocOp, WmlBuilder,
    ancestor_sdt_lock, clone_subtree_fresh_ids, collect_subtree_ids, commit_part_to_package,
    find_element_indexed, find_ppr, replace_element_in_part, subtree_has_locked_sdt,
    subtree_has_revision_markup, validate_non_empty_xml,
};
use crate::package::OoxmlPackage;
use crate::revision_view::project_final_paragraph_text;
use crate::table_formula::collect_cell_text;
use crate::tree::{NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPart, PartIndex};
use crate::xml_util::{is_valid_xml_text, parse_i32_bytes};

const DEFAULT_COL_WIDTH_TWIPS: i32 = 2_400;
const MAX_TABLE_COLS: usize = 63;
const MAX_TABLE_ROWS: usize = 4_096;
const MAX_TABLE_CELLS: usize = 10_000;
const MAX_TABLE_MATRIX_COLS: usize = 1_024;
const MAX_TABLE_MATRIX_SLOTS: usize = 262_144;
const MAX_SPLIT_DIM: usize = 64;

/// Horizontal table alignment (`ST_JcTable`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TableAlignment {
    /// Left-aligned table.
    #[default]
    Left,
    /// Center-aligned table.
    Center,
    /// Right-aligned table.
    Right,
}

impl TableAlignment {
    /// Returns the OOXML `w:val` token for table alignment.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
        }
    }
}

/// Table row height rule (`ST_HeightRule`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TableRowHeightRule {
    /// Row height expands if content overflows (`atLeast`).
    #[default]
    AtLeast,
    /// Fixed exact row height (`exact`).
    Exact,
    /// Automatic height (`auto`).
    Auto,
}

impl TableRowHeightRule {
    /// Returns the OOXML `w:hRule` token for row height sizing.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::AtLeast => "atLeast",
            Self::Exact => "exact",
            Self::Auto => "auto",
        }
    }
}

/// Vertical cell alignment (`ST_VerticalJc`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TableCellVerticalAlignment {
    /// Top-aligned cell content.
    #[default]
    Top,
    /// Vertically centered cell content.
    Center,
    /// Bottom-aligned cell content.
    Bottom,
}

impl TableCellVerticalAlignment {
    /// Returns the OOXML `w:val` token for cell vertical alignment.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Center => "center",
            Self::Bottom => "bottom",
        }
    }
}

/// Unit of width stored in `w:tblW` or `w:tcW` (`dxa`, `pct`, `auto`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TableWidthUnit {
    /// Automatic width (`auto`).
    Auto,
    /// Fixed width in twips (`dxa`, default).
    #[default]
    Dxa,
    /// Percentage width in fiftieths of a percent (`pct`, e.g. `5000` = `100%`).
    Pct,
}

impl TableWidthUnit {
    /// Returns the OOXML `w:type` token for table/cell widths.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Dxa => "dxa",
            Self::Pct => "pct",
        }
    }
}

/// Paragraph horizontal alignment applied across table rows, columns, or cells (`w:pPr/w:jc`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TableCellHorizontalAlignment {
    /// Left-aligned paragraphs (`left`).
    #[default]
    Left,
    /// Center-aligned paragraphs (`center`).
    Center,
    /// Right-aligned paragraphs (`right`).
    Right,
    /// Justified paragraphs (`both`).
    Both,
}

impl TableCellHorizontalAlignment {
    /// Returns the OOXML `w:val` token for paragraph horizontal justification.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
            Self::Both => "both",
        }
    }
}

/// Conditional table style look toggles (`w:tblLook`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableLookSpec {
    pub first_row: bool,
    pub last_row: bool,
    pub first_column: bool,
    pub last_column: bool,
    pub no_h_band: bool,
    pub no_v_band: bool,
}

impl TableLookSpec {
    /// Encodes OOXML `w:val` 4-hex bitmask matching Word (`0x0020..0x0400`).
    #[must_use]
    pub fn to_wml_val_hex(self) -> String {
        let mut mask = 0_u16;
        if self.first_row {
            mask |= 0x0020;
        }
        if self.last_row {
            mask |= 0x0040;
        }
        if self.first_column {
            mask |= 0x0080;
        }
        if self.last_column {
            mask |= 0x0100;
        }
        if self.no_h_band {
            mask |= 0x0200;
        }
        if self.no_v_band {
            mask |= 0x0400;
        }
        format!("{mask:04X}")
    }
}

/// Per-edge cell padding specification in twips (`w:tblCellMar` / `w:tcMar`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableCellMarginsSpec {
    pub top: Option<u32>,
    pub bottom: Option<u32>,
    pub left: Option<u32>,
    pub right: Option<u32>,
}

/// Floating table positioning specification (`w:tblpPr` + `w:tblOverlap`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableFloatingPositionSpec {
    pub horz_anchor: Option<String>,
    pub vert_anchor: Option<String>,
    pub tblp_x: Option<i32>,
    pub tblp_y: Option<i32>,
    pub tblp_x_spec: Option<String>,
    pub tblp_y_spec: Option<String>,
    pub left_from_text: Option<u32>,
    pub right_from_text: Option<u32>,
    pub top_from_text: Option<u32>,
    pub bottom_from_text: Option<u32>,
    pub overlap: Option<String>,
}

/// Border edge inside `w:tblBorders` or `w:tcBorders`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TableBorderEdge {
    /// Top border edge.
    Top,
    /// Left border edge.
    Left,
    /// Bottom border edge.
    Bottom,
    /// Right border edge.
    Right,
    /// Inside horizontal border edge.
    InsideH,
    /// Inside vertical border edge.
    InsideV,
    /// Top-left to bottom-right diagonal border (cell borders only).
    Tl2Br,
    /// Top-right to bottom-left diagonal border (cell borders only).
    Tr2Bl,
}

impl TableBorderEdge {
    /// Canonical `CT_TblBorders` child order.
    pub const TBL_ORDER: [Self; 6] = [
        Self::Top,
        Self::Left,
        Self::Bottom,
        Self::Right,
        Self::InsideH,
        Self::InsideV,
    ];

    /// Canonical `CT_TcBorders` child order.
    pub const TC_ORDER: [Self; 8] = [
        Self::Top,
        Self::Left,
        Self::Bottom,
        Self::Right,
        Self::InsideH,
        Self::InsideV,
        Self::Tl2Br,
        Self::Tr2Bl,
    ];

    /// Returns the WML element local name for this table/cell border edge.
    #[must_use]
    pub const fn as_wml_local(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Left => "left",
            Self::Bottom => "bottom",
            Self::Right => "right",
            Self::InsideH => "insideH",
            Self::InsideV => "insideV",
            Self::Tl2Br => "tl2br",
            Self::Tr2Bl => "tr2bl",
        }
    }
}

/// One border edge write for `w:tblBorders` or `w:tcBorders` (`CT_Border`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TableBorderWrite {
    /// Border edge side.
    pub edge: TableBorderEdge,
    /// `w:val` border style (for example `single`, `double`, `none`).
    pub val: String,
    /// Optional width in eighths of a point (`w:sz`).
    pub size_eighths_pt: Option<u32>,
    /// Optional spacing offset in points (`w:space`).
    pub space_pt: Option<u32>,
    /// Optional `w:color` hex RGB or `auto`.
    pub color: Option<String>,
    /// Optional `w:themeColor`.
    pub theme_color: Option<String>,
    /// Optional `w:themeTint`.
    pub theme_tint: Option<String>,
    /// Optional `w:themeShade`.
    pub theme_shade: Option<String>,
    /// Optional `w:shadow` flag.
    pub shadow: Option<bool>,
    /// Optional `w:frame` flag.
    pub frame: Option<bool>,
}

impl TableBorderWrite {
    /// Constructs a table/cell border edge write with required edge and `w:val` style.
    #[must_use]
    pub fn new(edge: TableBorderEdge, val: impl Into<String>) -> Self {
        Self {
            edge,
            val: val.into(),
            size_eighths_pt: None,
            space_pt: None,
            color: None,
            theme_color: None,
            theme_tint: None,
            theme_shade: None,
            shadow: None,
            frame: None,
        }
    }
}

/// One sort criterion targeting a logical table column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TableSortKey {
    /// Zero-based logical column index in the table grid.
    pub column_index: usize,
    /// Value comparison type (`Text`, `Number`, `Date`).
    pub sort_type: TableSortType,
    /// Sort ordering direction (`Ascending`, `Descending`).
    pub direction: TableSortDirection,
}

/// Multi-key table row sorting specification (`1..=3` keys).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TableSortSpec {
    /// Ordered sort keys (primary, secondary, tertiary).
    pub keys: Vec<TableSortKey>,
    /// Whether row 0 is treated as a pinned header row even without `<w:tblHeader/>`.
    pub has_header_row: bool,
    /// Whether text comparisons distinguish uppercase from lowercase.
    pub case_sensitive: bool,
}

impl TableSortSpec {
    /// Validates that `keys` contains between `1` and `3` entries.
    pub fn validate(&self) -> Result<(), StoreRejection> {
        if self.keys.is_empty() || self.keys.len() > 3 {
            return Err(StoreRejection::InvalidArgs(
                "table sort spec must have 1..=3 keys".to_owned(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VMergeKind {
    Restart,
    Continue,
}

#[derive(Debug, Clone)]
pub(crate) struct CellPlacement {
    pub(crate) row_idx: usize,
    pub(crate) physical_idx: usize,
    pub(crate) col_start: usize,
    pub(crate) col_span: usize,
    pub(crate) vmerge: Option<VMergeKind>,
    pub(crate) anchor_row: usize,
    pub(crate) anchor_cell_id: NodeId,
    pub(crate) elem: Arc<OoxmlElement>,
}

#[derive(Debug, Clone)]
pub(crate) struct RowInfo {
    pub(crate) child_index: usize,
    pub(crate) elem: Arc<OoxmlElement>,
    pub(crate) cells: Vec<CellPlacement>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct GridSlot {
    pub(crate) anchor_row: usize,
    pub(crate) anchor_col_start: usize,
    pub(crate) anchor_col_span: usize,
    pub(crate) anchor_cell_id: NodeId,
    pub(crate) physical_idx: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct TableMatrix {
    pub(crate) rows: Vec<RowInfo>,
    pub(crate) grid_widths: Vec<i32>,
    pub(crate) num_cols: usize,
    pub(crate) slots: Vec<Vec<Option<GridSlot>>>,
}

mod table_operations;
use self::table_operations::{
    apply_insert_table, apply_insert_table_row, cell_grid_span, cell_vmerge, default_table_borders,
    default_tbl_look, read_grid_widths, row_grid_before, row_has_tbl_header, validate_col_widths,
};
pub(crate) use self::table_operations::{
    build_empty_cell, clone_row_for_insert, enclosing_table_id, find_tbl_grid, find_tbl_pr,
    find_tc_pr, find_tr_pr, is_valid_block_container, replace_tbl_grid, require_table_editable,
    sum_grid_width, update_tbl_pr, update_tc_pr, update_tr_pr, with_tc_w_and_span,
};

mod merge_table_cells;
use self::merge_table_cells::{
    apply_delete_table_column, apply_delete_table_row, apply_insert_table_column,
    apply_merge_table_cells,
};
pub(crate) use self::merge_table_cells::{
    cell_blocks, is_meaningful_cell_block, remove_rows_from_table, repair_vmerge_for_deleted_row,
    validate_merge_rectangle,
};

mod split_table_cell;
use self::split_table_cell::{
    apply_set_table_column_widths, apply_set_table_properties, apply_set_table_row_height,
    apply_split_table_cell,
};
pub(crate) use self::split_table_cell::{
    build_borders_container, mutate_tbl_pr_for_args, replace_cells_in_tr, validate_table_borders,
    validate_table_props_args,
};

mod append_tbl_pr;
pub(crate) use self::append_tbl_pr::normalize_hex_fill;
use self::append_tbl_pr::{
    apply_set_table_bidi_visual, apply_set_table_cell_borders, apply_set_table_cell_fill,
    apply_set_table_look_and_options, build_cell_margins_elem, build_width_elem,
    update_cell_paragraphs_h_align, validate_and_mutate_cells, validate_margins_spec,
    validate_table_width, with_tc_v_align,
};

mod mutate_row_element;
use self::mutate_row_element::{
    apply_set_table_cell_properties, apply_set_table_cell_vertical_alignment,
    apply_set_table_column_properties, apply_set_table_row_properties, apply_sort_table_rows,
};
pub(crate) use self::mutate_row_element::{
    mutate_row_element_props, mutate_single_cell_props, validate_cell_props_args,
    validate_row_props_args,
};

mod table_op;
pub(crate) use self::table_op::apply_table_op;

impl TableMatrix {
    pub(crate) fn from_table(tbl: &OoxmlElement) -> Result<Self, StoreRejection> {
        let mut grid_widths = read_grid_widths(tbl);
        let mut rows = Vec::new();
        let mut max_col_end = grid_widths.len();

        for (child_index, child) in tbl.children.iter().enumerate() {
            let Some(tr) = child.as_element() else {
                continue;
            };
            if tr.kind != NodeKind::TableRow {
                continue;
            }
            let row_idx = rows.len();
            let mut col = row_grid_before(tr);
            let mut cells = Vec::new();
            for tr_child in &tr.children {
                let Some(tc) = tr_child.as_element() else {
                    continue;
                };
                if tc.kind != NodeKind::TableCell {
                    continue;
                }
                let span = cell_grid_span(tc);
                let vmerge = cell_vmerge(tc);
                let physical_idx = cells.len();
                cells.push(CellPlacement {
                    row_idx,
                    physical_idx,
                    col_start: col,
                    col_span: span,
                    vmerge,
                    anchor_row: row_idx,
                    anchor_cell_id: tc.id,
                    elem: Arc::clone(tc),
                });
                col = col.saturating_add(span);
            }
            max_col_end = max_col_end.max(col);
            rows.push(RowInfo {
                child_index,
                elem: Arc::clone(tr),
                cells,
            });
        }

        if rows.is_empty() {
            return Err(StoreRejection::InvalidOperation(
                "table contains no rows".to_owned(),
            ));
        }

        let num_cols = max_col_end.max(1);
        if num_cols > MAX_TABLE_MATRIX_COLS {
            return Err(StoreRejection::InvalidOperation(format!(
                "table column count {num_cols} exceeds maximum {MAX_TABLE_MATRIX_COLS}"
            )));
        }
        if rows
            .len()
            .checked_mul(num_cols)
            .is_none_or(|total| total > MAX_TABLE_MATRIX_SLOTS)
        {
            return Err(StoreRejection::InvalidOperation(format!(
                "table grid size {}x{num_cols} exceeds maximum {MAX_TABLE_MATRIX_SLOTS} slots",
                rows.len()
            )));
        }
        while grid_widths.len() < num_cols {
            grid_widths.push(DEFAULT_COL_WIDTH_TWIPS);
        }

        let mut slots: Vec<Vec<Option<GridSlot>>> = vec![vec![None; num_cols]; rows.len()];
        for r in 0..rows.len() {
            let mut updated_cells = rows[r].cells.clone();
            for cell in &mut updated_cells {
                let mut anchor_row = r;
                let mut anchor_id = cell.elem.id;
                let mut anchor_col_start = cell.col_start;
                let mut anchor_col_span = cell.col_span;

                if cell.vmerge == Some(VMergeKind::Continue)
                    && r > 0
                    && let Some(above) = slots[r - 1].get(cell.col_start).copied().flatten()
                {
                    let same_span = above.anchor_col_start == cell.col_start
                        && above.anchor_col_span == cell.col_span;
                    let all_cols_match = same_span
                        && (cell.col_start..cell.col_start + cell.col_span).all(|c| {
                            slots[r - 1]
                                .get(c)
                                .copied()
                                .flatten()
                                .is_some_and(|s| s.anchor_cell_id == above.anchor_cell_id)
                        });
                    if all_cols_match {
                        anchor_row = above.anchor_row;
                        anchor_id = above.anchor_cell_id;
                        anchor_col_start = above.anchor_col_start;
                        anchor_col_span = above.anchor_col_span;
                    }
                }

                cell.anchor_row = anchor_row;
                cell.anchor_cell_id = anchor_id;
                let slot = GridSlot {
                    anchor_row,
                    anchor_col_start,
                    anchor_col_span,
                    anchor_cell_id: anchor_id,
                    physical_idx: cell.physical_idx,
                };
                for slot_ref in slots[r].iter_mut().skip(cell.col_start).take(cell.col_span) {
                    *slot_ref = Some(slot);
                }
            }
            rows[r].cells = updated_cells;
        }

        Ok(Self {
            rows,
            grid_widths,
            num_cols,
            slots,
        })
    }

    pub(crate) fn cell_row_span(
        &self,
        anchor_row: usize,
        col_start: usize,
        anchor_cell_id: NodeId,
    ) -> usize {
        let mut span = 1usize;
        while anchor_row + span < self.rows.len() {
            let next_row = anchor_row + span;
            if self.slots[next_row]
                .get(col_start)
                .copied()
                .flatten()
                .is_some_and(|s| s.anchor_cell_id == anchor_cell_id)
            {
                span += 1;
            } else {
                break;
            }
        }
        span
    }

    pub(crate) fn find_cell(&self, cell_id: NodeId) -> Option<&CellPlacement> {
        for row in &self.rows {
            for cell in &row.cells {
                if cell.elem.id == cell_id {
                    return Some(cell);
                }
            }
        }
        None
    }
}

struct InsertTableArgs<'a> {
    anchor_block_id: NodeId,
    insert_after: bool,
    rows: usize,
    cols: usize,
    column_widths_twips: Option<&'a [i32]>,
    style_id: Option<&'a str>,
}

pub(crate) struct MergeRect {
    pub(crate) min_r: usize,
    pub(crate) max_r: usize,
    pub(crate) min_c: usize,
    pub(crate) max_c: usize,
    pub(crate) selected_anchors: HashSet<NodeId>,
}

struct CellSplitContext<'a> {
    c0: usize,
    cur_col_span: usize,
    target_cols: usize,
    sub_col_span: usize,
    new_widths: &'a [i32],
    anchor_cell: &'a OoxmlElement,
}

/// Tracked table property update payload (`SetTablePropertiesTracked`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TrackedTablePropertiesSpec {
    /// Optional update to `w:tblStyle` (`Some(None)` clears, `Some(Some(s))` sets, `None` keeps).
    pub style_id: Option<Option<String>>,
    /// Optional update to `w:jc` (`Some(None)` clears, `Some(Some(a))` sets, `None` keeps).
    pub alignment: Option<Option<TableAlignment>>,
    /// Optional update to `w:tblW` in twips (`Some(None)` resets to `auto`, `Some(Some(w))` sets `dxa`).
    pub width_twips: Option<Option<i32>>,
    /// Optional replacement `w:tblBorders` edges (`Some(vec![])` clears borders).
    pub borders: Option<Vec<TableBorderWrite>>,
    /// Optional number of leading rows marked `<w:tblHeader/>`.
    pub header_row_count: Option<usize>,
}

/// Tracked table row property update payload (`SetTableRowPropertiesTracked`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TrackedTableRowPropertiesSpec {
    /// Optional row height (`Some(None)` clears `<w:trHeight>`).
    pub height_twips: Option<Option<i32>>,
    /// Optional row height rule (`atLeast`, `exact`, `auto`).
    pub height_rule: Option<TableRowHeightRule>,
    /// Optional `<w:cantSplit/>` flag.
    pub cant_split: Option<bool>,
    /// Optional `<w:tblHeader/>` flag.
    pub is_header: Option<bool>,
    /// Optional row alignment (`<w:trPr><w:jc>`; `Some(None)` removes).
    pub row_alignment: Option<Option<TableAlignment>>,
    /// Optional horizontal alignment applied to cell paragraphs.
    pub cell_h_align: Option<TableCellHorizontalAlignment>,
    /// Optional vertical alignment applied to cells in target rows.
    pub cell_v_align: Option<Option<TableCellVerticalAlignment>>,
}

/// Tracked table cell property update payload (`SetTableCellPropertiesTracked`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TrackedTableCellPropertiesSpec {
    /// Optional cell preferred width (`val`, `unit`) written to `<w:tcW>`.
    pub width: Option<(i32, TableWidthUnit)>,
    /// Optional cell margins (`Some(None)` clears `<w:tcMar>`).
    pub margins: Option<Option<TableCellMarginsSpec>>,
    /// Optional text wrapping (`Some(false)` sets `<w:noWrap/>`; `Some(true)` removes `<w:noWrap/>`).
    pub wrap_text: Option<bool>,
    /// Optional vertical alignment (`Some(None)` clears `<w:vAlign>`).
    pub v_align: Option<Option<TableCellVerticalAlignment>>,
    /// Optional horizontal alignment applied to paragraphs inside each target cell.
    pub h_align: Option<TableCellHorizontalAlignment>,
}

pub(crate) struct TablePropsArgs<'a> {
    pub(crate) table_id: NodeId,
    pub(crate) style_id: Option<&'a Option<String>>,
    pub(crate) alignment: Option<Option<TableAlignment>>,
    pub(crate) width_twips: Option<Option<i32>>,
    pub(crate) borders: Option<&'a [TableBorderWrite]>,
    pub(crate) header_row_count: Option<usize>,
}

struct SetTableLookArgs<'a> {
    table_id: NodeId,
    look: Option<TableLookSpec>,
    auto_fit: Option<bool>,
    width: Option<(i32, TableWidthUnit)>,
    indent_twips: Option<i32>,
    default_cell_margins: Option<TableCellMarginsSpec>,
    cell_spacing_twips: Option<Option<u32>>,
    floating_position: Option<&'a Option<TableFloatingPositionSpec>>,
    caption: Option<&'a Option<String>>,
    description: Option<&'a Option<String>>,
}

pub(crate) struct SetTableRowPropsArgs<'a> {
    pub(crate) row_ids: &'a [NodeId],
    pub(crate) height_twips: Option<Option<i32>>,
    pub(crate) height_rule: Option<TableRowHeightRule>,
    pub(crate) cant_split: Option<bool>,
    pub(crate) is_header: Option<bool>,
    pub(crate) row_alignment: Option<Option<TableAlignment>>,
    pub(crate) cell_h_align: Option<TableCellHorizontalAlignment>,
    pub(crate) cell_v_align: Option<Option<TableCellVerticalAlignment>>,
}

struct SetTableColumnPropsArgs {
    table_id: NodeId,
    col_index: usize,
    width: Option<(i32, TableWidthUnit)>,
    cell_h_align: Option<TableCellHorizontalAlignment>,
    cell_v_align: Option<Option<TableCellVerticalAlignment>>,
}

pub(crate) struct SetTableCellPropsArgs<'a> {
    pub(crate) cell_ids: &'a [NodeId],
    pub(crate) width: Option<(i32, TableWidthUnit)>,
    pub(crate) margins: Option<Option<TableCellMarginsSpec>>,
    pub(crate) wrap_text: Option<bool>,
    pub(crate) v_align: Option<Option<TableCellVerticalAlignment>>,
    pub(crate) h_align: Option<TableCellHorizontalAlignment>,
}

enum SortKeyValue {
    Text {
        raw: String,
        folded: String,
    },
    Number {
        parsed: Option<f64>,
        raw: String,
        folded: String,
    },
    Date {
        parsed: Option<(i32, u8, u8)>,
        raw: String,
        folded: String,
    },
}

#[cfg(test)]
mod tests;
