use std::sync::Arc;

use rocx_contracts::{
    AuthorColorIndex, MarkupFilter, MarkupViewMode, NodeId, PartId, RevisionDecoration,
    RevisionKind, Twips,
};
use rocx_store::{
    MAX_MCE_DEPTH, MceContext, MceScope, NodeKind, OoxmlElement, OoxmlNode, TableStyleRegion,
    XmlNamespace, project_table_cell_for_markup_mode,
};

use super::{MAX_TABLE_CELLS, MAX_TABLE_COLS, MAX_TABLE_ROWS, MIN_COLUMN_PT, TablePassServices};
use crate::cascade::{
    PartialMarginsPt, StyleCascade, TableLookFlags, effective_p_pr_for_mode,
    effective_tbl_grid_for_mode, effective_tbl_pr_ex_for_mode, effective_tbl_pr_for_mode,
    effective_tc_pr_for_mode, effective_tc_pr_for_mode_arc, effective_tr_pr_for_mode,
    last_wml_child, on_off_str, parse_margin_container, parse_twips_measure,
};
use crate::limits::MAX_PARAGRAPH_SPACING_PT;
use crate::line_break::{attr_twips_f64, find_wml_child, wml_attr};
use crate::theme::RgbColor;
use crate::walker::{
    MarkupCatalog, StoryBlock, StoryTable, block_revision_kind, elem_author_opt,
    rev_author_visible, walk_table_cell_blocks_with_scope_for_mode,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TableAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum TblWidth {
    Auto,
    Dxa(f64),
    Pct(f64),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct CellMargins {
    pub(super) top: f64,
    pub(super) left: f64,
    pub(super) bottom: f64,
    pub(super) right: f64,
}

impl Default for CellMargins {
    fn default() -> Self {
        Self {
            top: 0.0,
            left: 0.5,
            bottom: 0.0,
            right: 0.5,
        }
    }
}

impl CellMargins {
    pub(super) fn apply_partial(&mut self, p: PartialMarginsPt) {
        if let Some(v) = p.top {
            self.top = v;
        }
        if let Some(v) = p.left {
            self.left = v;
        }
        if let Some(v) = p.bottom {
            self.bottom = v;
        }
        if let Some(v) = p.right {
            self.right = v;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum VMergeKind {
    Restart,
    Continue,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum RowHeightSpec {
    Auto,
    AtLeast(f64),
    Exact(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CellVAlign {
    Top,
    Center,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FloatHorzAnchor {
    Text,
    Margin,
    Page,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FloatVertAnchor {
    Text,
    Margin,
    Page,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FloatXSpec {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FloatYSpec {
    Inline,
    Top,
    Center,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct TableFloatSpec {
    pub(super) horz_anchor: FloatHorzAnchor,
    pub(super) vert_anchor: FloatVertAnchor,
    pub(super) x_spec: Option<FloatXSpec>,
    pub(super) x_pt: f64,
    pub(super) y_spec: Option<FloatYSpec>,
    pub(super) y_pt: f64,
    pub(super) left_from_text_pt: f64,
    pub(super) right_from_text_pt: f64,
    pub(super) top_from_text_pt: f64,
    pub(super) bottom_from_text_pt: f64,
    pub(super) overlap_never: bool,
}

#[derive(Debug, Clone)]
pub(super) struct ParsedCell {
    pub(super) node_id: NodeId,
    pub(super) tc_pr: Option<Arc<OoxmlElement>>,
    pub(super) col_start: usize,
    pub(super) grid_span: usize,
    pub(super) row_span: usize,
    pub(super) vmerge_end_row: usize,
    pub(super) is_vmerge_continue: bool,
    pub(super) vmerge_anchor: Option<(usize, usize)>,
    pub(super) preferred_w: TblWidth,
    pub(super) regions: Vec<TableStyleRegion>,
    pub(super) margins: CellMargins,
    pub(super) shading: Option<RgbColor>,
    pub(super) shading_pattern: Option<crate::model::ShadingPatternSpec>,
    pub(super) v_align: CellVAlign,
    pub(super) text_direction: rocx_fonts::TextDirection,
    pub(super) no_wrap: bool,
    pub(super) fit_text: bool,
    pub(super) hide_mark: bool,
    pub(super) borders: super::borders::CellBorderBox,
    pub(super) raw_blocks: Vec<StoryBlock>,
    pub(super) enclosing_rev: Option<(RevisionKind, Option<String>)>,
    pub(super) allow_del_text: bool,
    pub(super) change_bar_author: Option<AuthorColorIndex>,
    pub(super) cell_rev_decoration: Option<RevisionDecoration>,
    pub(super) vmerge_kind: Option<VMergeKind>,
}

#[derive(Debug, Clone)]
pub(super) struct ParsedRow {
    pub(super) node_id: NodeId,
    pub(super) is_tbl_header: bool,
    pub(super) cant_split: bool,
    pub(super) height_spec: RowHeightSpec,
    pub(super) cell_spacing_pt: f64,
    pub(super) grid_before: usize,
    pub(super) grid_after: usize,
    pub(super) w_before: TblWidth,
    pub(super) w_after: TblWidth,
    pub(super) row_ex_borders: Option<super::borders::TableBorderBox>,
    pub(super) cells: Vec<ParsedCell>,
    pub(super) change_bar_author: Option<AuthorColorIndex>,
}

#[derive(Debug, Clone)]
pub(super) struct ParsedTable {
    pub(super) node_id: NodeId,
    pub(super) part_id: PartId,
    pub(super) table_style_id: Option<String>,
    pub(super) tbl_w: TblWidth,
    pub(super) is_fixed_layout: bool,
    pub(super) bidi_visual: bool,
    pub(super) align: TableAlign,
    pub(super) indent_pt: f64,
    pub(super) cell_spacing_pt: f64,
    pub(super) caption: Option<Arc<str>>,
    pub(super) description: Option<Arc<str>>,
    pub(super) float_spec: Option<TableFloatSpec>,
    pub(super) col_count: usize,
    pub(super) grid_cols_pt: Vec<f64>,
    pub(super) table_borders: super::borders::TableBorderBox,
    pub(super) rows: Vec<ParsedRow>,
    pub(super) slot_map: Vec<Vec<Option<(usize, usize)>>>,
    pub(super) table_change_bar_author: Option<AuthorColorIndex>,
    pub(super) use_single_border_for_contiguous_cells: bool,
}

mod table_structure;
pub(crate) use self::table_structure::collect_table_cells_with_scope_for_scan;
pub(super) use self::table_structure::parse_table_structure;
use self::table_structure::{resolve_row_revision_state, unwrap_wml_elements};

mod solve_autofit_widths;
use self::solve_autofit_widths::{
    find_tbl_grid, find_tbl_pr, find_wml_child_arc, parse_width_elem,
    propagate_vmerge_bottom_borders, read_grid_skip, read_raw_grid_span, read_row_height,
    read_table_width, read_tbl_grid, read_tr_flag, read_vmerge, resolve_all_cell_borders,
};
pub(super) use self::solve_autofit_widths::{
    resolve_vmerge_groups, resolve_width_against, solve_column_widths,
};

mod infer_framed_table;
use self::infer_framed_table::{
    infer_framed_table_float_spec, parse_cell_spacing_elem, parse_tbl_p_pr, read_bidi_visual,
    read_is_fixed_layout, read_table_align, read_table_cell_spacing, read_table_indent,
    read_tbl_text_attr,
};

struct RowBuildCtx<'a> {
    tbl_look: TableLookFlags,
    base_margins: CellMargins,
    table_cell_spacing_pt: f64,
    table_shd: (Option<RgbColor>, Option<crate::model::ShadingPatternSpec>),
    table_borders: &'a super::borders::TableBorderBox,
    style_chain: &'a [(
        &'a rocx_store::StyleDefinition,
        &'a crate::cascade::StyleTableMargins,
    )],
    cascade: &'a StyleCascade,
    mode: MarkupViewMode,
    filter: &'a MarkupFilter,
    catalog: &'a MarkupCatalog,
}

struct RawCell {
    elem: Arc<OoxmlElement>,
    mce_scope: MceScope,
    enclosing_rev: Option<(RevisionKind, Option<String>)>,
    allow_del_text: bool,
    cell_rev_decoration: Option<RevisionDecoration>,
    vmerge_override: Option<Option<VMergeKind>>,
}

struct RawRow {
    elem: Arc<OoxmlElement>,
    tr_pr: Option<Arc<OoxmlElement>>,
    tbl_pr_ex: Option<Arc<OoxmlElement>>,
    cells: Vec<RawCell>,
    row_rev: Option<(RevisionKind, Option<String>)>,
    allow_del_text: bool,
    change_bar_author: Option<AuthorColorIndex>,
}

struct UnwrappedElem {
    elem: Arc<OoxmlElement>,
    mce_scope: MceScope,
    enclosing_rev: Option<(RevisionKind, Option<String>)>,
    allow_del_text: bool,
}

struct UnwrapCtx<'a> {
    target_kind: NodeKind,
    target_local: &'a str,
    mode: MarkupViewMode,
    filter: &'a MarkupFilter,
    out: Vec<UnwrappedElem>,
    hidden_simple_del_authors: Vec<(usize, Option<String>)>,
}

struct RowRevInput<'a> {
    tr_pr: Option<&'a OoxmlElement>,
    tbl_pr_ex: Option<&'a OoxmlElement>,
    wrapper_rev: Option<(RevisionKind, Option<String>)>,
    wrapper_allow_del: bool,
    story_rev: Option<&'a (RevisionKind, Option<String>)>,
    story_allow_del: bool,
    mode: MarkupViewMode,
    filter: &'a MarkupFilter,
    catalog: &'a MarkupCatalog,
}

enum RowRevOutcome {
    Keep {
        row_rev: Option<(RevisionKind, Option<String>)>,
        allow_del_text: bool,
        change_bar_author: Option<AuthorColorIndex>,
    },
    Skip {
        hidden_simple_del_author: Option<Option<String>>,
    },
}

fn collect_raw_rows(
    story: &StoryTable,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    catalog: &MarkupCatalog,
) -> Vec<RawRow> {
    let mut row_ctx = UnwrapCtx {
        target_kind: NodeKind::TableRow,
        target_local: "tr",
        mode,
        filter,
        out: Vec::new(),
        hidden_simple_del_authors: Vec::new(),
    };
    unwrap_wml_elements(
        &story.element.children,
        &mut row_ctx,
        0,
        None,
        false,
        &story.mce_scope,
    );

    let mut hidden_del_markers: Vec<(usize, Option<String>)> = Vec::new();
    let mut hidden_cursor = 0usize;
    let mut out = Vec::new();
    let mut total_cells = 0usize;

    for (raw_idx, wrapped_tr) in row_ctx.out.into_iter().take(MAX_TABLE_ROWS).enumerate() {
        while let Some((h_pos, h_auth)) = row_ctx.hidden_simple_del_authors.get(hidden_cursor)
            && *h_pos <= raw_idx
        {
            hidden_del_markers.push((out.len(), h_auth.clone()));
            hidden_cursor += 1;
        }
        let tr = wrapped_tr.elem;
        let tr_pr = find_wml_child_arc(&tr, "trPr");
        let tbl_pr_ex = find_wml_child_arc(&tr, "tblPrEx");

        let (row_rev, allow_del_text, mut change_bar_author) =
            match resolve_row_revision_state(RowRevInput {
                tr_pr: tr_pr.as_deref(),
                tbl_pr_ex: tbl_pr_ex.as_deref(),
                wrapper_rev: wrapped_tr.enclosing_rev,
                wrapper_allow_del: wrapped_tr.allow_del_text,
                story_rev: story.enclosing_block_rev.as_ref(),
                story_allow_del: story.block_allow_del_text,
                mode,
                filter,
                catalog,
            }) {
                RowRevOutcome::Keep {
                    row_rev,
                    allow_del_text,
                    change_bar_author,
                } => (row_rev, allow_del_text, change_bar_author),
                RowRevOutcome::Skip {
                    hidden_simple_del_author,
                } => {
                    if let Some(auth) = hidden_simple_del_author {
                        hidden_del_markers.push((out.len(), auth));
                    }
                    continue;
                }
            };

        let mut cell_ctx = UnwrapCtx {
            target_kind: NodeKind::TableCell,
            target_local: "tc",
            mode,
            filter,
            out: Vec::new(),
            hidden_simple_del_authors: Vec::new(),
        };
        unwrap_wml_elements(
            &tr.children,
            &mut cell_ctx,
            0,
            row_rev.as_ref(),
            allow_del_text,
            &wrapped_tr.mce_scope,
        );
        total_cells = total_cells.saturating_add(cell_ctx.out.len());
        if total_cells > MAX_TABLE_CELLS {
            break;
        }
        if let Some((_, auth)) = cell_ctx.hidden_simple_del_authors.first() {
            change_bar_author
                .get_or_insert_with(|| catalog.color_for_author(auth.as_deref().unwrap_or("")));
        }
        let mut cells = Vec::with_capacity(cell_ctx.out.len());
        for c in cell_ctx.out {
            let raw_tc_pr = find_wml_child_arc(&c.elem, "tcPr");
            let proj = project_table_cell_for_markup_mode(raw_tc_pr.as_deref(), mode, filter);
            if let Some(cb_auth) = proj.change_bar_author.as_deref() {
                change_bar_author.get_or_insert_with(|| catalog.color_for_author(cb_auth));
            }
            if !proj.include_cell {
                continue;
            }
            let cell_rev_decoration = proj.revision_kind.map(|kind| RevisionDecoration {
                kind,
                author_color: catalog
                    .color_for_author(proj.revision_author.as_deref().unwrap_or("")),
            });
            let enclosing_rev = if matches!(
                proj.revision_kind,
                Some(RevisionKind::TableCellInsert | RevisionKind::TableCellDelete)
            ) {
                proj.revision_kind
                    .map(|k| (k, proj.revision_author.clone()))
                    .or(c.enclosing_rev)
            } else {
                c.enclosing_rev
            };
            let vmerge_override = proj.use_vmerge_orig.then(|| {
                proj.vmerge_orig.as_deref().map(|val| match val {
                    "restart" | "rest" => VMergeKind::Restart,
                    _ => VMergeKind::Continue,
                })
            });
            cells.push(RawCell {
                elem: c.elem,
                mce_scope: c.mce_scope,
                enclosing_rev,
                allow_del_text: c.allow_del_text || proj.allow_del_text,
                cell_rev_decoration,
                vmerge_override,
            });
        }
        out.push(RawRow {
            elem: tr,
            tr_pr,
            tbl_pr_ex,
            cells,
            row_rev,
            allow_del_text,
            change_bar_author,
        });
    }
    while let Some((_, h_auth)) = row_ctx.hidden_simple_del_authors.get(hidden_cursor) {
        hidden_del_markers.push((out.len(), h_auth.clone()));
        hidden_cursor += 1;
    }
    if !out.is_empty() {
        for (pos, auth) in hidden_del_markers {
            let target_idx = pos.min(out.len() - 1);
            out[target_idx]
                .change_bar_author
                .get_or_insert_with(|| catalog.color_for_author(auth.as_deref().unwrap_or("")));
        }
    }
    out
}

type RowStyleTuple<'a> = (
    Option<&'a OoxmlElement>,
    Option<PartialMarginsPt>,
    (Option<RgbColor>, Option<crate::model::ShadingPatternSpec>),
);
