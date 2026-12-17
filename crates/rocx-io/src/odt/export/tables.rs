//! OOXML table (`<w:tbl>`) resolution and ODF `<table:table>` export.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use rocx_layout::{TableLookFlags, ThemeCatalog};
use rocx_store::{
    MAX_MCE_DEPTH, MAX_STYLE_CHAIN_DEPTH, MceContext, MceScope, OoxmlElement, StyleDefinition,
    StyleKind, TableBorderEdge, TableBorderWrite, TableStyleConditional, TableStyleRegion,
};

use crate::IoError;
use crate::limits::MAX_ODT_NESTING_DEPTH;
use crate::odt::export::story::{CellStyleOverrides, StoryCtx, emit_story_block_slice};
use crate::odt::export::styles::{
    ExportStyleScope, OdfParaStyleSpec, OdfTextStyleSpec, resolve_shading_from_map,
    resolve_wml_color_attr_key, warn_loss, wml_attr_map,
};
use crate::odt::export::xml::{
    child_elements, esc_attr, find_wml_child, parse_wml_i32, parse_wml_u32, wml_on_off,
};
use crate::odt::units::{format_odf_border, ooxml_color_to_odf, twips_to_odf_pt};

const CONDITION_PRECEDENCE: [TableStyleRegion; 13] = [
    TableStyleRegion::WholeTable,
    TableStyleRegion::Band1Vert,
    TableStyleRegion::Band2Vert,
    TableStyleRegion::Band1Horz,
    TableStyleRegion::Band2Horz,
    TableStyleRegion::FirstCol,
    TableStyleRegion::LastCol,
    TableStyleRegion::FirstRow,
    TableStyleRegion::LastRow,
    TableStyleRegion::NeCell,
    TableStyleRegion::NwCell,
    TableStyleRegion::SeCell,
    TableStyleRegion::SwCell,
];

#[derive(Debug, Clone, Default)]
struct ResolvedTableBox {
    top: Option<String>,
    left: Option<String>,
    bottom: Option<String>,
    right: Option<String>,
    inside_h: Option<String>,
    inside_v: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct ResolvedCellMargins {
    top: Option<i32>,
    left: Option<i32>,
    bottom: Option<i32>,
    right: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VMergeKind {
    None,
    Restart,
    Continue,
}

struct PlannedCell<'a> {
    elem: &'a OoxmlElement,
    mce_scope: MceScope,
    col_start: usize,
    grid_span: usize,
    row_span: usize,
    is_covered_vmerge: bool,
}

struct PlannedRow<'a> {
    tr_pr: Option<&'a OoxmlElement>,
    is_header: bool,
    grid_before: usize,
    grid_after: usize,
    cells: Vec<PlannedCell<'a>>,
}

/// Page break hints folded onto an exported `<table:table>`.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct TableBreakFlags {
    pub(super) before_page: bool,
    pub(super) after_page: bool,
}

mod export_table;
pub(super) use self::export_table::export_table;

mod cell;
use self::cell::{
    active_conditionals_for_cell, apply_border_elem, apply_border_writes, apply_margin_elem,
    resolve_cell_bg, resolve_cell_borders, resolve_cell_margins, resolve_cell_text_direction,
    resolve_cell_valign,
};

struct TableEmitEnv<'a> {
    style_chain: &'a [StyleDefinition],
    tbl_look: TableLookFlags,
    row_count: usize,
    col_count: usize,
    grid_cols: &'a [i32],
    base_table_box: &'a ResolvedTableBox,
    base_margins: &'a ResolvedCellMargins,
}
