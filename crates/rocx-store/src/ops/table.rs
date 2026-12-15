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

pub(crate) fn find_wml_child<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a Arc<OoxmlElement>> {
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

fn cell_grid_span(tc: &OoxmlElement) -> usize {
    find_tc_pr(tc)
        .and_then(|pr| find_wml_child(pr, "gridSpan"))
        .and_then(|gs| gs.wml_attr("val"))
        .and_then(|v| parse_i32_bytes(v.as_bytes()))
        .map_or(1, |n| usize::try_from(n.clamp(1, 1024)).unwrap_or(1))
}

fn cell_vmerge(tc: &OoxmlElement) -> Option<VMergeKind> {
    let vm = find_tc_pr(tc).and_then(|pr| find_wml_child(pr, "vMerge"))?;
    match vm.wml_attr("val") {
        Some("restart") => Some(VMergeKind::Restart),
        _ => Some(VMergeKind::Continue),
    }
}

fn row_grid_before(tr: &OoxmlElement) -> usize {
    find_tr_pr(tr)
        .and_then(|pr| find_wml_child(pr, "gridBefore"))
        .and_then(|gb| gb.wml_attr("val"))
        .and_then(|v| parse_i32_bytes(v.as_bytes()))
        .map_or(0, |n| usize::try_from(n.clamp(0, 1024)).unwrap_or(0))
}

fn row_has_tbl_header(tr: &OoxmlElement) -> bool {
    find_tr_pr(tr)
        .and_then(|pr| find_wml_child(pr, "tblHeader"))
        .is_some_and(|th| {
            th.wml_attr("val")
                .is_none_or(|v| !matches!(v, "0" | "false" | "off"))
        })
}

fn read_grid_widths(tbl: &OoxmlElement) -> Vec<i32> {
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

fn default_table_borders(builder: &WmlBuilder, alloc: &mut NodeIdAllocator) -> Arc<OoxmlElement> {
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

fn default_tbl_look(builder: &WmlBuilder, alloc: &mut NodeIdAllocator) -> Arc<OoxmlElement> {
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

fn validate_col_widths(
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

struct InsertTableArgs<'a> {
    anchor_block_id: NodeId,
    insert_after: bool,
    rows: usize,
    cols: usize,
    column_widths_twips: Option<&'a [i32]>,
    style_id: Option<&'a str>,
}

fn apply_insert_table(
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

fn apply_insert_table_row(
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

pub(crate) fn cell_blocks(tc: &OoxmlElement) -> Vec<OoxmlNode> {
    tc.children
        .iter()
        .filter(|c| c.as_element().is_none_or(|e| !e.is_wml("tcPr")))
        .cloned()
        .collect()
}

fn is_trivial_empty_paragraph(node: &OoxmlNode) -> bool {
    let Some(elem) = node.as_element() else {
        return false;
    };
    elem.kind == NodeKind::Paragraph && elem.children.is_empty()
}

fn cell_with_blocks_and_tcpr(
    tc: &OoxmlElement,
    blocks: Vec<OoxmlNode>,
    vmerge: Option<Option<VMergeKind>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let updated_tc = with_tc_w_and_span(tc, None, None, vmerge, builder, alloc);
    let mut next_children = Vec::with_capacity(blocks.len() + 1);
    if let Some(tc_pr) = find_tc_pr(&updated_tc) {
        next_children.push(OoxmlNode::Element(Arc::clone(tc_pr)));
    }
    next_children.extend(blocks);
    updated_tc.with_children(next_children)
}

pub(crate) fn repair_vmerge_for_deleted_row(
    matrix: &TableMatrix,
    del_idx: usize,
    rows_mut: &mut [Arc<OoxmlElement>],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    // 1) If deleting a `Restart` row, promote or unwrap row `del_idx + 1`'s continuation cells.
    if del_idx + 1 < matrix.rows.len() {
        let next_idx = del_idx + 1;
        let mut next_row = rows_mut[next_idx].clone();
        let mut next_children = next_row.children.to_vec();
        let mut changed = false;

        for del_cell in &matrix.rows[del_idx].cells {
            if del_cell.vmerge != Some(VMergeKind::Restart) {
                continue;
            }
            let Some(next_slot) = matrix.slots[next_idx]
                .get(del_cell.col_start)
                .copied()
                .flatten()
            else {
                continue;
            };
            let next_cell = &matrix.rows[next_idx].cells[next_slot.physical_idx];
            if next_cell.vmerge != Some(VMergeKind::Continue)
                || next_cell.col_start != del_cell.col_start
                || next_cell.col_span != del_cell.col_span
            {
                continue;
            }
            let continues_further = del_idx + 2 < matrix.rows.len()
                && matrix.slots[del_idx + 2]
                    .get(del_cell.col_start)
                    .copied()
                    .flatten()
                    .is_some_and(|s2| s2.anchor_cell_id == del_cell.elem.id);

            let new_vm = if continues_further {
                Some(VMergeKind::Restart)
            } else {
                None
            };

            let next_blocks = cell_blocks(&next_cell.elem);
            let del_blocks = cell_blocks(&del_cell.elem);
            let chosen_blocks = if next_blocks.iter().all(is_trivial_empty_paragraph)
                && !del_blocks.iter().all(is_trivial_empty_paragraph)
            {
                del_blocks
                    .iter()
                    .filter_map(|n| {
                        n.as_element()
                            .map(|e| OoxmlNode::Element(clone_subtree_fresh_ids(e, alloc)))
                    })
                    .collect()
            } else {
                next_blocks
            };

            let updated_cell = cell_with_blocks_and_tcpr(
                &next_cell.elem,
                chosen_blocks,
                Some(new_vm),
                builder,
                alloc,
            );
            if let Some(pos) = next_children
                .iter()
                .position(|c| c.as_element().is_some_and(|e| e.id == next_cell.elem.id))
            {
                next_children[pos] = OoxmlNode::Element(updated_cell);
                changed = true;
            }
        }
        if changed {
            next_row = next_row.with_children(next_children);
            rows_mut[next_idx] = next_row;
        }
    }

    // 2) If deleting the final continuation row of an anchor above, clear orphan `Restart`.
    if del_idx > 0 && del_idx + 1 >= matrix.rows.len() {
        let prev_idx = del_idx - 1;
        let mut prev_children = rows_mut[prev_idx].children.to_vec();
        let mut changed = false;
        for prev_cell in &matrix.rows[prev_idx].cells {
            if prev_cell.vmerge == Some(VMergeKind::Restart) {
                let updated_cell =
                    with_tc_w_and_span(&prev_cell.elem, None, None, Some(None), builder, alloc);
                if let Some(pos) = prev_children
                    .iter()
                    .position(|c| c.as_element().is_some_and(|e| e.id == prev_cell.elem.id))
                {
                    prev_children[pos] = OoxmlNode::Element(updated_cell);
                    changed = true;
                }
            }
        }
        if changed {
            rows_mut[prev_idx] = rows_mut[prev_idx].with_children(prev_children);
        }
    } else if del_idx > 0 {
        let prev_idx = del_idx - 1;
        let after_idx = del_idx + 1;
        let mut prev_children = rows_mut[prev_idx].children.to_vec();
        let mut changed = false;
        for prev_cell in &matrix.rows[prev_idx].cells {
            if prev_cell.vmerge != Some(VMergeKind::Restart) {
                continue;
            }
            let still_continues = matrix.slots[after_idx]
                .get(prev_cell.col_start)
                .copied()
                .flatten()
                .is_some_and(|s| s.anchor_cell_id == prev_cell.elem.id);
            if !still_continues {
                let updated_cell =
                    with_tc_w_and_span(&prev_cell.elem, None, None, Some(None), builder, alloc);
                if let Some(pos) = prev_children
                    .iter()
                    .position(|c| c.as_element().is_some_and(|e| e.id == prev_cell.elem.id))
                {
                    prev_children[pos] = OoxmlNode::Element(updated_cell);
                    changed = true;
                }
            }
        }
        if changed {
            rows_mut[prev_idx] = rows_mut[prev_idx].with_children(prev_children);
        }
    }
}

fn apply_delete_table_row(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    row_id: NodeId,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let row = find_element_indexed(&part, index, row_id).ok_or(StoreRejection::NodeNotFound)?;
    if row.kind != NodeKind::TableRow {
        return Err(StoreRejection::InvalidOperation(
            "DeleteTableRow target must be a table row".to_owned(),
        ));
    }
    let table_id = index
        .parent_of(row_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let tbl = require_table_editable(&part, index, table_id, false)?.clone();
    let matrix = TableMatrix::from_table(&tbl)?;
    if matrix.rows.len() <= 1 {
        return Err(StoreRejection::BlockRequired);
    }
    let del_idx = matrix
        .rows
        .iter()
        .position(|r| r.elem.id == row_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    if contains_section_mark(&matrix.rows[del_idx].elem) {
        return Err(StoreRejection::InvalidOperation(
            "cannot delete table row containing section mark".to_owned(),
        ));
    }

    let builder = WmlBuilder::for_part(&part);
    let mut rows_mut: Vec<Arc<OoxmlElement>> =
        matrix.rows.iter().map(|r| Arc::clone(&r.elem)).collect();
    repair_vmerge_for_deleted_row(&matrix, del_idx, &mut rows_mut, &builder, alloc);

    let mut doomed = Vec::new();
    collect_subtree_ids(&matrix.rows[del_idx].elem, &mut doomed);

    let mut row_iter = rows_mut.into_iter().enumerate();
    let mut next_tbl_children = Vec::with_capacity(tbl.children.len());
    for child in &tbl.children {
        if child
            .as_element()
            .is_some_and(|e| e.kind == NodeKind::TableRow)
        {
            if let Some((idx, r_elem)) = row_iter.next()
                && idx != del_idx
            {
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
        created_nodes: Vec::new(),
        deleted_nodes: doomed,
        touched_parts: vec![target_part.clone()],
    })
}

/// Removes every table row whose [`NodeId`] is in `deleted_row_ids`, repairing `vMerge` spans.
pub(crate) fn remove_rows_from_table(
    tbl: &Arc<OoxmlElement>,
    deleted_row_ids: &BTreeSet<NodeId>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let mut current = Arc::clone(tbl);
    loop {
        let matrix = TableMatrix::from_table(&current)?;
        let Some(del_idx) = matrix
            .rows
            .iter()
            .rposition(|r| deleted_row_ids.contains(&r.elem.id))
        else {
            return Ok(current);
        };
        if matrix.rows.len() <= 1 {
            return Err(StoreRejection::BlockRequired);
        }
        let mut rows_mut: Vec<Arc<OoxmlElement>> =
            matrix.rows.iter().map(|r| Arc::clone(&r.elem)).collect();
        repair_vmerge_for_deleted_row(&matrix, del_idx, &mut rows_mut, builder, alloc);

        let mut row_iter = rows_mut.into_iter().enumerate();
        let mut next_children = Vec::with_capacity(current.children.len());
        for child in &current.children {
            if child
                .as_element()
                .is_some_and(|e| e.kind == NodeKind::TableRow)
            {
                if let Some((idx, r_elem)) = row_iter.next()
                    && idx != del_idx
                {
                    next_children.push(OoxmlNode::Element(r_elem));
                }
            } else {
                next_children.push(child.clone());
            }
        }
        current = current.with_children(next_children);
    }
}

fn insert_column_into_row(
    row: &RowInfo,
    col_index: usize,
    width: i32,
    new_widths: &[i32],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (Arc<OoxmlElement>, Vec<NodeId>) {
    let mut created = Vec::new();
    let mut next_cells: Vec<Arc<OoxmlElement>> = Vec::with_capacity(row.cells.len() + 1);
    let mut handled = false;

    for cell in &row.cells {
        let cell_end = cell.col_start + cell.col_span;
        if !handled && col_index > cell.col_start && col_index < cell_end {
            // Spanning cell covers insertion point -> expand its gridSpan by 1.
            let new_span = cell.col_span + 1;
            let new_w = sum_grid_width(new_widths, cell.col_start, new_span);
            let expanded = with_tc_w_and_span(
                &cell.elem,
                Some(new_w),
                Some(new_span),
                None,
                builder,
                alloc,
            );
            next_cells.push(expanded);
            handled = true;
            continue;
        }
        if !handled && col_index <= cell.col_start {
            let new_cell = build_empty_cell(width, Some(&cell.elem), None, 1, builder, alloc);
            collect_subtree_ids(&new_cell, &mut created);
            next_cells.push(new_cell);
            handled = true;
        }
        next_cells.push(Arc::clone(&cell.elem));
    }
    if !handled {
        let tmpl = row.cells.last().map(|c| c.elem.as_ref());
        let new_cell = build_empty_cell(width, tmpl, None, 1, builder, alloc);
        collect_subtree_ids(&new_cell, &mut created);
        next_cells.push(new_cell);
    }

    let mut cell_iter = next_cells.into_iter();
    let mut next_tr_children = Vec::with_capacity(row.elem.children.len() + 1);
    for child in &row.elem.children {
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

    (row.elem.with_children(next_tr_children), created)
}

fn apply_insert_table_column(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    col_index: usize,
    width_twips: Option<i32>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable(&part, index, table_id, false)?.clone();
    let matrix = TableMatrix::from_table(&tbl)?;
    if col_index > matrix.num_cols {
        return Err(StoreRejection::OutOfBounds);
    }
    if matrix.num_cols >= MAX_TABLE_COLS {
        return Err(StoreRejection::InvalidArgs(format!(
            "table cols cannot exceed {MAX_TABLE_COLS}"
        )));
    }
    let width = match width_twips {
        Some(w) => {
            if !(1..=MAX_PAGE_SIZE_TWIPS).contains(&w) {
                return Err(StoreRejection::InvalidArgs(format!(
                    "column width {w} must be in 1..={MAX_PAGE_SIZE_TWIPS}"
                )));
            }
            w
        }
        None => {
            let tmpl_col = col_index.min(matrix.num_cols - 1);
            matrix.grid_widths[tmpl_col]
        }
    };

    let mut next_widths = matrix.grid_widths.clone();
    next_widths.insert(col_index, width);

    let builder = WmlBuilder::for_part(&part);
    let mut created = Vec::new();
    let mut new_rows = Vec::with_capacity(matrix.rows.len());
    for row in &matrix.rows {
        let (r_elem, r_created) =
            insert_column_into_row(row, col_index, width, &next_widths, &builder, alloc);
        created.extend(r_created);
        new_rows.push(r_elem);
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
    let with_rows = tbl.with_children(next_tbl_children);
    let updated_tbl = replace_tbl_grid(&with_rows, &next_widths, &builder, alloc);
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

fn apply_delete_table_column(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    col_index: usize,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable(&part, index, table_id, false)?.clone();
    let matrix = TableMatrix::from_table(&tbl)?;
    if matrix.num_cols <= 1 {
        return Err(StoreRejection::BlockRequired);
    }
    if col_index >= matrix.num_cols {
        return Err(StoreRejection::OutOfBounds);
    }

    let mut doomed = Vec::new();
    for row in &matrix.rows {
        for cell in &row.cells {
            let cell_end = cell.col_start + cell.col_span;
            if col_index >= cell.col_start
                && col_index < cell_end
                && cell.col_span == 1
                && contains_section_mark(&cell.elem)
            {
                return Err(StoreRejection::InvalidOperation(
                    "cannot delete table column containing section mark".to_owned(),
                ));
            }
        }
    }

    let mut next_widths = matrix.grid_widths.clone();
    next_widths.remove(col_index);

    let builder = WmlBuilder::for_part(&part);
    let mut new_rows = Vec::with_capacity(matrix.rows.len());

    for row in &matrix.rows {
        let mut next_cells = Vec::with_capacity(row.cells.len());
        for cell in &row.cells {
            let cell_end = cell.col_start + cell.col_span;
            if col_index >= cell.col_start && col_index < cell_end {
                if cell.col_span > 1 {
                    let new_span = cell.col_span - 1;
                    let start_after = cell.col_start;
                    let new_w = sum_grid_width(&next_widths, start_after, new_span);
                    next_cells.push(with_tc_w_and_span(
                        &cell.elem,
                        Some(new_w),
                        Some(new_span),
                        None,
                        &builder,
                        alloc,
                    ));
                } else {
                    collect_subtree_ids(&cell.elem, &mut doomed);
                }
            } else {
                next_cells.push(Arc::clone(&cell.elem));
            }
        }

        if next_cells.is_empty() {
            return Err(StoreRejection::BlockRequired);
        }

        let mut cell_iter = next_cells.into_iter();
        let mut next_tr_children = Vec::with_capacity(row.elem.children.len());
        for child in &row.elem.children {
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
        new_rows.push(row.elem.with_children(next_tr_children));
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
    let with_rows = tbl.with_children(next_tbl_children);
    let updated_tbl = replace_tbl_grid(&with_rows, &next_widths, &builder, alloc);
    let updated_part = replace_element_in_part(&part, index, table_id, updated_tbl)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![table_id],
        created_nodes: Vec::new(),
        deleted_nodes: doomed,
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) struct MergeRect {
    pub(crate) min_r: usize,
    pub(crate) max_r: usize,
    pub(crate) min_c: usize,
    pub(crate) max_c: usize,
    pub(crate) selected_anchors: HashSet<NodeId>,
}

pub(crate) fn validate_merge_rectangle(
    matrix: &TableMatrix,
    cell_ids: &[NodeId],
) -> Result<MergeRect, StoreRejection> {
    let mut unique_ids = HashSet::with_capacity(cell_ids.len());
    for &id in cell_ids {
        unique_ids.insert(id);
    }
    if unique_ids.len() < 2 {
        return Err(StoreRejection::InvalidArgs(
            "MergeTableCells requires at least two distinct cells".to_owned(),
        ));
    }

    let mut selected_anchors = HashSet::with_capacity(unique_ids.len());
    for &id in &unique_ids {
        let placement = matrix.find_cell(id).ok_or(StoreRejection::NodeNotFound)?;
        if placement.anchor_cell_id != id && !unique_ids.contains(&placement.anchor_cell_id) {
            return Err(StoreRejection::CellsNotRectangle);
        }
        selected_anchors.insert(placement.anchor_cell_id);
    }

    let mut min_r = usize::MAX;
    let mut max_r = 0usize;
    let mut min_c = usize::MAX;
    let mut max_c = 0usize;
    for (r, row_slots) in matrix.slots.iter().enumerate() {
        for (c, slot_opt) in row_slots.iter().enumerate() {
            if let Some(slot) = slot_opt
                && selected_anchors.contains(&slot.anchor_cell_id)
            {
                min_r = min_r.min(r);
                max_r = max_r.max(r);
                min_c = min_c.min(c);
                max_c = max_c.max(c);
            }
        }
    }
    if min_r > max_r || min_c > max_c {
        return Err(StoreRejection::CellsNotRectangle);
    }

    for row_slots in matrix.slots.iter().take(max_r + 1).skip(min_r) {
        for slot_opt in row_slots.iter().take(max_c + 1).skip(min_c) {
            let Some(slot) = slot_opt else {
                return Err(StoreRejection::CellsNotRectangle);
            };
            if !selected_anchors.contains(&slot.anchor_cell_id) {
                return Err(StoreRejection::CellsNotRectangle);
            }
        }
    }

    Ok(MergeRect {
        min_r,
        max_r,
        min_c,
        max_c,
        selected_anchors,
    })
}

pub(crate) fn is_meaningful_cell_block(node: &OoxmlNode) -> bool {
    let Some(elem) = node.as_element() else {
        return false;
    };
    if elem.kind != NodeKind::Paragraph {
        return true;
    }
    let has_content = elem.children.iter().any(|c| {
        c.as_element()
            .is_some_and(|e| e.kind != NodeKind::ParagraphProperties)
    });
    let has_ppr = find_ppr(elem).is_some_and(|(_, p)| !p.children.is_empty());
    has_content || has_ppr
}

fn apply_merge_table_cells(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    cell_ids: &[NodeId],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable(&part, index, table_id, false)?.clone();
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
    let anchor_cell = &matrix.rows[rect.min_r].cells[anchor_slot.physical_idx].elem;

    let mut merged_blocks: Vec<OoxmlNode> = Vec::new();
    let mut doomed = Vec::new();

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
            if r == rect.min_r && cell.elem.id == anchor_cell.id {
                for b in cell_blocks(&cell.elem) {
                    if is_meaningful_cell_block(&b) {
                        merged_blocks.push(b);
                    }
                }
            } else {
                if cell.vmerge != Some(VMergeKind::Continue) {
                    for b in cell_blocks(&cell.elem) {
                        if is_meaningful_cell_block(&b) {
                            merged_blocks.push(b);
                        }
                    }
                }
                collect_subtree_ids(&cell.elem, &mut doomed);
            }
        }
    }

    let builder = WmlBuilder::for_part(&part);
    if merged_blocks.is_empty() {
        let fallback_p = builder.elem(
            alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            Vec::new(),
        );
        merged_blocks.push(OoxmlNode::Element(fallback_p));
    }

    let span_cols = rect.max_c - rect.min_c + 1;
    let span_rows = rect.max_r - rect.min_r + 1;
    let merged_w = sum_grid_width(&matrix.grid_widths, rect.min_c, span_cols);
    let anchor_vm = (span_rows > 1).then_some(VMergeKind::Restart);

    let updated_anchor = with_tc_w_and_span(
        anchor_cell,
        Some(merged_w),
        Some(span_cols),
        Some(anchor_vm),
        &builder,
        alloc,
    );
    let mut final_anchor_children = Vec::with_capacity(merged_blocks.len() + 1);
    if let Some(tc_pr) = find_tc_pr(&updated_anchor) {
        final_anchor_children.push(OoxmlNode::Element(Arc::clone(tc_pr)));
    }
    final_anchor_children.extend(merged_blocks);
    let final_anchor = updated_anchor.with_children(final_anchor_children);

    let mut created = Vec::new();
    let mut new_rows = Vec::with_capacity(matrix.rows.len());
    for (r, row) in matrix.rows.iter().enumerate() {
        if r < rect.min_r || r > rect.max_r {
            new_rows.push(Arc::clone(&row.elem));
            continue;
        }
        let mut next_cells = Vec::with_capacity(row.cells.len());
        let mut emitted_merged_slot = false;
        for cell in &row.cells {
            let in_rect = cell.col_start >= rect.min_c && cell.col_start <= rect.max_c;
            if !in_rect {
                next_cells.push(Arc::clone(&cell.elem));
                continue;
            }
            if !emitted_merged_slot {
                emitted_merged_slot = true;
                if r == rect.min_r {
                    next_cells.push(Arc::clone(&final_anchor));
                } else {
                    let cont = build_empty_cell(
                        merged_w,
                        Some(anchor_cell),
                        Some(VMergeKind::Continue),
                        span_cols,
                        &builder,
                        alloc,
                    );
                    collect_subtree_ids(&cont, &mut created);
                    next_cells.push(cont);
                }
            }
        }
        let mut cell_iter = next_cells.into_iter();
        let mut next_tr_children = Vec::with_capacity(row.elem.children.len());
        for child in &row.elem.children {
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
        new_rows.push(row.elem.with_children(next_tr_children));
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
        deleted_nodes: doomed,
        touched_parts: vec![target_part.clone()],
    })
}

fn gcd_usize(mut a: usize, mut b: usize) -> usize {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a.max(1)
}

fn lcm_usize(a: usize, b: usize) -> usize {
    (a / gcd_usize(a, b)).saturating_mul(b)
}

fn split_widths_even(total: i32, parts: usize) -> Vec<i32> {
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

fn subdivide_grid_for_cell_split(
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

struct CellSplitContext<'a> {
    c0: usize,
    cur_col_span: usize,
    target_cols: usize,
    sub_col_span: usize,
    new_widths: &'a [i32],
    anchor_cell: &'a OoxmlElement,
}

fn mapped_col_start(c: usize, col_multipliers: &[usize]) -> usize {
    col_multipliers[..c.min(col_multipliers.len())].iter().sum()
}

fn mapped_col_span(c: usize, span: usize, col_multipliers: &[usize]) -> usize {
    let end = (c + span).min(col_multipliers.len());
    col_multipliers[c.min(end)..end]
        .iter()
        .sum::<usize>()
        .max(1)
}

pub(crate) fn replace_cells_in_tr(tr: &OoxmlElement, next_cells: Vec<Arc<OoxmlElement>>) -> Arc<OoxmlElement> {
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

fn apply_split_table_cell(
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

fn apply_set_table_column_widths(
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

fn apply_set_table_row_height(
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

fn apply_set_table_properties(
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

fn validate_and_mutate_cells<F>(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    cell_ids: &[NodeId],
    alloc: &mut NodeIdAllocator,
    mut mutate_cell: F,
) -> Result<AppliedOpSummary, StoreRejection>
where
    F: FnMut(&OoxmlElement, &WmlBuilder, &mut NodeIdAllocator) -> Arc<OoxmlElement>,
{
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
    let mut seen = HashSet::with_capacity(cell_ids.len());
    for &cid in cell_ids {
        if seen.insert(cid) {
            let cell =
                find_element_indexed(&part, index, cid).ok_or(StoreRejection::NodeNotFound)?;
            if cell.kind != NodeKind::TableCell {
                return Err(StoreRejection::InvalidOperation(
                    "target node is not a table cell".to_owned(),
                ));
            }
            if subtree_has_revision_markup(cell) {
                return Err(StoreRejection::TrackedChangesUnsupported);
            }
            let lock = ancestor_sdt_lock(&part, index, cid);
            if lock.content_locked || lock.data_bound {
                return Err(StoreRejection::ContentControlLocked);
            }
            unique_ids.push(cid);
        }
    }

    let builder = WmlBuilder::for_part(&part);
    let mut updated_part = part;
    let mut working_index = index.clone();

    for &cid in &unique_ids {
        let cell = find_element_indexed(&updated_part, &working_index, cid)
            .ok_or(StoreRejection::NodeNotFound)?
            .clone();
        let next_cell = mutate_cell(&cell, &builder, alloc);
        updated_part = replace_element_in_part(&updated_part, &working_index, cid, next_cell)?;
        working_index = PartIndex::build(&updated_part);
    }

    *index = working_index;
    Arc::make_mut(&mut pkg.parts).insert(updated_part.part_id.clone(), updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: unique_ids,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn normalize_hex_fill(raw: &str) -> Result<String, StoreRejection> {
    if raw.eq_ignore_ascii_case("auto") {
        return Ok("auto".to_owned());
    }
    let trimmed = raw.strip_prefix('#').unwrap_or(raw);
    if trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(trimmed.to_ascii_uppercase());
    }
    Err(StoreRejection::InvalidArgs(format!(
        "fill_hex `{raw}` must be 6 hex digits or `auto`"
    )))
}

fn apply_set_table_cell_borders(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    cell_ids: &[NodeId],
    borders: &[TableBorderWrite],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_table_borders(borders, true)?;
    validate_and_mutate_cells(
        pkg,
        index,
        target_part,
        cell_ids,
        alloc,
        |cell, builder, alloc| {
            update_tc_pr(
                cell,
                |children, alloc| {
                    let mut out: Vec<OoxmlNode> = children
                        .into_iter()
                        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("tcBorders")))
                        .collect();
                    if !borders.is_empty() {
                        out.push(OoxmlNode::Element(build_borders_container(
                            "tcBorders",
                            borders,
                            &TableBorderEdge::TC_ORDER,
                            builder,
                            alloc,
                        )));
                    }
                    out
                },
                builder,
                alloc,
            )
        },
    )
}

fn apply_set_table_cell_fill(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    cell_ids: &[NodeId],
    fill_hex: Option<&str>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let normalized = fill_hex.map(normalize_hex_fill).transpose()?;
    validate_and_mutate_cells(
        pkg,
        index,
        target_part,
        cell_ids,
        alloc,
        |cell, builder, alloc| {
            update_tc_pr(
                cell,
                |children, alloc| {
                    let existing_shd = children
                        .iter()
                        .filter_map(OoxmlNode::as_element)
                        .find(|e| e.is_wml("shd"))
                        .cloned();
                    let mut out: Vec<OoxmlNode> = children
                        .into_iter()
                        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("shd")))
                        .collect();
                    if let Some(ref fill) = normalized {
                        let shd = match existing_shd {
                            Some(prev) => {
                                let mut attrs = upsert_wml_attr(
                                    &prev.attributes,
                                    "fill",
                                    fill.clone(),
                                    builder,
                                );
                                if prev.wml_attr("val").is_none() {
                                    attrs =
                                        upsert_wml_attr(&attrs, "val", "clear".to_owned(), builder);
                                }
                                if prev.wml_attr("color").is_none() {
                                    attrs = upsert_wml_attr(
                                        &attrs,
                                        "color",
                                        "auto".to_owned(),
                                        builder,
                                    );
                                }
                                builder.with_updated_attrs(&prev, attrs, Some(alloc.alloc()))
                            }
                            None => builder.generic_wml(
                                alloc.alloc(),
                                "shd",
                                vec![
                                    builder.attr("val", "clear"),
                                    builder.attr("color", "auto"),
                                    builder.attr("fill", fill.as_str()),
                                ],
                                Vec::new(),
                            ),
                        };
                        out.push(OoxmlNode::Element(shd));
                    }
                    out
                },
                builder,
                alloc,
            )
        },
    )
}

fn with_tc_v_align(
    children: Vec<OoxmlNode>,
    alignment: Option<TableCellVerticalAlignment>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let mut out: Vec<OoxmlNode> = children
        .into_iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("vAlign")))
        .collect();
    if let Some(align) = alignment {
        out.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "vAlign",
            vec![builder.attr("val", align.as_wml_str())],
            Vec::new(),
        )));
    }
    out
}

fn validate_table_width(width: i32, unit: TableWidthUnit) -> Result<(), StoreRejection> {
    match unit {
        TableWidthUnit::Auto => Ok(()),
        TableWidthUnit::Dxa => {
            if !(0..=MAX_PAGE_SIZE_TWIPS).contains(&width) {
                return Err(StoreRejection::InvalidArgs(format!(
                    "table/cell width {width} dxa must be in 0..={MAX_PAGE_SIZE_TWIPS}"
                )));
            }
            Ok(())
        }
        TableWidthUnit::Pct => {
            if !(0..=5000).contains(&width) {
                return Err(StoreRejection::InvalidArgs(format!(
                    "table/cell percentage width {width} must be in 0..=5000 (50ths of a percent)"
                )));
            }
            Ok(())
        }
    }
}

fn validate_margins_spec(margins: &TableCellMarginsSpec) -> Result<(), StoreRejection> {
    let max = MAX_PAGE_SIZE_TWIPS as u32;
    for (edge, val) in [
        ("top", margins.top),
        ("bottom", margins.bottom),
        ("left", margins.left),
        ("right", margins.right),
    ] {
        if let Some(v) = val
            && v > max
        {
            return Err(StoreRejection::InvalidArgs(format!(
                "cell margin {edge}={v} exceeds {max} twips"
            )));
        }
    }
    Ok(())
}

fn validate_opt_token(
    name: &str,
    val: Option<&str>,
    allowed: &[&str],
) -> Result<(), StoreRejection> {
    if let Some(token) = val
        && !allowed.contains(&token)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "invalid {name} `{token}`"
        )));
    }
    Ok(())
}

fn validate_floating_position_spec(spec: &TableFloatingPositionSpec) -> Result<(), StoreRejection> {
    validate_opt_token(
        "horz_anchor",
        spec.horz_anchor.as_deref(),
        &["margin", "page", "text"],
    )?;
    validate_opt_token(
        "vert_anchor",
        spec.vert_anchor.as_deref(),
        &["margin", "page", "text"],
    )?;
    validate_opt_token(
        "tblp_x_spec",
        spec.tblp_x_spec.as_deref(),
        &["left", "center", "right", "inside", "outside"],
    )?;
    validate_opt_token(
        "tblp_y_spec",
        spec.tblp_y_spec.as_deref(),
        &["top", "center", "bottom", "inside", "outside", "inline"],
    )?;
    validate_opt_token("overlap", spec.overlap.as_deref(), &["overlap", "never"])?;
    for (axis, coord) in [("tblp_x", spec.tblp_x), ("tblp_y", spec.tblp_y)] {
        if let Some(c) = coord
            && !(-MAX_TWIPS_SIGNED..=MAX_TWIPS_SIGNED).contains(&c)
        {
            return Err(StoreRejection::InvalidArgs(format!(
                "{axis} coordinate {c} out of range"
            )));
        }
    }
    let max_dist = MAX_PAGE_SIZE_TWIPS as u32;
    for (side, dist) in [
        ("left_from_text", spec.left_from_text),
        ("right_from_text", spec.right_from_text),
        ("top_from_text", spec.top_from_text),
        ("bottom_from_text", spec.bottom_from_text),
    ] {
        if let Some(d) = dist
            && d > max_dist
        {
            return Err(StoreRejection::InvalidArgs(format!(
                "{side}={d} exceeds {max_dist} twips"
            )));
        }
    }
    Ok(())
}

fn build_width_elem(
    local_name: &str,
    width: i32,
    unit: TableWidthUnit,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let w_val = if unit == TableWidthUnit::Auto {
        0
    } else {
        width
    };
    builder.generic_wml(
        alloc.alloc(),
        local_name,
        vec![
            builder.attr("w", w_val.to_string()),
            builder.attr("type", unit.as_wml_str()),
        ],
        Vec::new(),
    )
}

fn build_cell_margins_elem(
    container_local: &str,
    margins: &TableCellMarginsSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut children = Vec::new();
    for (edge, val) in [
        ("top", margins.top),
        ("left", margins.left),
        ("bottom", margins.bottom),
        ("right", margins.right),
    ] {
        if let Some(v) = val {
            children.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                edge,
                vec![
                    builder.attr("w", v.to_string()),
                    builder.attr("type", "dxa"),
                ],
                Vec::new(),
            )));
        }
    }
    builder.generic_wml(alloc.alloc(), container_local, Vec::new(), children)
}

fn build_tbl_look_elem(
    look: TableLookSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let flag = |b: bool| if b { "1" } else { "0" };
    builder.generic_wml(
        alloc.alloc(),
        "tblLook",
        vec![
            builder.attr("val", look.to_wml_val_hex()),
            builder.attr("firstRow", flag(look.first_row)),
            builder.attr("lastRow", flag(look.last_row)),
            builder.attr("firstColumn", flag(look.first_column)),
            builder.attr("lastColumn", flag(look.last_column)),
            builder.attr("noHBand", flag(look.no_h_band)),
            builder.attr("noVBand", flag(look.no_v_band)),
        ],
        Vec::new(),
    )
}

fn build_tbl_p_pr_elem(
    spec: &TableFloatingPositionSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut attrs = Vec::new();
    for (name, val) in [
        ("leftFromText", spec.left_from_text.map(|v| v.to_string())),
        ("rightFromText", spec.right_from_text.map(|v| v.to_string())),
        ("topFromText", spec.top_from_text.map(|v| v.to_string())),
        (
            "bottomFromText",
            spec.bottom_from_text.map(|v| v.to_string()),
        ),
        ("vertAnchor", spec.vert_anchor.clone()),
        ("horzAnchor", spec.horz_anchor.clone()),
        ("tblpXSpec", spec.tblp_x_spec.clone()),
        ("tblpX", spec.tblp_x.map(|v| v.to_string())),
        ("tblpYSpec", spec.tblp_y_spec.clone()),
        ("tblpY", spec.tblp_y.map(|v| v.to_string())),
    ] {
        if let Some(v) = val {
            attrs.push(builder.attr(name, v));
        }
    }
    builder.generic_wml(alloc.alloc(), "tblpPr", attrs, Vec::new())
}

fn update_paragraph_jc_attr(
    p: &OoxmlElement,
    h_align: TableCellHorizontalAlignment,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let existing_ppr = p
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"));
    let mut ppr_children: Vec<OoxmlNode> = existing_ppr
        .map_or_else(Vec::new, |ppr| ppr.children.to_vec())
        .into_iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("jc")))
        .collect();
    ppr_children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "jc",
        vec![builder.attr("val", h_align.as_wml_str())],
        Vec::new(),
    )));
    let sorted_ppr = sort_property_children("pPr", ppr_children);
    let next_ppr = match existing_ppr {
        Some(prev) => prev.with_children(sorted_ppr),
        None => builder.generic_wml(alloc.alloc(), "pPr", Vec::new(), sorted_ppr),
    };

    let mut next_children = Vec::with_capacity(p.children.len() + 1);
    let mut replaced = false;
    for child in &p.children {
        if child.as_element().is_some_and(|e| e.is_wml("pPr")) {
            next_children.push(OoxmlNode::Element(Arc::clone(&next_ppr)));
            replaced = true;
        } else {
            next_children.push(child.clone());
        }
    }
    if !replaced {
        next_children.insert(0, OoxmlNode::Element(next_ppr));
    }
    p.with_children(next_children)
}

fn update_cell_paragraphs_h_align(
    tc: &OoxmlElement,
    h_align: TableCellHorizontalAlignment,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let next_children = tc
        .children
        .iter()
        .map(|node| match node {
            OoxmlNode::Element(e) if e.kind == NodeKind::Paragraph => {
                OoxmlNode::Element(update_paragraph_jc_attr(e, h_align, builder, alloc))
            }
            _ => node.clone(),
        })
        .collect();
    tc.with_children(next_children)
}

fn validate_optional_xml_val(
    name: &str,
    opt: Option<&Option<String>>,
) -> Result<(), StoreRejection> {
    if let Some(Some(s)) = opt
        && !is_valid_xml_text(s)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "{name} contains invalid XML characters"
        )));
    }
    Ok(())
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

fn validate_table_look_args(args: &SetTableLookArgs<'_>) -> Result<(), StoreRejection> {
    if let Some((w, unit)) = args.width {
        validate_table_width(w, unit)?;
    }
    if let Some(ind) = args.indent_twips
        && !(0..=MAX_PAGE_SIZE_TWIPS).contains(&ind)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "table indent {ind} must be in 0..={MAX_PAGE_SIZE_TWIPS}"
        )));
    }
    if let Some(margins) = args.default_cell_margins {
        validate_margins_spec(&margins)?;
    }
    if let Some(Some(sp)) = args.cell_spacing_twips
        && sp > MAX_PAGE_SIZE_TWIPS as u32
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "cell spacing {sp} exceeds {MAX_PAGE_SIZE_TWIPS} twips"
        )));
    }
    if let Some(Some(fp)) = args.floating_position {
        validate_floating_position_spec(fp)?;
    }
    validate_optional_xml_val("caption", args.caption)?;
    validate_optional_xml_val("description", args.description)?;
    Ok(())
}

fn is_replaced_tbl_pr_child(elem: &OoxmlElement, args: &SetTableLookArgs<'_>) -> bool {
    (args.look.is_some() && elem.is_wml("tblLook"))
        || (args.auto_fit.is_some() && elem.is_wml("tblLayout"))
        || (args.width.is_some() && elem.is_wml("tblW"))
        || (args.indent_twips.is_some() && elem.is_wml("tblInd"))
        || (args.default_cell_margins.is_some() && elem.is_wml("tblCellMar"))
        || (args.cell_spacing_twips.is_some() && elem.is_wml("tblCellSpacing"))
        || (args.floating_position.is_some()
            && (elem.is_wml("tblpPr") || elem.is_wml("tblOverlap")))
        || (args.caption.is_some() && elem.is_wml("tblCaption"))
        || (args.description.is_some() && elem.is_wml("tblDescription"))
}

fn append_tbl_pr_look_options(
    out: &mut Vec<OoxmlNode>,
    args: &SetTableLookArgs<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    if let Some(look) = args.look {
        out.push(OoxmlNode::Element(build_tbl_look_elem(
            look, builder, alloc,
        )));
    }
    if let Some(auto_fit) = args.auto_fit {
        let mode = if auto_fit { "autofit" } else { "fixed" };
        out.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "tblLayout",
            vec![builder.attr("type", mode)],
            Vec::new(),
        )));
    }
    if let Some((w, unit)) = args.width {
        out.push(OoxmlNode::Element(build_width_elem(
            "tblW", w, unit, builder, alloc,
        )));
    }
    if let Some(ind) = args.indent_twips {
        out.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "tblInd",
            vec![
                builder.attr("w", ind.to_string()),
                builder.attr("type", "dxa"),
            ],
            Vec::new(),
        )));
    }
    if let Some(margins) = args.default_cell_margins {
        out.push(OoxmlNode::Element(build_cell_margins_elem(
            "tblCellMar",
            &margins,
            builder,
            alloc,
        )));
    }
    if let Some(Some(sp)) = args.cell_spacing_twips {
        out.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "tblCellSpacing",
            vec![
                builder.attr("w", sp.to_string()),
                builder.attr("type", "dxa"),
            ],
            Vec::new(),
        )));
    }
    if let Some(Some(fp)) = args.floating_position {
        out.push(OoxmlNode::Element(build_tbl_p_pr_elem(fp, builder, alloc)));
        if let Some(overlap) = &fp.overlap {
            out.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "tblOverlap",
                vec![builder.attr("val", overlap.as_str())],
                Vec::new(),
            )));
        }
    }
    if let Some(Some(cap)) = args.caption
        && !cap.is_empty()
    {
        out.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "tblCaption",
            vec![builder.attr("val", cap.as_str())],
            Vec::new(),
        )));
    }
    if let Some(Some(desc)) = args.description
        && !desc.is_empty()
    {
        out.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "tblDescription",
            vec![builder.attr("val", desc.as_str())],
            Vec::new(),
        )));
    }
}

fn apply_set_table_look_and_options(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: SetTableLookArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_table_look_args(&args)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable(&part, index, args.table_id, false)?.clone();
    let builder = WmlBuilder::for_part(&part);
    let updated_tbl = update_tbl_pr(
        &tbl,
        |children, alloc| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| {
                    n.as_element()
                        .is_none_or(|e| !is_replaced_tbl_pr_child(e, &args))
                })
                .collect();
            append_tbl_pr_look_options(&mut out, &args, &builder, alloc);
            out
        },
        &builder,
        alloc,
    );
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

fn apply_set_table_bidi_visual(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    table_id: NodeId,
    bidi_visual: bool,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let tbl = require_table_editable(&part, index, table_id, false)?.clone();
    let builder = WmlBuilder::for_part(&part);
    let updated_tbl = update_tbl_pr(
        &tbl,
        |children, alloc| {
            let mut out: Vec<OoxmlNode> = children
                .into_iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("bidiVisual")))
                .collect();
            if bidi_visual {
                out.push(OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "bidiVisual",
                    Vec::new(),
                    Vec::new(),
                )));
            }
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

pub(crate) fn validate_row_props_args(args: &SetTableRowPropsArgs<'_>) -> Result<(), StoreRejection> {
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

fn apply_set_table_row_properties(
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

struct SetTableColumnPropsArgs {
    table_id: NodeId,
    col_index: usize,
    width: Option<(i32, TableWidthUnit)>,
    cell_h_align: Option<TableCellHorizontalAlignment>,
    cell_v_align: Option<Option<TableCellVerticalAlignment>>,
}

fn mutate_column_cell(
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

fn apply_set_table_column_properties(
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

pub(crate) struct SetTableCellPropsArgs<'a> {
    pub(crate) cell_ids: &'a [NodeId],
    pub(crate) width: Option<(i32, TableWidthUnit)>,
    pub(crate) margins: Option<Option<TableCellMarginsSpec>>,
    pub(crate) wrap_text: Option<bool>,
    pub(crate) v_align: Option<Option<TableCellVerticalAlignment>>,
    pub(crate) h_align: Option<TableCellHorizontalAlignment>,
}

pub(crate) fn validate_cell_props_args(args: &SetTableCellPropsArgs<'_>) -> Result<(), StoreRejection> {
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

fn apply_set_table_cell_properties(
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

fn apply_set_table_cell_vertical_alignment(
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

fn row_participates_in_vmerge(matrix: &TableMatrix, row_idx: usize) -> bool {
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

fn data_rows_have_active_vmerge(matrix: &TableMatrix, header_count: usize) -> bool {
    (header_count..matrix.rows.len()).any(|r| row_participates_in_vmerge(matrix, r))
}

fn parse_sort_number(raw: &str) -> Option<f64> {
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

fn is_leap_year(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

fn validate_ymd(year: i32, month: u8, day: u8) -> Option<(i32, u8, u8)> {
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    let max_day = days_in_month(year, month);
    if day == 0 || day > max_day {
        return None;
    }
    Some((year, month, day))
}

fn parse_date_triple(token: &str, sep: char) -> Option<(&str, &str, &str)> {
    let mut parts = token.split(sep);
    let a = parts.next()?;
    let b = parts.next()?;
    let c = parts.next()?;
    if parts.next().is_some() || a.is_empty() || b.is_empty() || c.is_empty() {
        return None;
    }
    Some((a, b, c))
}

fn parse_ascii_digits_bounded(s: &str, min_len: usize, max_len: usize) -> Option<i32> {
    if !(min_len..=max_len).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<i32>().ok()
}

fn parse_sort_date(raw: &str) -> Option<(i32, u8, u8)> {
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

fn build_sort_key_value(raw: String, sort_type: TableSortType) -> SortKeyValue {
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

fn compare_text_values(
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

fn apply_direction(ord: Ordering, direction: TableSortDirection) -> Ordering {
    match direction {
        TableSortDirection::Ascending => ord,
        TableSortDirection::Descending => ord.reverse(),
    }
}

fn compare_single_key(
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

fn compare_row_keys(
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

fn row_cell_text_at_col(matrix: &TableMatrix, row_idx: usize, col_idx: usize) -> String {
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

fn apply_sort_table_rows(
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

fn push_text_segment(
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

fn build_paragraph_from_text(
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

fn build_text_cell(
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

const fn separator_char(sep: TextTableSeparator) -> Option<char> {
    match sep {
        TextTableSeparator::Tab => Some('\t'),
        TextTableSeparator::Comma => Some(','),
        TextTableSeparator::Other(ch) => Some(ch),
        TextTableSeparator::Paragraph => None,
    }
}

fn build_rows_matrix_from_paragraphs(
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

fn validate_contiguous_source_paragraphs(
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

fn build_converted_table_element(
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

fn apply_convert_text_to_table(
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

fn apply_convert_table_to_text(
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rocx_contracts::{NodeId, ResourceLimits};

    use crate::errors::StoreRejection;
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
    };
    use crate::ops::{TableBorderEdge, TableBorderWrite, TreeDocOp, find_element_in_part};
    use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
    use crate::package::OoxmlPackage;
    use crate::store::TreeDocumentStore;
    use crate::tree::{NodeKind, OoxmlElement, OoxmlNode};

    fn fixture_pkg(doc_xml: &str) -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .expect("zip fixture");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("open fixture")
            .0
    }

    fn table_rows(tbl: &OoxmlElement) -> Vec<&Arc<OoxmlElement>> {
        tbl.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::TableRow)
            .collect()
    }

    fn row_cells(tr: &OoxmlElement) -> Vec<&Arc<OoxmlElement>> {
        tr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::TableCell)
            .collect()
    }

    fn cell_vmerge_val(tc: &OoxmlElement) -> Option<Option<&str>> {
        let tc_pr = tc
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("tcPr"))?;
        let vm = tc_pr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("vMerge"))?;
        Some(vm.wml_attr("val"))
    }

    fn collect_text(elem: &OoxmlElement, out: &mut String) {
        for child in &elem.children {
            match child {
                OoxmlNode::Text(t) => out.push_str(t.value.as_ref()),
                OoxmlNode::Element(e) => collect_text(e, out),
            }
        }
    }

    #[test]
    fn delete_row_and_col_preserve_vmerge_gridspan_and_clear_row_height() {
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="1800"/><w:gridCol w:w="1800"/><w:gridCol w:w="1800"/></w:tblGrid>
                    <w:tr>
                        <w:trPr><w:trHeight w:val="500" w:hRule="exact"/></w:trPr>
                        <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>KeepMe</w:t></w:r></w:p></w:tc>
                        <w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>TopSpan</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                        <w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge/></w:tcPr><w:p/></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                        <w:tc><w:p><w:r><w:t>B2</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>C2</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:p/>
            </w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(fixture_pkg(&doc_xml));
        let tbl_id = store.index().tables()[0];
        let tbl_elem = find_element_in_part(store.package().main_part(), tbl_id)
            .unwrap()
            .clone();
        let rows = table_rows(&tbl_elem);
        let r0_id = rows[0].id;
        let r1_id = rows[1].id;

        // Clear row height on r0 first, then delete r0.
        store
            .transact([TreeDocOp::SetTableRowHeight {
                row_id: r0_id,
                height_twips: None,
                rule: None,
            }])
            .expect("clear row height");
        let tbl_mid = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
        let r0_pr = table_rows(tbl_mid)[0]
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("trPr"));
        assert!(
            r0_pr.is_none_or(|p| !p
                .children
                .iter()
                .any(|c| c.as_element().is_some_and(|e| e.is_wml("trHeight")))),
            "trHeight must be cleared"
        );

        // Delete r0: col0 promotes to Restart with "KeepMe"; col1-2 loses vMerge since r1 is last in that merge.
        store
            .transact([TreeDocOp::DeleteTableRow { row_id: r0_id }])
            .expect("delete anchor row r0");

        let tbl_after_del_r0 = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
        let after_rows = table_rows(tbl_after_del_r0);
        assert_eq!(after_rows.len(), 2);
        let next_r0_cells = row_cells(after_rows[0]);
        assert_eq!(cell_vmerge_val(next_r0_cells[0]), Some(Some("restart")));
        let mut migrated = String::new();
        collect_text(next_r0_cells[0], &mut migrated);
        assert_eq!(migrated, "KeepMe");
        assert_eq!(cell_vmerge_val(next_r0_cells[1]), None);

        // Delete r1 (final continuation of KeepMe? No, row 0 now anchors into row 1; delete row 0 promotes row 1 to plain cell).
        let promoted_r0_id = after_rows[0].id;
        let _ = r1_id;
        store
            .transact([TreeDocOp::DeleteTableRow {
                row_id: promoted_r0_id,
            }])
            .expect("delete promoted row");
        let tbl_one_row = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
        let sole_cells = row_cells(table_rows(tbl_one_row)[0]);
        assert_eq!(cell_vmerge_val(sole_cells[0]), None);

        // Delete col 1 on remaining 1x3 row shrinks cols to 2 and keeps col count valid.
        store
            .transact([TreeDocOp::DeleteTableColumn {
                table_id: tbl_id,
                col_index: 1,
            }])
            .expect("delete column 1");

        let tbl_final = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
        assert_eq!(row_cells(table_rows(tbl_final)[0]).len(), 2);

        // Also test border & fill round-trip on surviving cell + D9 dual-oracle parity.
        let surv_cell: NodeId = row_cells(table_rows(tbl_final)[0])[0].id;
        store
            .transact([
                TreeDocOp::SetTableCellBorders {
                    cell_ids: vec![surv_cell],
                    borders: vec![TableBorderWrite::new(TableBorderEdge::Top, "single")],
                },
                TreeDocOp::SetTableCellFill {
                    cell_ids: vec![surv_cell],
                    fill_hex: Some("auto".to_owned()),
                },
            ])
            .expect("apply cell border and auto fill");

        let saved = store.package().to_bytes().expect("save");
        let (reopened, warnings) =
            OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
        assert!(warnings.is_empty());
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            canonical_ooxml_fingerprint(reopened.main_part())
        );
        assert!(
            diff_semantic_digests(
                &semantic_digest(store.package()),
                &semantic_digest(&reopened)
            )
            .is_empty()
        );
    }

    #[test]
    fn table_ops_refuse_locked_sdt_and_revision_markup() {
        let locked_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt>
                    <w:sdtPr><w:lock w:val="sdtContentLocked"/></w:sdtPr>
                    <w:sdtContent>
                        <w:tbl>
                            <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
                            <w:tr><w:tc><w:p/></w:tc><w:tc><w:p/></w:tc></w:tr>
                        </w:tbl>
                    </w:sdtContent>
                </w:sdt>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:ins w:id="1" w:author="A"><w:r><w:t>X</w:t></w:r></w:ins></w:p></w:tc><w:tc><w:p/></w:tc></w:tr>
                </w:tbl>
                <w:p/>
            </w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(fixture_pkg(&locked_doc));
        let locked_tbl = store.index().tables()[0];
        let rev_tbl = store.index().tables()[1];

        assert_eq!(
            store.transact([TreeDocOp::InsertTableRow {
                table_id: locked_tbl,
                row_index: 0,
            }]),
            Err(StoreRejection::ContentControlLocked)
        );
        assert_eq!(
            store.transact([TreeDocOp::DeleteTableColumn {
                table_id: rev_tbl,
                col_index: 0,
            }]),
            Err(StoreRejection::TrackedChangesUnsupported)
        );
    }

    #[test]
    fn split_merged_cell_expanding_rows_keeps_sibling_vmerge_aligned() {
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="1800"/><w:gridCol w:w="1800"/><w:gridCol w:w="1800"/></w:tblGrid>
                    <w:tr>
                        <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>M0</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>R0C1</w:t></w:r></w:p></w:tc>
                        <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>SpanAll</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                        <w:tc><w:p><w:r><w:t>R1C1</w:t></w:r></w:p></w:tc>
                        <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>R2C0</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>R2C1</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>R2C2</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:p/>
            </w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(fixture_pkg(&doc_xml));
        let tbl_id = store.index().tables()[0];
        let tbl_elem = find_element_in_part(store.package().main_part(), tbl_id)
            .unwrap()
            .clone();
        let m0_cell_id = row_cells(table_rows(&tbl_elem)[0])[0].id;

        store
            .transact([TreeDocOp::SplitTableCell {
                cell_id: m0_cell_id,
                rows: 4,
                cols: 1,
            }])
            .expect("expand 2-row merged cell into 4 rows");

        let updated_tbl = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
        let rows = table_rows(updated_tbl);
        assert_eq!(rows.len(), 5);

        // Col 0: rows 0..4 are clean standalone cells.
        for row in &rows {
            assert_eq!(cell_vmerge_val(row_cells(row)[0]), None);
        }

        // Col 1: row 0 remains unmerged (no orphan Restart); row 1 becomes Restart above inserted rows 2 & 3; row 4 stays unmerged.
        assert_eq!(cell_vmerge_val(row_cells(rows[0])[1]), None);
        assert_eq!(
            cell_vmerge_val(row_cells(rows[1])[1]),
            Some(Some("restart"))
        );
        assert_eq!(cell_vmerge_val(row_cells(rows[2])[1]), Some(None));
        assert_eq!(cell_vmerge_val(row_cells(rows[3])[1]), Some(None));
        assert_eq!(cell_vmerge_val(row_cells(rows[4])[1]), None);

        // Col 2: existing merge spanning rows 0..2 cleanly extends across rows 0..4.
        assert_eq!(
            cell_vmerge_val(row_cells(rows[0])[2]),
            Some(Some("restart"))
        );
        assert_eq!(cell_vmerge_val(row_cells(rows[1])[2]), Some(None));
        assert_eq!(cell_vmerge_val(row_cells(rows[2])[2]), Some(None));
        assert_eq!(cell_vmerge_val(row_cells(rows[3])[2]), Some(None));
        assert_eq!(cell_vmerge_val(row_cells(rows[4])[2]), None);

        let saved = store.package().to_bytes().expect("save split table");
        let (reopened, warnings) =
            OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen split table");
        assert!(warnings.is_empty());
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            canonical_ooxml_fingerprint(reopened.main_part())
        );
        assert!(
            diff_semantic_digests(
                &semantic_digest(store.package()),
                &semantic_digest(&reopened)
            )
            .is_empty()
        );
    }

    #[test]
    fn table_sort_handles_multi_key_types_headers_and_rejects_vmerge() {
        use rocx_contracts::{TableSortDirection, TableSortType};

        use crate::ops::{TableSortKey, TableSortSpec};
        use crate::package_edit::validate_package_invariants;

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="1800"/><w:gridCol w:w="1800"/><w:gridCol w:w="1800"/></w:tblGrid>
                    <w:tr>
                        <w:trPr><w:tblHeader/></w:trPr>
                        <w:tc><w:p><w:r><w:t>Dept</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>Amount</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>Due</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>beta</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>$200</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>03/15/2025</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>Alpha</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>$1,200.50</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>2025-01-09</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>alpha</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>$45%</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>12.02.2025</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>alpha</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>$3,000</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>2024-12-31</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr>
                        <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>M</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>1</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                        <w:tc><w:p><w:r><w:t>2</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:p/>
            </w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(fixture_pkg(&doc_xml));
        let tbl_id = store.index().tables()[0];
        let vmerge_tbl_id = store.index().tables()[1];

        let row_col0 = |store: &TreeDocumentStore| -> Vec<Vec<String>> {
            let tbl = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
            table_rows(tbl)
                .into_iter()
                .map(|tr| {
                    row_cells(tr)
                        .into_iter()
                        .map(|tc| {
                            let mut s = String::new();
                            collect_text(tc, &mut s);
                            s
                        })
                        .collect()
                })
                .collect()
        };

        // Invalid specs rejected cleanly.
        assert_eq!(
            store.transact([TreeDocOp::SortTableRows {
                table_id: tbl_id,
                spec: TableSortSpec {
                    keys: Vec::new(),
                    has_header_row: true,
                    case_sensitive: false,
                },
            }]),
            Err(StoreRejection::InvalidArgs(
                "table sort spec must have 1..=3 keys".to_owned()
            ))
        );
        assert_eq!(
            store.transact([TreeDocOp::SortTableRows {
                table_id: tbl_id,
                spec: TableSortSpec {
                    keys: vec![TableSortKey {
                        column_index: 9,
                        sort_type: TableSortType::Text,
                        direction: TableSortDirection::Ascending,
                    }],
                    has_header_row: true,
                    case_sensitive: false,
                },
            }]),
            Err(StoreRejection::InvalidArgs(
                "sort column_index 9 out of bounds for table with 3 columns".to_owned()
            ))
        );

        // Multi-key sort: col 0 Text Asc (case-insensitive), col 1 Number Desc.
        store
            .transact([TreeDocOp::SortTableRows {
                table_id: tbl_id,
                spec: TableSortSpec {
                    keys: vec![
                        TableSortKey {
                            column_index: 0,
                            sort_type: TableSortType::Text,
                            direction: TableSortDirection::Ascending,
                        },
                        TableSortKey {
                            column_index: 1,
                            sort_type: TableSortType::Number,
                            direction: TableSortDirection::Descending,
                        },
                    ],
                    has_header_row: true,
                    case_sensitive: false,
                },
            }])
            .expect("multi-key table sort succeeds");

        let rows_after = row_col0(&store);
        assert_eq!(rows_after[0][0], "Dept");
        assert_eq!(rows_after[1][1], "$3,000");
        assert_eq!(rows_after[2][1], "$1,200.50");
        assert_eq!(rows_after[3][1], "$45%");
        assert_eq!(rows_after[4][0], "beta");

        // Sort by Date Ascending while header row stays pinned via w:tblHeader even when has_header_row=false.
        store
            .transact([TreeDocOp::SortTableRows {
                table_id: tbl_id,
                spec: TableSortSpec {
                    keys: vec![TableSortKey {
                        column_index: 2,
                        sort_type: TableSortType::Date,
                        direction: TableSortDirection::Ascending,
                    }],
                    has_header_row: false,
                    case_sensitive: false,
                },
            }])
            .expect("date sort succeeds");
        let rows_by_date = row_col0(&store);
        assert_eq!(rows_by_date[0][0], "Dept");
        assert_eq!(rows_by_date[1][2], "2024-12-31");
        assert_eq!(rows_by_date[2][2], "2025-01-09");
        assert_eq!(rows_by_date[3][2], "12.02.2025");
        assert_eq!(rows_by_date[4][2], "03/15/2025");

        // Undo restores prior sort order, redo re-applies date sort.
        assert!(store.undo().is_some());
        assert_eq!(row_col0(&store)[1][1], "$3,000");
        assert!(store.redo().is_some());
        assert_eq!(row_col0(&store)[1][2], "2024-12-31");

        // Active vertical merge in sortable data rows must reject cleanly.
        assert!(matches!(
            store.transact([TreeDocOp::SortTableRows {
                table_id: vmerge_tbl_id,
                spec: TableSortSpec {
                    keys: vec![TableSortKey {
                        column_index: 1,
                        sort_type: TableSortType::Number,
                        direction: TableSortDirection::Ascending,
                    }],
                    has_header_row: false,
                    case_sensitive: false,
                },
            }]),
            Err(StoreRejection::InvalidOperation(_))
        ));

        validate_package_invariants(store.package()).expect("valid package invariants");

        // Case-sensitive sort, header-only vMerge allowed, and version-like "1.2.3" not misparsed as AD year 3.
        let doc_xml_edge = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="1800"/><w:gridCol w:w="1800"/></w:tblGrid>
                    <w:tr>
                        <w:trPr><w:tblHeader/></w:trPr>
                        <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>H1</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>Col</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:trPr><w:tblHeader/></w:trPr>
                        <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                        <w:tc><w:p><w:r><w:t>Sub</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>b</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>1.2.3</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>2025-01-01</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>1-2-3</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:p/>
            </w:body></w:document>"#
        );
        let mut edge_store = TreeDocumentStore::new(fixture_pkg(&doc_xml_edge));
        let edge_tbl_id = edge_store.index().tables()[0];
        edge_store
            .transact([TreeDocOp::SortTableRows {
                table_id: edge_tbl_id,
                spec: TableSortSpec {
                    keys: vec![TableSortKey {
                        column_index: 1,
                        sort_type: TableSortType::Date,
                        direction: TableSortDirection::Ascending,
                    }],
                    has_header_row: false,
                    case_sensitive: true,
                },
            }])
            .expect("header-only vMerge table sort succeeds");
        let edge_tbl = find_element_in_part(edge_store.package().main_part(), edge_tbl_id).unwrap();
        let edge_rows = table_rows(edge_tbl);
        let mut d0 = String::new();
        collect_text(row_cells(edge_rows[2])[1], &mut d0);
        // Valid ISO date sorts before non-date version strings "1.2.3" and "1-2-3".
        assert_eq!(d0, "2025-01-01");

        edge_store
            .transact([TreeDocOp::SortTableRows {
                table_id: edge_tbl_id,
                spec: TableSortSpec {
                    keys: vec![TableSortKey {
                        column_index: 0,
                        sort_type: TableSortType::Text,
                        direction: TableSortDirection::Ascending,
                    }],
                    has_header_row: false,
                    case_sensitive: true,
                },
            }])
            .expect("case-sensitive text sort succeeds");
        let edge_tbl2 =
            find_element_in_part(edge_store.package().main_part(), edge_tbl_id).unwrap();
        let edge_rows2 = table_rows(edge_tbl2);
        let mut t_upper = String::new();
        let mut t_lower = String::new();
        collect_text(row_cells(edge_rows2[2])[0], &mut t_upper);
        collect_text(row_cells(edge_rows2[3])[0], &mut t_lower);
        assert_eq!(t_upper, "A");
        assert_eq!(t_lower, "a");
    }

    #[test]
    fn convert_text_table_round_trips_delimiters_and_bounds() {
        use rocx_contracts::TextTableSeparator;

        use crate::package_edit::validate_package_invariants;

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Name</w:t><w:tab/><w:t>Score</w:t></w:r></w:p>
                <w:p><w:r><w:t>Alice</w:t><w:tab/><w:t>95</w:t><w:tab/><w:t>Pass</w:t></w:r></w:p>
                <w:p><w:r><w:t>Gap</w:t></w:r></w:p>
                <w:p><w:r><w:t>P1;P2</w:t></w:r></w:p>
                <w:p><w:r><w:t>P3;P4</w:t></w:r></w:p>
                <w:p/>
            </w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(fixture_pkg(&doc_xml));
        let paras = store.index().paragraphs().to_vec();

        // Non-contiguous paragraphs must be rejected.
        assert!(matches!(
            store.transact([TreeDocOp::ConvertTextToTable {
                paragraph_ids: vec![paras[0], paras[3]],
                separator: TextTableSeparator::Tab,
                column_count: None,
            }]),
            Err(StoreRejection::InvalidOperation(_))
        ));

        // Control char separator and over-limit column count rejected.
        assert!(matches!(
            store.transact([TreeDocOp::ConvertTextToTable {
                paragraph_ids: vec![paras[0], paras[1]],
                separator: TextTableSeparator::Other('\n'),
                column_count: None,
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
        assert!(matches!(
            store.transact([TreeDocOp::ConvertTextToTable {
                paragraph_ids: vec![paras[0], paras[1]],
                separator: TextTableSeparator::Paragraph,
                column_count: Some(64),
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));

        // Convert ragged Tab paragraphs -> 2x3 table, equal grid widths fitting content width.
        let change = store
            .transact([TreeDocOp::ConvertTextToTable {
                paragraph_ids: vec![paras[0], paras[1]],
                separator: TextTableSeparator::Tab,
                column_count: None,
            }])
            .expect("convert tab paragraphs to table");
        assert_eq!(store.index().tables().len(), 1);
        let tbl_id = store.index().tables()[0];
        assert!(change.created_nodes.contains(&tbl_id));
        let tbl = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
        let rows = table_rows(tbl);
        assert_eq!(rows.len(), 2);
        assert_eq!(row_cells(rows[0]).len(), 3);
        assert_eq!(row_cells(rows[1]).len(), 3);
        let mut padded_cell_text = String::new();
        collect_text(row_cells(rows[0])[2], &mut padded_cell_text);
        assert_eq!(padded_cell_text, "");

        validate_package_invariants(store.package()).expect("valid package invariants");

        // Convert Table -> Text with Tab round-trips rows, and undo/redo stays atomic.
        store
            .transact([TreeDocOp::ConvertTableToText {
                table_id: tbl_id,
                separator: TextTableSeparator::Tab,
            }])
            .expect("convert table to tab text");
        assert!(store.index().tables().is_empty());
        let rt_paras = store.index().paragraphs().to_vec();
        assert_eq!(
            crate::revision_view::project_final_paragraph_text(
                find_element_in_part(store.package().main_part(), rt_paras[0]).unwrap()
            ),
            "Name\tScore\t"
        );
        assert_eq!(
            crate::revision_view::project_final_paragraph_text(
                find_element_in_part(store.package().main_part(), rt_paras[1]).unwrap()
            ),
            "Alice\t95\tPass"
        );
        assert!(store.undo().is_some());
        assert_eq!(store.index().tables().len(), 1);
        assert!(store.redo().is_some());
        assert!(store.index().tables().is_empty());

        // Custom ';' delimiter + Paragraph grouping round-trip.
        let p_after = store.index().paragraphs().to_vec();
        let len_p = p_after.len();
        store
            .transact([TreeDocOp::ConvertTextToTable {
                paragraph_ids: vec![p_after[len_p - 3], p_after[len_p - 2]],
                separator: TextTableSeparator::Other(';'),
                column_count: None,
            }])
            .expect("convert semicolon paragraphs");
        let tbl2_id = store.index().tables()[0];
        store
            .transact([TreeDocOp::ConvertTableToText {
                table_id: tbl2_id,
                separator: TextTableSeparator::Paragraph,
            }])
            .expect("convert table to paragraphs");
        assert!(store.index().tables().is_empty());
        validate_package_invariants(store.package()).expect("valid final invariants");
    }

    #[test]
    fn convert_text_to_table_inserts_trailing_empty_paragraph_guard() {
        use rocx_contracts::TextTableSeparator;

        // Converting the only paragraph in body (before w:sectPr) must synthesize a trailing
        // empty w:p so the package reloads with zero story-ending-table repair warnings.
        let body_only_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>K1,V1</w:t></w:r></w:p>
                <w:sectPr/>
            </w:body></w:document>"#
        );
        let mut trail_store = TreeDocumentStore::new(fixture_pkg(&body_only_xml));
        let only_p = trail_store.index().paragraphs()[0];
        let trail_change = trail_store
            .transact([TreeDocOp::ConvertTextToTable {
                paragraph_ids: vec![only_p],
                separator: TextTableSeparator::Comma,
                column_count: None,
            }])
            .expect("convert sole body paragraph");
        assert_eq!(trail_store.index().tables().len(), 1);
        assert!(trail_change.created_nodes.len() > 1);
        let body_elem = trail_store.package().main_part().root.children[0]
            .as_element()
            .unwrap();
        let body_kinds: Vec<NodeKind> = body_elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|e| e.kind)
            .collect();
        assert_eq!(
            body_kinds,
            vec![NodeKind::Table, NodeKind::Paragraph, NodeKind::Generic]
        );
        let zip_bytes = trail_store.package().to_bytes().expect("serialize");
        let (_, reload_warnings) =
            OoxmlPackage::from_bytes(&zip_bytes, &ResourceLimits::DEFAULT).expect("reload");
        assert!(
            !reload_warnings
                .iter()
                .any(|w| w.message.contains("story-ending table")),
            "unexpected repair warning: {reload_warnings:?}"
        );

        // Trailing existing table after converted paragraph also receives trailing empty w:p after the last table.
        let preceding_tbl_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>K1,V1</w:t></w:r></w:p>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>Tail</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:sectPr/>
            </w:body></w:document>"#
        );
        let mut pre_store = TreeDocumentStore::new(fixture_pkg(&preceding_tbl_xml));
        let pre_p = pre_store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;
        pre_store
            .transact([TreeDocOp::ConvertTextToTable {
                paragraph_ids: vec![pre_p],
                separator: TextTableSeparator::Comma,
                column_count: None,
            }])
            .expect("convert preceding paragraph before trailing table");
        let pre_body = pre_store.package().main_part().root.children[0]
            .as_element()
            .unwrap();
        let pre_kinds: Vec<NodeKind> = pre_body
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|e| e.kind)
            .collect();
        assert_eq!(
            pre_kinds,
            vec![
                NodeKind::Table,
                NodeKind::Table,
                NodeKind::Paragraph,
                NodeKind::Generic
            ]
        );

        // Nested paragraph inside TableCell also preserves trailing empty w:p after conversion.
        let cell_only_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="4800"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>X|Y</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p/>
            </w:body></w:document>"#
        );
        let mut cell_store = TreeDocumentStore::new(fixture_pkg(&cell_only_xml));
        let outer_tbl = find_element_in_part(
            cell_store.package().main_part(),
            cell_store.index().tables()[0],
        )
        .unwrap();
        let outer_tc_id = row_cells(table_rows(outer_tbl)[0])[0].id;
        let inner_p_id = row_cells(table_rows(outer_tbl)[0])[0]
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::Paragraph)
            .unwrap()
            .id;
        cell_store
            .transact([TreeDocOp::ConvertTextToTable {
                paragraph_ids: vec![inner_p_id],
                separator: TextTableSeparator::Other('|'),
                column_count: None,
            }])
            .expect("convert sole paragraph inside cell");
        let updated_tc =
            find_element_in_part(cell_store.package().main_part(), outer_tc_id).unwrap();
        let tc_block_kinds: Vec<NodeKind> = updated_tc
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| matches!(e.kind, NodeKind::Table | NodeKind::Paragraph))
            .map(|e| e.kind)
            .collect();
        assert_eq!(tc_block_kinds, vec![NodeKind::Table, NodeKind::Paragraph]);
    }

    #[test]
    fn convert_text_to_table_rejects_paragraphs_spanning_subdoc() {
        use rocx_contracts::TextTableSeparator;

        use crate::namespaces::RELS_NS;

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>
                <w:p><w:r><w:t>A,B</w:t></w:r></w:p>
                <w:subDoc r:id="rIdSub1"/>
                <w:p><w:r><w:t>C,D</w:t></w:r></w:p>
                <w:p/>
            </w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(fixture_pkg(&doc_xml));
        let paras = store.index().paragraphs().to_vec();
        assert!(matches!(
            store.transact([TreeDocOp::ConvertTextToTable {
                paragraph_ids: vec![paras[0], paras[1]],
                separator: TextTableSeparator::Comma,
                column_count: None,
            }]),
            Err(StoreRejection::InvalidOperation(_))
        ));
    }

    #[test]
    fn table_advanced_look_row_column_and_cell_properties_roundtrip_and_undo() {
        use super::{
            TableAlignment, TableCellHorizontalAlignment, TableCellMarginsSpec,
            TableCellVerticalAlignment, TableFloatingPositionSpec, TableLookSpec,
            TableRowHeightRule, TableWidthUnit, find_tbl_pr, find_tc_pr, find_tr_pr,
        };

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>R0C0</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>R0C1</w:t></w:r></w:p></w:tc>
                    </w:tr>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>R1C0</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>R1C1</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:p/>
            </w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(fixture_pkg(&doc_xml));
        let tbl_id = store.index().tables()[0];
        let tbl = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
        let row0_id = table_rows(tbl)[0].id;
        let row1_id = table_rows(tbl)[1].id;
        let c00 = row_cells(table_rows(tbl)[0])[0].id;
        let c11 = row_cells(table_rows(tbl)[1])[1].id;

        store
            .transact([TreeDocOp::SetTableLookAndOptions {
                table_id: tbl_id,
                look: Some(TableLookSpec {
                    first_row: true,
                    last_row: false,
                    first_column: true,
                    last_column: false,
                    no_h_band: false,
                    no_v_band: true,
                }),
                auto_fit: Some(false),
                width: Some((4500, TableWidthUnit::Pct)),
                indent_twips: Some(360),
                default_cell_margins: Some(TableCellMarginsSpec {
                    top: Some(80),
                    bottom: Some(80),
                    left: Some(120),
                    right: Some(120),
                }),
                cell_spacing_twips: Some(Some(40)),
                floating_position: Some(Some(TableFloatingPositionSpec {
                    horz_anchor: Some("margin".to_owned()),
                    vert_anchor: Some("text".to_owned()),
                    tblp_x_spec: Some("center".to_owned()),
                    tblp_y: Some(144),
                    overlap: Some("never".to_owned()),
                    ..Default::default()
                })),
                caption: Some(Some("Budget".to_owned())),
                description: Some(Some("Quarterly numbers".to_owned())),
            }])
            .expect("apply SetTableLookAndOptions");

        let tbl_after = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
        let tbl_pr = find_tbl_pr(tbl_after).unwrap();
        assert_eq!(
            tbl_pr
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("tblLook"))
                .and_then(|e| e.wml_attr("val")),
            Some("04A0")
        );
        assert!(
            tbl_pr
                .children
                .iter()
                .any(|n| n.as_element().is_some_and(|e| e.is_wml("tblpPr")))
        );

        // Row properties (including horizontal & vertical alignment).
        store
            .transact([TreeDocOp::SetTableRowProperties {
                row_ids: vec![row0_id],
                height_twips: Some(Some(600)),
                height_rule: Some(TableRowHeightRule::Exact),
                cant_split: Some(true),
                is_header: Some(true),
                row_alignment: Some(Some(TableAlignment::Center)),
                cell_h_align: Some(TableCellHorizontalAlignment::Right),
                cell_v_align: Some(Some(TableCellVerticalAlignment::Center)),
            }])
            .expect("apply SetTableRowProperties");
        let tbl_r = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
        let tr0 = table_rows(tbl_r)[0];
        let tr_pr0 = find_tr_pr(tr0).unwrap();
        assert!(
            tr_pr0
                .children
                .iter()
                .any(|n| n.as_element().is_some_and(|e| e.is_wml("cantSplit")))
        );
        assert!(
            tr_pr0
                .children
                .iter()
                .any(|n| n.as_element().is_some_and(|e| e.is_wml("tblHeader")))
        );
        let tc00 = find_element_in_part(store.package().main_part(), c00).unwrap();
        let p00 = tc00
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::Paragraph)
            .unwrap();
        assert_eq!(
            p00.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("pPr"))
                .and_then(|p| p
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| e.is_wml("jc")))
                .and_then(|jc| jc.wml_attr("val")),
            Some("right")
        );
        assert_eq!(
            find_tc_pr(tc00)
                .and_then(|p| p
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| e.is_wml("vAlign")))
                .and_then(|v| v.wml_attr("val")),
            Some("center")
        );

        // Column & Cell properties + noWrap + tcMar reset.
        store
            .transact([TreeDocOp::SetTableColumnProperties {
                table_id: tbl_id,
                col_index: 1,
                width: Some((3000, TableWidthUnit::Dxa)),
                cell_h_align: Some(TableCellHorizontalAlignment::Center),
                cell_v_align: Some(Some(TableCellVerticalAlignment::Bottom)),
            }])
            .expect("apply SetTableColumnProperties");
        store
            .transact([TreeDocOp::SetTableCellProperties {
                cell_ids: vec![c11],
                width: Some((2500, TableWidthUnit::Pct)),
                margins: Some(Some(TableCellMarginsSpec {
                    top: Some(100),
                    bottom: Some(100),
                    left: Some(150),
                    right: Some(150),
                })),
                wrap_text: Some(false),
                v_align: Some(Some(TableCellVerticalAlignment::Top)),
                h_align: Some(TableCellHorizontalAlignment::Both),
            }])
            .expect("apply SetTableCellProperties");

        let c11_el = find_element_in_part(store.package().main_part(), c11).unwrap();
        let c11_pr = find_tc_pr(c11_el).unwrap();
        assert!(
            c11_pr
                .children
                .iter()
                .any(|n| n.as_element().is_some_and(|e| e.is_wml("noWrap")))
        );
        assert!(
            c11_pr
                .children
                .iter()
                .any(|n| n.as_element().is_some_and(|e| e.is_wml("tcMar")))
        );

        // Clear tcMar back to default margins and re-enable wrapping.
        store
            .transact([TreeDocOp::SetTableCellProperties {
                cell_ids: vec![c11],
                width: None,
                margins: Some(None),
                wrap_text: Some(true),
                v_align: None,
                h_align: None,
            }])
            .expect("clear tcMar and re-enable wrap");
        let c11_cleared = find_element_in_part(store.package().main_part(), c11).unwrap();
        let c11_pr_cleared = find_tc_pr(c11_cleared).unwrap();
        assert!(
            !c11_pr_cleared
                .children
                .iter()
                .any(|n| n.as_element().is_some_and(|e| e.is_wml("noWrap")))
        );
        assert!(
            !c11_pr_cleared
                .children
                .iter()
                .any(|n| n.as_element().is_some_and(|e| e.is_wml("tcMar")))
        );

        // Undo brings back noWrap and tcMar cleanly.
        store.undo().expect("undo cell reset");
        let c11_undone = find_element_in_part(store.package().main_part(), c11).unwrap();
        assert!(
            find_tc_pr(c11_undone)
                .unwrap()
                .children
                .iter()
                .any(|n| n.as_element().is_some_and(|e| e.is_wml("noWrap")))
        );

        // Clear floating position removes tblpPr and tblOverlap.
        store
            .transact([TreeDocOp::SetTableLookAndOptions {
                table_id: tbl_id,
                look: None,
                auto_fit: None,
                width: None,
                indent_twips: None,
                default_cell_margins: None,
                cell_spacing_twips: None,
                floating_position: Some(None),
                caption: None,
                description: None,
            }])
            .expect("clear floating position");
        let tbl_unwrapped = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
        assert!(
            !find_tbl_pr(tbl_unwrapped)
                .unwrap()
                .children
                .iter()
                .any(|n| n.as_element().is_some_and(|e| e.is_wml("tblpPr")))
        );

        // Validation rejections.
        assert!(
            store
                .transact([TreeDocOp::SetTableColumnProperties {
                    table_id: tbl_id,
                    col_index: 99,
                    width: None,
                    cell_h_align: None,
                    cell_v_align: None,
                }])
                .is_err()
        );
        assert!(
            store
                .transact([TreeDocOp::SetTableRowProperties {
                    row_ids: vec![row1_id],
                    height_twips: Some(Some(-5)),
                    height_rule: None,
                    cant_split: None,
                    is_header: None,
                    row_alignment: None,
                    cell_h_align: None,
                    cell_v_align: None,
                }])
                .is_err()
        );
    }

    #[test]
    fn table_bidi_visual_diagonal_borders_spacing_and_captions_honor_schema_order() {
        use super::{find_tbl_pr, find_tc_pr};

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
              <w:tbl>
                <w:tblPr>
                  <w:tblStyle w:val="TableGrid"/>
                  <w:tblW w:w="6000" w:type="dxa"/>
                  <w:jc w:val="left"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                  <w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                  <w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
                </w:tr>
              </w:tbl>
            </w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(fixture_pkg(&doc_xml));
        let tbl_id = store.index().tables()[0];
        let tbl = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
        let c00 = row_cells(table_rows(tbl)[0])[0].id;

        // 1) SetTableBidiVisual inserts <w:bidiVisual/> in CT_TBLPR_SEQUENCE order (after tblStyle, before tblW/jc).
        store
            .transact([TreeDocOp::SetTableBidiVisual {
                table_id: tbl_id,
                bidi_visual: true,
            }])
            .expect("enable bidiVisual");
        let tbl_1 = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
        let pr_1 = find_tbl_pr(tbl_1).unwrap();
        let names_1: Vec<&str> = pr_1
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|e| e.local_name.as_ref())
            .collect();
        assert_eq!(names_1, vec!["tblStyle", "bidiVisual", "tblW", "jc"]);

        // Disable bidiVisual removes element; undo restores it.
        store
            .transact([TreeDocOp::SetTableBidiVisual {
                table_id: tbl_id,
                bidi_visual: false,
            }])
            .expect("disable bidiVisual");
        let tbl_2 = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
        assert!(
            !find_tbl_pr(tbl_2)
                .unwrap()
                .children
                .iter()
                .any(|n| n.as_element().is_some_and(|e| e.is_wml("bidiVisual")))
        );
        store.undo().expect("undo disable bidiVisual");
        let tbl_2u = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
        assert!(
            find_tbl_pr(tbl_2u)
                .unwrap()
                .children
                .iter()
                .any(|n| n.as_element().is_some_and(|e| e.is_wml("bidiVisual")))
        );

        // 2) SetTableCellBorders writes tl2br/tr2bl in CT_TC_BORDERS_SEQUENCE order, while SetTableProperties rejects them.
        assert!(
            store
                .transact([TreeDocOp::SetTableProperties {
                    table_id: tbl_id,
                    style_id: None,
                    alignment: None,
                    width_twips: None,
                    borders: Some(vec![TableBorderWrite::new(TableBorderEdge::Tl2Br, "single")]),
                    header_row_count: None,
                }])
                .is_err()
        );
        let mut b_tl = TableBorderWrite::new(TableBorderEdge::Tl2Br, "single");
        b_tl.color = Some("CC0000".to_owned());
        b_tl.size_eighths_pt = Some(8);
        let mut b_tr = TableBorderWrite::new(TableBorderEdge::Tr2Bl, "double");
        b_tr.color = Some("00CC00".to_owned());
        b_tr.size_eighths_pt = Some(12);
        let b_top = TableBorderWrite::new(TableBorderEdge::Top, "single");
        store
            .transact([TreeDocOp::SetTableCellBorders {
                cell_ids: vec![c00],
                borders: vec![b_tr, b_top, b_tl],
            }])
            .expect("set cell diagonal borders");
        let cell_after = find_element_in_part(store.package().main_part(), c00).unwrap();
        let tc_borders = find_tc_pr(cell_after)
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("tcBorders"))
            .unwrap();
        let border_names: Vec<&str> = tc_borders
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|e| e.local_name.as_ref())
            .collect();
        assert_eq!(border_names, vec!["top", "tl2br", "tr2bl"]);

        // 3) SetTableLookAndOptions sets tblCellSpacing, tblCaption, tblDescription in schema order and clears them cleanly.
        store
            .transact([TreeDocOp::SetTableLookAndOptions {
                table_id: tbl_id,
                look: None,
                auto_fit: None,
                width: None,
                indent_twips: None,
                default_cell_margins: None,
                cell_spacing_twips: Some(Some(80)),
                floating_position: None,
                caption: Some(Some("Budget Summary".to_owned())),
                description: Some(Some("Annual figures".to_owned())),
            }])
            .expect("set spacing and captions");
        let tbl_3 = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
        let pr_3 = find_tbl_pr(tbl_3).unwrap();
        let names_3: Vec<&str> = pr_3
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|e| e.local_name.as_ref())
            .collect();
        assert_eq!(
            names_3,
            vec![
                "tblStyle",
                "bidiVisual",
                "tblW",
                "jc",
                "tblCellSpacing",
                "tblCaption",
                "tblDescription"
            ]
        );
        store
            .transact([TreeDocOp::SetTableLookAndOptions {
                table_id: tbl_id,
                look: None,
                auto_fit: None,
                width: None,
                indent_twips: None,
                default_cell_margins: None,
                cell_spacing_twips: Some(None),
                floating_position: None,
                caption: Some(None),
                description: Some(None),
            }])
            .expect("clear spacing and captions");
        let tbl_4 = find_element_in_part(store.package().main_part(), tbl_id).unwrap();
        let names_4: Vec<&str> = find_tbl_pr(tbl_4)
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|e| e.local_name.as_ref())
            .collect();
        assert_eq!(names_4, vec!["tblStyle", "bidiVisual", "tblW", "jc"]);
    }
}
