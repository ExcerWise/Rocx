use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use kurbo::Rect;
use rocx_contracts::{AuthorColorIndex, NodeId, PartId};

use super::borders::{
    BorderRunEdges, FragRowSlice, emit_fragment_borders, emit_table_perimeter_borders,
    push_diagonal_borders, push_separated_cell_borders,
};
use super::grid::{
    CellVAlign, FloatHorzAnchor, FloatVertAnchor, FloatXSpec, FloatYSpec, ParsedRow, ParsedTable,
    RowHeightSpec, TableAlign, TableFloatSpec, parse_table_structure, solve_column_widths,
};
use super::{ParaCommentSpan, TablePassServices};
use crate::LayoutError;
use crate::cascade::effective_p_pr_for_mode;
use crate::compat::{CompatibilityProfile, CompatibilityRule};
use crate::drawing::{
    AnchorResolveCtx, DrawingWrapKind, DrawingWrapPaddingPt, DrawingWrapText, WrapObstacle,
    resolve_anchor_placement,
};
use crate::fields::{
    FieldEvalCtx, FieldSettlementState, ResolvedInlinePiece,
    resolve_paragraph_tokens_with_citation_positions,
};
use crate::limits::{MAX_PARAGRAPH_SPACING_PT, MAX_TABLE_DEPTH};
use crate::line_break::{
    ActiveColumnPage, BuildParagraphInput, BuiltParagraphLines, NoteMarkContext, PaginationCursor,
    ParagraphBorderSuppression, PrewalkedParagraph, advance_column_or_page_cursor,
    advance_paragraph_marker, at_column_top, border_group_matches,
    build_paragraph_decorations_with_suppression, build_paragraph_lines,
    compute_inter_paragraph_gap, count_fitting_lines, default_page_info,
    effective_para_style_for_page, extract_outline_level, find_wml_child,
    measure_pieces_min_max_width, next_para_continues_border_group, para_bottom_border_pad_pt,
    para_top_border_pad_pt, record_settled_para_metadata, translate_line_box, wml_attr,
};
use crate::model::{
    AnchorPlacement, BlockBox, BorderBox, ParagraphBox, ShadingBox, ShadingKind, TableBox,
    TableCellBox, TableRowBox,
};
use crate::numbering::ResolvedListItem;
use crate::walker::{
    MarkupWalkOptions, StoryBlock, StoryParagraph, walk_paragraph_inlines_for_story,
};

#[derive(Debug, Clone)]
struct CellRawParagraph {
    pre: PrewalkedParagraph,
    pieces: Vec<ResolvedInlinePiece>,
    marker: Option<ResolvedListItem>,
    tc_entries: Vec<(String, u8, Option<String>)>,
    xe_entries: Vec<crate::fields::CollectedXeField>,
    seq_entries: Vec<(String, u32)>,
    ta_entries: Vec<crate::fields::CollectedTaField>,
    self_stat_words: u64,
    self_stat_chars: u64,
    citation_positions: Vec<(usize, String)>,
}

#[derive(Debug, Clone)]
enum CellRawItem {
    Paragraph(Box<CellRawParagraph>),
    NestedTable(super::StoryTable),
}

#[derive(Debug, Clone)]
pub(crate) enum CellBuiltBlock {
    Paragraph(Box<BuiltParagraphLines>),
    NestedTable(Box<PreparedTable>),
}

#[derive(Debug, Clone)]
pub(crate) struct PreparedTable {
    parsed: ParsedTable,
    col_widths_pt: Vec<f64>,
    table_width_pt: f64,
    table_x0_offset_pt: f64,
    row_heights_pt: Vec<f64>,
    cell_blocks: Vec<Vec<Vec<CellBuiltBlock>>>,
    cell_content_heights: Vec<Vec<f64>>,
    header_count: usize,
    header_height_pt: f64,
    allow_space_of_same_style_in_table: bool,
}

impl PreparedTable {
    pub(crate) fn total_height_pt(&self) -> f64 {
        self.row_heights_pt.iter().sum()
    }

    pub(crate) fn first_row_height_pt(&self) -> f64 {
        self.row_heights_pt.first().copied().unwrap_or(14.0)
    }

    pub(crate) const fn node_id(&self) -> super::NodeId {
        self.parsed.node_id
    }

    pub(crate) const fn is_floating(&self) -> bool {
        self.parsed.float_spec.is_some()
    }

    pub(crate) fn is_float_vert_anchor_text(&self) -> bool {
        self.parsed
            .float_spec
            .is_some_and(|fp| fp.vert_anchor == FloatVertAnchor::Text)
    }

    pub(crate) fn collect_comment_spans(
        &self,
        out: &mut BTreeMap<(PartId, NodeId), Vec<ParaCommentSpan>>,
    ) {
        for row in &self.cell_blocks {
            for cell in row {
                for blk in cell {
                    match blk {
                        CellBuiltBlock::Paragraph(p) => {
                            p.collect_comment_spans(out);
                        }
                        CellBuiltBlock::NestedTable(nt) => {
                            nt.collect_comment_spans(out);
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn count_body_words_and_chars(&self) -> (u64, u64) {
        let mut words = 0u64;
        let mut chars = 0u64;
        for row in &self.cell_blocks {
            for cell in row {
                for blk in cell {
                    match blk {
                        CellBuiltBlock::Paragraph(p) => {
                            let (w, c) = p.body_words_and_chars();
                            words = words.saturating_add(w);
                            chars = chars.saturating_add(c);
                        }
                        CellBuiltBlock::NestedTable(nt) => {
                            let (w, c) = nt.count_body_words_and_chars();
                            words = words.saturating_add(w);
                            chars = chars.saturating_add(c);
                        }
                    }
                }
            }
        }
        (words, chars)
    }

    pub(crate) fn collect_citation_tags(&self, out: &mut Vec<String>) {
        for row in &self.cell_blocks {
            for cell in row {
                for blk in cell {
                    match blk {
                        CellBuiltBlock::Paragraph(p) => {
                            for tag in &p.citation_tags {
                                if !out.iter().any(|existing| existing == tag) {
                                    out.push(tag.clone());
                                }
                            }
                        }
                        CellBuiltBlock::NestedTable(nt) => nt.collect_citation_tags(out),
                    }
                }
            }
        }
    }

    pub(crate) fn has_bookmark_markers(&self) -> bool {
        self.cell_blocks.iter().any(|row| {
            row.iter().any(|cell| {
                cell.iter().any(|blk| match blk {
                    CellBuiltBlock::Paragraph(p) => {
                        !p.bookmark_starts.is_empty()
                            || !p.bookmark_ends.is_empty()
                            || !p.bookmarks.is_empty()
                    }
                    CellBuiltBlock::NestedTable(nt) => nt.has_bookmark_markers(),
                })
            })
        })
    }
}

mod cell;
pub(crate) use self::cell::prepare_table_for_pass;
use self::cell::{
    cell_has_only_empty_paras, cell_para_gap, is_empty_cell_para, row_col_xs_and_bounds,
    row_has_x_offset,
};

mod paginate_table_fragments;
pub(crate) use self::paginate_table_fragments::paginate_table_across_pages;
use self::paginate_table_fragments::{
    count_leading_header_rows, cursor_is_start, is_suppressed_hide_mark_para,
    measure_cell_blocks_height, solve_row_heights, vertical_para_height_pt,
};

mod row;
use self::row::{
    can_row_split_across_pages, compute_separated_cell_rect, emit_fragment_border_runs,
    min_row_slice_height, row_blocked_by_obstacle, slice_row_for_height, take_cell_blocks_within,
};

mod layout_vertical_cell;
use self::layout_vertical_cell::{
    layout_vertical_cell_blocks, materialize_cell_nested_table, materialize_table_box,
};

mod layout_cell_blocks;
use self::layout_cell_blocks::{
    build_col_xs, compute_cell_span_in_fragment, layout_cell_blocks,
    resolve_cell_paragraph_floating_anchors,
};

#[derive(Clone, Copy)]
struct CellBuildFlags {
    no_wrap: bool,
    fit_text: bool,
    depth: usize,
    text_direction: rocx_fonts::TextDirection,
    vert_budget: f64,
}

#[derive(Clone)]
enum CellBlockCursor {
    Line(usize),
    NestedTable {
        row_idx: usize,
        active_row: Option<Box<RowSplitCursor>>,
    },
}

impl Default for CellBlockCursor {
    fn default() -> Self {
        Self::Line(0)
    }
}

#[derive(Clone)]
struct RowSplitCursor {
    row_idx: usize,
    // Per-cell (block_idx, block_cursor)
    cursors: Vec<(usize, CellBlockCursor)>,
    has_emitted_first_frag: bool,
}

struct RowFragBuild {
    src_row_idx: usize,
    is_repeated_header: bool,
    is_row_continuation: bool,
    height_pt: f64,
    // When Some, holds per-cell sliced blocks for a split row.
    cell_slices: Option<Vec<SlicedCellContent>>,
}

struct SlicedCellContent {
    blocks: Vec<CellBuiltBlock>,
    top_margin_pt: f64,
    content_height_pt: f64,
}

const MAX_NESTED_SPLIT_DEPTH: usize = 8;

#[derive(Clone, Copy)]
struct CellSpacingOpts {
    fixed_spacing: bool,
    allow_same_style_space: bool,
}

struct RowSliceResult {
    sliced_cells: Vec<SlicedCellContent>,
    next_cursors: Option<Vec<(usize, CellBlockCursor)>>,
    frag_h: f64,
}

struct TakenNestedRow {
    src_row_idx: usize,
    height_pt: f64,
    cell_slices: Option<Vec<SlicedCellContent>>,
    finished_row: bool,
}

struct NestedSliceResult {
    fragment: Option<PreparedTable>,
    next_cursor: Option<CellBlockCursor>,
    used_h: f64,
}

#[derive(Clone, Copy)]
struct MaterializePos {
    x0: f64,
    y0: f64,
    fixed_spacing: bool,
    allow_same_style_space: bool,
    collect_tc: bool,
}

struct MaterializeCellCtx<'a> {
    ap: &'a ActiveColumnPage,
    table: &'a PreparedTable,
    frag_rows: &'a [RowFragBuild],
    row_y0s: &'a [f64],
    col_xs: &'a [f64],
    row_col_xs: &'a [Vec<f64>],
    pos: MaterializePos,
    compat: &'a CompatibilityProfile,
}

type VMergeCarryMap = BTreeMap<(usize, usize), (usize, CellBlockCursor)>;

struct MaterializeOutputs<'a> {
    vmerge_carries: Option<&'a mut VMergeCarryMap>,
    floating_anchors: &'a mut Vec<AnchorPlacement>,
    settlement: &'a mut FieldSettlementState,
}

struct MaterializeMutState<'a> {
    resumed_anchors: BTreeSet<(usize, usize)>,
    vmerge_carries: Option<&'a mut VMergeCarryMap>,
    shadings: Vec<ShadingBox>,
    extra_borders: Vec<BorderBox>,
    floating_anchors: &'a mut Vec<AnchorPlacement>,
    settlement: &'a mut FieldSettlementState,
}

#[derive(Clone, Copy)]
struct CellBoxOrigin {
    x0: f64,
    x1: f64,
    cell_x0: f64,
    cell_x1: f64,
    cell_y0: f64,
    cell_y1: f64,
    y0: f64,
    max_y1: f64,
}

#[derive(Clone, Copy)]
struct CellLayoutFlags {
    fixed_spacing: bool,
    allow_same_style_space: bool,
    collect_tc: bool,
    record_settlement: bool,
    clip_exact: bool,
    suppress_leading_before: bool,
    hide_mark: bool,
    text_direction: rocx_fonts::TextDirection,
    v_align: CellVAlign,
}

struct CellParaPos {
    x0: f64,
    x1: f64,
    y0: f64,
    space_before_col: f64,
    ctx_applied: bool,
    suppress_empty_mark: bool,
    suppression: ParagraphBorderSuppression,
}
