//! Line-ruled and whitespace-aligned table reconstruction from extracted PDF primitives.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use rocx_contracts::{ImportWarning, ImportWarningKind};
use rocx_paint_ir::Rgba8;

use crate::limits::MAX_PDF_TABLE_GRID;
use crate::pdf_import::collector::{ExtractedGlyphSpan, ExtractedPage, ExtractedRule};
use crate::pdf_import::structure::{
    BaselineLine, DocParagraph, DocRun, DocTable, DocTableCell, DocTableRow, DocTableVMerge,
    LineChunk, empty_doc_paragraph, reconstruct_cell_paragraphs,
};
use crate::{CancellationToken, IoError};

pub(super) const MAX_PDF_TABLE_COLS: usize = 63;
const SNAP_TOL_PT: f64 = 1.5;
const MERGE_GAP_PT: f64 = 1.5;
const INTERSECT_TOL_PT: f64 = 2.0;
const EDGE_MATCH_TOL_PT: f64 = 2.5;
const MIN_CELL_EDGE_GAP_PT: f64 = 4.0;
const MIN_RULE_SEG_LEN_PT: f64 = 8.0;
const MIN_TABLE_WIDTH_PT: f64 = 16.0;
const MIN_TABLE_HEIGHT_PT: f64 = 12.0;
pub(super) const BORDERLESS_ALIGN_TOL_PT: f64 = 6.0;
const MAX_SWEEP_CROSSINGS_PER_RULE: usize = 128;
const MAX_TOTAL_SWEEP_STEPS: usize = 262_144;

/// Reconstructed table paired with its page-space bounding box.
#[derive(Debug, Clone)]
pub(crate) struct DetectedTable {
    pub(crate) x0: f64,
    pub(crate) y0: f64,
    pub(crate) x1: f64,
    pub(crate) y1: f64,
    pub(crate) table: DocTable,
}

/// Reconstructed borderless table paired with its consumed baseline-line span indices.
#[derive(Debug, Clone)]
pub(crate) struct WhitespaceTableBand {
    pub(crate) x0: f64,
    pub(crate) y0: f64,
    pub(crate) x1: f64,
    pub(crate) y1: f64,
    pub(crate) table: DocTable,
    pub(crate) consumed_orig_indices: Vec<usize>,
}

#[derive(Debug, Clone, Copy)]
struct OrderedF64(f64);

impl PartialEq for OrderedF64 {
    fn eq(&self, other: &Self) -> bool {
        self.0.total_cmp(&other.0) == Ordering::Equal
    }
}

impl Eq for OrderedF64 {}

impl PartialOrd for OrderedF64 {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for OrderedF64 {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.total_cmp(&other.0)
    }
}

#[derive(Debug, Clone)]
struct RuleSeg {
    coord: f64,
    start: f64,
    end: f64,
    color: Rgba8,
    source_rule_indices: Vec<usize>,
}

struct Dsu {
    parent: Vec<usize>,
    rank: Vec<u8>,
}

impl Dsu {
    fn new(len: usize) -> Self {
        Self {
            parent: (0..len).collect(),
            rank: vec![0; len],
        }
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            let p = self.parent[x];
            self.parent[x] = self.parent[p];
            x = p;
        }
        x
    }

    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra == rb {
            return;
        }
        match self.rank[ra].cmp(&self.rank[rb]) {
            Ordering::Less => self.parent[ra] = rb,
            Ordering::Greater => self.parent[rb] = ra,
            Ordering::Equal => {
                self.parent[rb] = ra;
                self.rank[ra] = self.rank[ra].saturating_add(1);
            }
        }
    }
}

mod horizontal_rules;
pub(crate) use self::horizontal_rules::{detect_signature_rule_tables, detect_underline_rules};

mod ruled_table_component;
use self::ruled_table_component::chunk_word_count;
pub(crate) use self::ruled_table_component::{
    detect_ruled_tables, detect_whitespace_tables_in_lines,
};

mod columns;
use self::columns::try_build_whitespace_band;

struct RuleComponent {
    h_idxs: Vec<usize>,
    v_idxs: Vec<usize>,
}

#[derive(Debug, Clone, Copy)]
struct SweepEvent {
    y: f64,
    kind: u8, // 0 = v_start, 1 = h_query, 2 = v_end
    idx: usize,
}

#[derive(Debug, Clone, Copy)]
struct RuledCellSpec {
    col_start: usize,
    col_span: usize,
    v_merge: Option<DocTableVMerge>,
}

struct RuledCellGrid {
    rows: Vec<Vec<RuledCellSpec>>,
    slot_owner: Vec<Vec<(usize, usize)>>,
}

#[derive(Debug, Clone)]
struct ColumnProfile {
    min_x0: f64,
    max_x0: f64,
    min_cx: f64,
    max_cx: f64,
    min_x1: f64,
    max_x1: f64,
    box_x0: f64,
    box_x1: f64,
    total_words: usize,
    chunk_count: usize,
}

impl ColumnProfile {
    fn from_chunk(ch: &LineChunk) -> Self {
        let cx = 0.5 * (ch.x0 + ch.x1);
        Self {
            min_x0: ch.x0,
            max_x0: ch.x0,
            min_cx: cx,
            max_cx: cx,
            min_x1: ch.x1,
            max_x1: ch.x1,
            box_x0: ch.x0,
            box_x1: ch.x1,
            total_words: chunk_word_count(ch),
            chunk_count: 1,
        }
    }

    fn allows_chunk(&self, ch: &LineChunk) -> bool {
        let cx = 0.5 * (ch.x0 + ch.x1);
        let left_ok = (self.max_x0.max(ch.x0) - self.min_x0.min(ch.x0)) <= BORDERLESS_ALIGN_TOL_PT;
        let center_ok = (self.max_cx.max(cx) - self.min_cx.min(cx)) <= BORDERLESS_ALIGN_TOL_PT;
        let right_ok = (self.max_x1.max(ch.x1) - self.min_x1.min(ch.x1)) <= BORDERLESS_ALIGN_TOL_PT;
        left_ok || center_ok || right_ok
    }

    fn absorb(&mut self, ch: &LineChunk) {
        let cx = 0.5 * (ch.x0 + ch.x1);
        self.min_x0 = self.min_x0.min(ch.x0);
        self.max_x0 = self.max_x0.max(ch.x0);
        self.min_cx = self.min_cx.min(cx);
        self.max_cx = self.max_cx.max(cx);
        self.min_x1 = self.min_x1.min(ch.x1);
        self.max_x1 = self.max_x1.max(ch.x1);
        self.box_x0 = self.box_x0.min(ch.x0);
        self.box_x1 = self.box_x1.max(ch.x1);
        self.total_words = self.total_words.saturating_add(chunk_word_count(ch));
        self.chunk_count = self.chunk_count.saturating_add(1);
    }

    fn x0_spread(&self) -> f64 {
        self.max_x0 - self.min_x0
    }

    fn cx_spread(&self) -> f64 {
        self.max_cx - self.min_cx
    }

    fn x1_spread(&self) -> f64 {
        self.max_x1 - self.min_x1
    }
}

enum WhitespaceBandOutcome {
    Accepted {
        start_idx: usize,
        end_idx: usize,
        band: WhitespaceTableBand,
    },
    RejectedSkipTo(usize),
    NoBand,
}

struct ScannedBand<'a> {
    cols: Vec<ColumnProfile>,
    rows: Vec<(usize, Vec<Option<&'a LineChunk>>)>,
    total_rows: usize,
    multi_chunk_rows: usize,
    end_idx: usize,
    first_y0: f64,
    last_y1: f64,
}

#[cfg(test)]
mod tests;
