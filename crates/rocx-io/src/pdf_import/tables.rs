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

const MAX_PDF_TABLE_COLS: usize = 63;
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

#[derive(Debug, Clone, Copy)]
struct RuleSeg {
    coord: f64,
    start: f64,
    end: f64,
    color: Rgba8,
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

/// Detects line-ruled tables on `page`, returning detected tables and a per-span consumed mask.
pub(crate) fn detect_ruled_tables(
    page: &ExtractedPage,
    cancel: &CancellationToken,
    warnings: &mut Vec<ImportWarning>,
) -> Result<(Vec<DetectedTable>, Vec<bool>), IoError> {
    cancel.check()?;
    let mut consumed = vec![false; page.spans.len()];
    if page.rules.is_empty() {
        return Ok((Vec::new(), consumed));
    }

    let h_segs = collect_snapped_segments(&page.rules, true);
    let v_segs = collect_snapped_segments(&page.rules, false);
    if h_segs.is_empty() || v_segs.is_empty() {
        return Ok((Vec::new(), consumed));
    }

    let (components, mut hit_limit) = cluster_intersecting_components(&h_segs, &v_segs, cancel)?;
    let mut tables = Vec::new();

    for comp in components {
        cancel.check()?;
        let comp_h: Vec<RuleSeg> = comp.h_idxs.iter().map(|&i| h_segs[i]).collect();
        let comp_v: Vec<RuleSeg> = comp.v_idxs.iter().map(|&i| v_segs[i]).collect();
        if let Some(table) = build_ruled_table_from_component(
            &comp_h,
            &comp_v,
            &page.spans,
            &mut consumed,
            &mut hit_limit,
        ) {
            tables.push(table);
        }
    }

    if hit_limit {
        warnings.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: Some("word/document.xml".to_owned()),
            message: format!(
                "page {}: skipped PDF rule grid exceeding MAX_PDF_TABLE_GRID ({MAX_PDF_TABLE_GRID})",
                page.page_index + 1
            ),
        });
    }

    Ok((tables, consumed))
}

fn collect_snapped_segments(rules: &[ExtractedRule], horizontal: bool) -> Vec<RuleSeg> {
    let mut raw = Vec::new();
    for r in rules {
        if r.horizontal != horizontal || r.color.a == 0 {
            continue;
        }
        if !r.x0.is_finite() || !r.y0.is_finite() || !r.x1.is_finite() || !r.y1.is_finite() {
            continue;
        }
        let (coord, start, end) = if horizontal {
            (0.5 * (r.y0 + r.y1), r.x0.min(r.x1), r.x0.max(r.x1))
        } else {
            (0.5 * (r.x0 + r.x1), r.y0.min(r.y1), r.y0.max(r.y1))
        };
        if end - start >= MIN_RULE_SEG_LEN_PT {
            raw.push(RuleSeg {
                coord,
                start,
                end,
                color: r.color,
            });
        }
    }
    if raw.is_empty() {
        return raw;
    }

    raw.sort_by(|a, b| {
        a.coord
            .total_cmp(&b.coord)
            .then_with(|| a.start.total_cmp(&b.start))
    });
    let mut merged = Vec::new();
    let mut cluster_start = 0_usize;

    for idx in 1..=raw.len() {
        let split = idx == raw.len() || raw[idx].coord - raw[cluster_start].coord > SNAP_TOL_PT;
        if split {
            merge_collinear_cluster(&raw[cluster_start..idx], &mut merged);
            cluster_start = idx;
        }
    }

    merged
}

fn merge_collinear_cluster(cluster: &[RuleSeg], out: &mut Vec<RuleSeg>) {
    let mean_coord = cluster.iter().map(|s| s.coord).sum::<f64>() / cluster.len() as f64;
    let mut sorted = cluster.to_vec();
    sorted.sort_by(|a, b| {
        a.start
            .total_cmp(&b.start)
            .then_with(|| a.end.total_cmp(&b.end))
    });

    let mut active: Option<RuleSeg> = None;
    for seg in sorted {
        match active.as_mut() {
            Some(cur) if seg.start <= cur.end + MERGE_GAP_PT => {
                cur.end = cur.end.max(seg.end);
            }
            Some(cur) => {
                out.push(*cur);
                active = Some(RuleSeg {
                    coord: mean_coord,
                    start: seg.start,
                    end: seg.end,
                    color: seg.color,
                });
            }
            None => {
                active = Some(RuleSeg {
                    coord: mean_coord,
                    start: seg.start,
                    end: seg.end,
                    color: seg.color,
                });
            }
        }
    }
    if let Some(cur) = active {
        out.push(cur);
    }
}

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

fn cluster_intersecting_components(
    h_segs: &[RuleSeg],
    v_segs: &[RuleSeg],
    cancel: &CancellationToken,
) -> Result<(Vec<RuleComponent>, bool), IoError> {
    let h_len = h_segs.len();
    let total = h_len + v_segs.len();
    let mut events = Vec::with_capacity(h_len + v_segs.len() * 2);

    for (idx, v) in v_segs.iter().enumerate() {
        events.push(SweepEvent {
            y: v.start - INTERSECT_TOL_PT,
            kind: 0,
            idx,
        });
        events.push(SweepEvent {
            y: v.end + INTERSECT_TOL_PT,
            kind: 2,
            idx,
        });
    }
    for (idx, h) in h_segs.iter().enumerate() {
        events.push(SweepEvent {
            y: h.coord,
            kind: 1,
            idx,
        });
    }
    events.sort_by(|a, b| {
        a.y.total_cmp(&b.y)
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.idx.cmp(&b.idx))
    });

    let mut dsu = Dsu::new(total);
    let mut poisoned = vec![false; total];
    let mut active_v: BTreeSet<(OrderedF64, usize)> = BTreeSet::new();
    let mut total_steps = 0_usize;
    let mut hit_limit = false;

    for (ev_idx, ev) in events.into_iter().enumerate() {
        if ev_idx.is_multiple_of(256) {
            cancel.check()?;
        }
        match ev.kind {
            0 => {
                active_v.insert((OrderedF64(v_segs[ev.idx].coord), ev.idx));
            }
            2 => {
                active_v.remove(&(OrderedF64(v_segs[ev.idx].coord), ev.idx));
            }
            _ => {
                let h = h_segs[ev.idx];
                let lo = (OrderedF64(h.start - INTERSECT_TOL_PT), 0);
                let hi = (OrderedF64(h.end + INTERSECT_TOL_PT), usize::MAX);
                let mut crossings = 0_usize;
                for &(_, v_idx) in active_v.range(lo..=hi) {
                    crossings = crossings.saturating_add(1);
                    total_steps = total_steps.saturating_add(1);
                    if total_steps.is_multiple_of(256) {
                        cancel.check()?;
                    }
                    dsu.union(ev.idx, h_len + v_idx);
                    if crossings > MAX_SWEEP_CROSSINGS_PER_RULE
                        || total_steps > MAX_TOTAL_SWEEP_STEPS
                    {
                        poisoned[ev.idx] = true;
                        poisoned[h_len + v_idx] = true;
                        hit_limit = true;
                        break;
                    }
                }
                if total_steps > MAX_TOTAL_SWEEP_STEPS {
                    break;
                }
            }
        }
    }

    let mut poisoned_roots = vec![false; total];
    for (idx, &is_bad) in poisoned.iter().enumerate() {
        if is_bad {
            let root = dsu.find(idx);
            poisoned_roots[root] = true;
        }
    }

    let mut grouped: BTreeMap<usize, RuleComponent> = BTreeMap::new();
    for idx in 0..total {
        let root = dsu.find(idx);
        if poisoned_roots[root] {
            continue;
        }
        let entry = grouped.entry(root).or_insert_with(|| RuleComponent {
            h_idxs: Vec::new(),
            v_idxs: Vec::new(),
        });
        if idx < h_len {
            entry.h_idxs.push(idx);
        } else {
            entry.v_idxs.push(idx - h_len);
        }
    }

    Ok((grouped.into_values().collect(), hit_limit))
}

fn build_ruled_table_from_component(
    comp_h: &[RuleSeg],
    comp_v: &[RuleSeg],
    spans: &[ExtractedGlyphSpan],
    consumed: &mut [bool],
    hit_limit: &mut bool,
) -> Option<DetectedTable> {
    if comp_h.len() < 2 || comp_v.is_empty() {
        return None;
    }

    let col_edges = derive_grid_edges(comp_v, comp_h);
    let row_edges = derive_grid_edges(comp_h, comp_v);
    if col_edges.len() < 2 || row_edges.len() < 2 {
        return None;
    }

    let num_cols = col_edges.len() - 1;
    let num_rows = row_edges.len() - 1;
    if num_rows < 2 && num_cols < 2 {
        return None;
    }
    if num_cols > MAX_PDF_TABLE_COLS
        || num_rows
            .checked_mul(num_cols)
            .is_none_or(|cells| cells > MAX_PDF_TABLE_GRID)
    {
        *hit_limit = true;
        return None;
    }

    let x0 = col_edges[0];
    let x1 = col_edges[num_cols];
    let y0 = row_edges[0];
    let y1 = row_edges[num_rows];
    if x1 - x0 < MIN_TABLE_WIDTH_PT || y1 - y0 < MIN_TABLE_HEIGHT_PT {
        return None;
    }

    let candidate_spans = collect_spans_in_box(spans, consumed, x0, y0, x1, y1);
    if candidate_spans.is_empty() {
        return None;
    }

    let grid = build_ruled_cell_grid(comp_h, comp_v, &col_edges, &row_edges);
    let mut cell_spans: Vec<Vec<Vec<&ExtractedGlyphSpan>>> = (0..num_rows)
        .map(|r| vec![Vec::new(); grid.rows[r].len()])
        .collect();
    let mut populated_cells = 0_usize;

    for &(span_idx, span) in &candidate_spans {
        let cx = (0.5 * (span.x0 + span.x1)).clamp(x0, x1);
        let cy = (0.5 * (span.y0 + span.y1)).clamp(y0, y1);
        let r = locate_grid_bin(&row_edges, cy);
        let c = locate_grid_bin(&col_edges, cx);
        let (mr, mc) = grid.slot_owner[r][c];
        if cell_spans[mr][mc].is_empty() {
            populated_cells += 1;
        }
        cell_spans[mr][mc].push(span);
        consumed[span_idx] = true;
    }

    if populated_cells < 2 && perimeter_rule_coverage(comp_h, comp_v, x0, y0, x1, y1) < 0.40 {
        for &(span_idx, _) in &candidate_spans {
            consumed[span_idx] = false;
        }
        return None;
    }

    let mut doc_rows = Vec::with_capacity(num_rows);
    for (r_idx, row_cells) in grid.rows.iter().enumerate() {
        let mut cells = Vec::with_capacity(row_cells.len());
        for (c_idx, spec) in row_cells.iter().enumerate() {
            let paragraphs = if spec.v_merge == Some(DocTableVMerge::Continue) {
                vec![empty_doc_paragraph()]
            } else {
                let cx0 = col_edges[spec.col_start];
                let cx1 = col_edges[spec.col_start + spec.col_span];
                reconstruct_cell_paragraphs(cx0, cx1, &cell_spans[r_idx][c_idx])
            };
            cells.push(DocTableCell {
                col_span: spec.col_span,
                v_merge: spec.v_merge,
                paragraphs,
            });
        }
        doc_rows.push(DocTableRow { cells });
    }

    let col_widths_pt: Vec<f64> = col_edges
        .windows(2)
        .map(|w| (w[1] - w[0]).max(MIN_CELL_EDGE_GAP_PT))
        .collect();
    let border_color = dominant_rule_color(comp_h, comp_v);

    Some(DetectedTable {
        x0,
        y0,
        x1,
        y1,
        table: DocTable {
            ruled: true,
            border_color,
            col_widths_pt,
            rows: doc_rows,
        },
    })
}

fn derive_grid_edges(primary_segs: &[RuleSeg], cross_segs: &[RuleSeg]) -> Vec<f64> {
    let mut coords: Vec<f64> = primary_segs.iter().map(|s| s.coord).collect();
    let snapped_primary = cluster_scalar_edges(&coords);

    if snapped_primary.is_empty() {
        return Vec::new();
    }

    let min_cross = if snapped_primary.len() == 1 { 3 } else { 2 };
    if cross_segs.len() >= min_cross {
        let mut starts: Vec<f64> = cross_segs.iter().map(|s| s.start).collect();
        let mut ends: Vec<f64> = cross_segs.iter().map(|s| s.end).collect();
        starts.sort_by(f64::total_cmp);
        ends.sort_by(f64::total_cmp);
        let left = starts[0];
        let right = ends[ends.len() - 1];
        let last_primary = snapped_primary[snapped_primary.len() - 1];
        let left_aligned = cross_segs
            .iter()
            .filter(|s| (s.start - left).abs() <= SNAP_TOL_PT)
            .count();
        let right_aligned = cross_segs
            .iter()
            .filter(|s| (s.end - right).abs() <= SNAP_TOL_PT)
            .count();
        if left_aligned >= 2 && left < snapped_primary[0] - 6.0 {
            coords.push(left);
        }
        if right_aligned >= 2 && right > last_primary + 6.0 {
            coords.push(right);
        }
    }

    let edges = cluster_scalar_edges(&coords);
    collapse_close_edges(&edges, MIN_CELL_EDGE_GAP_PT)
}

fn cluster_scalar_edges(values: &[f64]) -> Vec<f64> {
    if values.is_empty() {
        return Vec::new();
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);

    let mut out = Vec::new();
    let mut start = 0_usize;
    for idx in 1..=sorted.len() {
        if idx == sorted.len() || sorted[idx] - sorted[start] > SNAP_TOL_PT {
            let mean = sorted[start..idx].iter().sum::<f64>() / (idx - start) as f64;
            out.push(mean);
            start = idx;
        }
    }
    out
}

fn collapse_close_edges(edges: &[f64], min_gap: f64) -> Vec<f64> {
    if edges.len() <= 1 {
        return edges.to_vec();
    }
    let mut out = Vec::with_capacity(edges.len());
    let mut cur_sum = edges[0];
    let mut cur_count = 1_usize;
    let mut cur_anchor = edges[0];

    for &val in &edges[1..] {
        if val - cur_anchor < min_gap {
            cur_sum += val;
            cur_count += 1;
        } else {
            out.push(cur_sum / cur_count as f64);
            cur_sum = val;
            cur_count = 1;
            cur_anchor = val;
        }
    }
    out.push(cur_sum / cur_count as f64);
    out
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

fn build_ruled_cell_grid(
    comp_h: &[RuleSeg],
    comp_v: &[RuleSeg],
    col_edges: &[f64],
    row_edges: &[f64],
) -> RuledCellGrid {
    let num_rows = row_edges.len() - 1;
    let num_cols = col_edges.len() - 1;
    let mut rows: Vec<Vec<RuledCellSpec>> = Vec::with_capacity(num_rows);
    let mut slot_owner: Vec<Vec<(usize, usize)>> = vec![vec![(0, 0); num_cols]; num_rows];

    for r in 0..num_rows {
        let ry0 = row_edges[r];
        let ry1 = row_edges[r + 1];
        let mut row_cells = Vec::new();
        let mut c = 0_usize;

        while c < num_cols {
            let mut c_end = c + 1;
            while c_end < num_cols && !has_segment_covering(comp_v, col_edges[c_end], ry0, ry1) {
                c_end += 1;
            }
            let col_span = c_end - c;
            let cur_cell_idx = row_cells.len();
            let mut v_merge = None;
            let mut owner = (r, cur_cell_idx);

            if r > 0 {
                let (ar, ac) = slot_owner[r - 1][c];
                let anchor = rows[ar][ac];
                let matches_anchor_cols = anchor.col_start == c && anchor.col_span == col_span;
                let has_h_sep = (c..c_end).any(|col| {
                    has_segment_covering(comp_h, row_edges[r], col_edges[col], col_edges[col + 1])
                });
                if matches_anchor_cols && !has_h_sep {
                    rows[ar][ac].v_merge = Some(DocTableVMerge::Restart);
                    v_merge = Some(DocTableVMerge::Continue);
                    owner = (ar, ac);
                }
            }

            for slot in slot_owner[r].iter_mut().skip(c).take(col_span) {
                *slot = owner;
            }
            row_cells.push(RuledCellSpec {
                col_start: c,
                col_span,
                v_merge,
            });
            c = c_end;
        }
        rows.push(row_cells);
    }

    RuledCellGrid { rows, slot_owner }
}

fn has_segment_covering(segs: &[RuleSeg], coord: f64, span_a: f64, span_b: f64) -> bool {
    let target_len = (span_b - span_a).max(0.1);
    let mut intervals: Vec<(f64, f64)> = segs
        .iter()
        .filter(|s| (s.coord - coord).abs() <= EDGE_MATCH_TOL_PT)
        .filter_map(|s| {
            let lo = (s.start - 0.25).max(span_a);
            let hi = (s.end + 0.25).min(span_b);
            (hi > lo).then_some((lo, hi))
        })
        .collect();
    if intervals.is_empty() {
        return false;
    }
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut covered = 0.0_f64;
    let mut cur_lo = intervals[0].0;
    let mut cur_hi = intervals[0].1;
    for &(lo, hi) in &intervals[1..] {
        if lo <= cur_hi {
            cur_hi = cur_hi.max(hi);
        } else {
            covered += cur_hi - cur_lo;
            cur_lo = lo;
            cur_hi = hi;
        }
    }
    covered += cur_hi - cur_lo;
    covered / target_len >= 0.5
}

fn perimeter_rule_coverage(
    comp_h: &[RuleSeg],
    comp_v: &[RuleSeg],
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
) -> f64 {
    let total = 2.0 * (x1 - x0) + 2.0 * (y1 - y0);
    if total <= 0.0 {
        return 0.0;
    }
    let mut covered = 0.0;
    if has_segment_covering(comp_h, y0, x0, x1) {
        covered += x1 - x0;
    }
    if has_segment_covering(comp_h, y1, x0, x1) {
        covered += x1 - x0;
    }
    if has_segment_covering(comp_v, x0, y0, y1) {
        covered += y1 - y0;
    }
    if has_segment_covering(comp_v, x1, y0, y1) {
        covered += y1 - y0;
    }
    covered / total
}

fn collect_spans_in_box<'a>(
    spans: &'a [ExtractedGlyphSpan],
    consumed: &[bool],
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
) -> Vec<(usize, &'a ExtractedGlyphSpan)> {
    spans
        .iter()
        .enumerate()
        .filter(|(idx, s)| {
            if consumed.get(*idx).copied().unwrap_or(false) {
                return false;
            }
            if !s.text.chars().any(|c| !c.is_whitespace()) {
                return false;
            }
            let cx = 0.5 * (s.x0 + s.x1);
            let cy = 0.5 * (s.y0 + s.y1);
            cx >= x0 - 1.5 && cx <= x1 + 1.5 && cy >= y0 - 1.5 && cy <= y1 + 1.5
        })
        .collect()
}

fn locate_grid_bin(edges: &[f64], val: f64) -> usize {
    let max_bin = edges.len().saturating_sub(2);
    let pos = edges.partition_point(|&e| e <= val);
    pos.saturating_sub(1).min(max_bin)
}

fn dominant_rule_color(comp_h: &[RuleSeg], comp_v: &[RuleSeg]) -> Rgba8 {
    let mut counts: BTreeMap<(u8, u8, u8), usize> = BTreeMap::new();
    for s in comp_h.iter().chain(comp_v.iter()) {
        *counts.entry((s.color.r, s.color.g, s.color.b)).or_insert(0) += 1;
    }
    counts
        .into_iter()
        .max_by_key(|(_, count)| *count)
        .map_or(Rgba8::BLACK, |((r, g, b), _)| Rgba8::rgb(r, g, b))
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

fn chunk_word_count(ch: &LineChunk) -> usize {
    ch.runs
        .iter()
        .flat_map(|r| r.text.split_whitespace())
        .count()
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

/// Detects whitespace-aligned borderless tables across sorted baseline lines.
pub(crate) fn detect_whitespace_tables_in_lines(
    lines: &[BaselineLine],
    page_width_pt: f64,
    page_height_pt: f64,
    cancel: &CancellationToken,
    warnings: &mut Vec<ImportWarning>,
) -> Result<Vec<WhitespaceTableBand>, IoError> {
    if lines.len() < 2 {
        return Ok(Vec::new());
    }

    let typical_pitch = estimate_baseline_pitch(lines);
    let mut used_lines = vec![false; lines.len()];
    let mut out = Vec::new();
    let mut idx = 0_usize;

    while idx < lines.len() {
        cancel.check()?;
        if used_lines[idx] || lines[idx].chunks.len() < 2 {
            idx += 1;
            continue;
        }
        match try_build_whitespace_band(
            lines,
            idx,
            &used_lines,
            typical_pitch,
            (page_width_pt, page_height_pt),
            cancel,
            warnings,
        )? {
            WhitespaceBandOutcome::Accepted {
                start_idx,
                end_idx,
                band,
            } => {
                for flag in &mut used_lines[start_idx..end_idx] {
                    *flag = true;
                }
                out.push(band);
                idx = end_idx;
            }
            WhitespaceBandOutcome::RejectedSkipTo(skip_to) => {
                let bounded_end = skip_to.max(idx + 1).min(lines.len());
                for flag in &mut used_lines[idx..bounded_end] {
                    *flag = true;
                }
                idx = bounded_end;
            }
            WhitespaceBandOutcome::NoBand => {
                idx += 1;
            }
        }
    }

    Ok(out)
}

fn estimate_baseline_pitch(lines: &[BaselineLine]) -> f64 {
    let mut deltas = Vec::new();
    for pair in lines.windows(2) {
        let d = pair[1].baseline_y - pair[0].baseline_y;
        let fs = pair[0].dominant_font_size.max(6.0);
        if d > 0.5 * fs && d < 2.8 * fs {
            deltas.push(d);
        }
    }
    if deltas.is_empty() {
        return 14.0;
    }
    deltas.sort_by(f64::total_cmp);
    deltas[deltas.len() / 2]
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

fn scan_aligned_band_rows<'a>(
    lines: &'a [BaselineLine],
    seed_idx: usize,
    used_lines: &[bool],
    typical_pitch: f64,
    cancel: &CancellationToken,
) -> Result<ScannedBand<'a>, IoError> {
    let seed = &lines[seed_idx];
    let mut cols: Vec<ColumnProfile> = seed.chunks.iter().map(ColumnProfile::from_chunk).collect();
    let mut rows: Vec<(usize, Vec<Option<&LineChunk>>)> = Vec::new();
    let initial_row: Vec<Option<&LineChunk>> = seed.chunks.iter().map(Some).collect();
    rows.push((seed_idx, initial_row));

    let mut total_rows = 1_usize;
    let mut multi_chunk_rows = 1_usize;
    let mut last_line_idx = seed_idx;
    let mut end_idx = seed_idx + 1;
    let first_y0 = seed.y0;
    let mut last_y1 = seed.y1;

    while end_idx < lines.len() {
        if (end_idx - seed_idx).is_multiple_of(64) {
            cancel.check()?;
        }
        if used_lines[end_idx] {
            break;
        }
        let line = &lines[end_idx];
        let prev = &lines[last_line_idx];
        let max_fs = prev
            .dominant_font_size
            .max(line.dominant_font_size)
            .max(8.0);
        let max_gap = (typical_pitch * 2.5).max(max_fs * 3.0);
        let dy = line.baseline_y - prev.baseline_y;
        if dy < -0.5 * max_fs || dy > max_gap || line.chunks.len() > MAX_PDF_TABLE_COLS {
            break;
        }

        let is_multi = line.chunks.len() >= 2;
        if !is_multi {
            let has_following_multi = end_idx + 1 < lines.len()
                && !used_lines[end_idx + 1]
                && lines[end_idx + 1].chunks.len() >= 2
                && (lines[end_idx + 1].baseline_y - line.baseline_y) <= max_gap;
            if !has_following_multi {
                break;
            }
        }

        let Some(assigned) = match_chunks_to_columns(&line.chunks, &cols) else {
            break;
        };

        let store_row = total_rows.saturating_mul(cols.len()) <= MAX_PDF_TABLE_GRID;
        let mut row_cells = if store_row {
            vec![None; cols.len()]
        } else {
            Vec::new()
        };
        for (ch, col_idx) in line.chunks.iter().zip(assigned) {
            cols[col_idx].absorb(ch);
            if store_row {
                row_cells[col_idx] = Some(ch);
            }
        }
        if store_row {
            rows.push((end_idx, row_cells));
        }

        total_rows = total_rows.saturating_add(1);
        if is_multi {
            multi_chunk_rows = multi_chunk_rows.saturating_add(1);
        }
        last_y1 = last_y1.max(line.y1);
        last_line_idx = end_idx;
        end_idx += 1;
    }

    Ok(ScannedBand {
        cols,
        rows,
        total_rows,
        multi_chunk_rows,
        end_idx,
        first_y0,
        last_y1,
    })
}

fn try_build_whitespace_band(
    lines: &[BaselineLine],
    seed_idx: usize,
    used_lines: &[bool],
    typical_pitch: f64,
    page_dims: (f64, f64),
    cancel: &CancellationToken,
    warnings: &mut Vec<ImportWarning>,
) -> Result<WhitespaceBandOutcome, IoError> {
    let seed = &lines[seed_idx];
    if seed.chunks.len() < 2 || seed.chunks.len() > MAX_PDF_TABLE_COLS {
        return Ok(WhitespaceBandOutcome::NoBand);
    }

    let mut scanned = scan_aligned_band_rows(lines, seed_idx, used_lines, typical_pitch, cancel)?;
    if scanned.multi_chunk_rows < 2 {
        return Ok(WhitespaceBandOutcome::NoBand);
    }

    // Check one immediately preceding line as a potential differently-aligned header row.
    let mut start_idx = seed_idx;
    if seed_idx > 0 && !used_lines[seed_idx - 1] {
        let prev = &lines[seed_idx - 1];
        let max_fs = prev
            .dominant_font_size
            .max(seed.dominant_font_size)
            .max(8.0);
        let max_gap = (typical_pitch * 2.5).max(max_fs * 3.0);
        let dy = seed.baseline_y - prev.baseline_y;
        if dy >= 0.0
            && dy <= max_gap
            && prev.chunks.len() >= 2
            && prev.chunks.len() <= scanned.cols.len()
            && let Some(assigned) = match_header_line_to_columns(&prev.chunks, &scanned.cols)
        {
            let mut header_cells = vec![None; scanned.cols.len()];
            for (ch, col_idx) in prev.chunks.iter().zip(assigned) {
                scanned.cols[col_idx].box_x0 = scanned.cols[col_idx].box_x0.min(ch.x0);
                scanned.cols[col_idx].box_x1 = scanned.cols[col_idx].box_x1.max(ch.x1);
                header_cells[col_idx] = Some(ch);
            }
            scanned.rows.insert(0, (seed_idx - 1, header_cells));
            scanned.total_rows = scanned.total_rows.saturating_add(1);
            scanned.first_y0 = scanned.first_y0.min(prev.y0);
            start_idx = seed_idx - 1;
        }
    }

    let band_height = (scanned.last_y1 - scanned.first_y0).max(0.0);
    if is_prose_columns_false_positive(&scanned.cols, scanned.total_rows, band_height, page_dims.1)
    {
        return Ok(WhitespaceBandOutcome::RejectedSkipTo(scanned.end_idx));
    }

    if scanned
        .total_rows
        .checked_mul(scanned.cols.len())
        .is_none_or(|cells| cells > MAX_PDF_TABLE_GRID)
    {
        warnings.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: Some("word/document.xml".to_owned()),
            message: format!(
                "skipped borderless PDF table exceeding MAX_PDF_TABLE_GRID ({MAX_PDF_TABLE_GRID})"
            ),
        });
        return Ok(WhitespaceBandOutcome::RejectedSkipTo(scanned.end_idx));
    }

    let x0 = scanned
        .cols
        .iter()
        .map(|c| c.box_x0)
        .fold(f64::INFINITY, f64::min);
    let x1 = scanned
        .cols
        .iter()
        .map(|c| c.box_x1)
        .fold(f64::NEG_INFINITY, f64::max);
    let col_widths_pt = compute_borderless_col_widths(&scanned.cols, page_dims.0);

    let mut consumed_orig_indices = Vec::new();
    let mut doc_rows = Vec::with_capacity(scanned.rows.len());
    for (_, row_chunks) in scanned.rows {
        let mut cells = Vec::with_capacity(scanned.cols.len());
        for (c_idx, chunk_opt) in row_chunks.into_iter().enumerate() {
            let paragraphs = match chunk_opt {
                Some(ch) => {
                    consumed_orig_indices.extend_from_slice(&ch.orig_indices);
                    vec![chunk_to_cell_paragraph(ch, &scanned.cols[c_idx])]
                }
                None => vec![empty_doc_paragraph()],
            };
            cells.push(DocTableCell {
                col_span: 1,
                v_merge: None,
                paragraphs,
            });
        }
        doc_rows.push(DocTableRow { cells });
    }

    Ok(WhitespaceBandOutcome::Accepted {
        start_idx,
        end_idx: scanned.end_idx,
        band: WhitespaceTableBand {
            x0,
            y0: scanned.first_y0,
            x1,
            y1: scanned.last_y1,
            table: DocTable {
                ruled: false,
                border_color: Rgba8::BLACK,
                col_widths_pt,
                rows: doc_rows,
            },
            consumed_orig_indices,
        },
    })
}

fn match_chunks_to_columns(chunks: &[LineChunk], cols: &[ColumnProfile]) -> Option<Vec<usize>> {
    let mut assigned = Vec::with_capacity(chunks.len());
    let mut min_col = 0_usize;

    for ch in chunks {
        let mut found = None;
        for (c_idx, col) in cols.iter().enumerate().skip(min_col) {
            if !col.allows_chunk(ch) {
                continue;
            }
            let clear_prev = c_idx == 0 || ch.x0 > cols[c_idx - 1].box_x1 - 2.0;
            let clear_next = c_idx + 1 >= cols.len() || ch.x1 < cols[c_idx + 1].box_x0 + 2.0;
            if clear_prev && clear_next {
                found = Some(c_idx);
                break;
            }
        }
        let col_idx = found?;
        assigned.push(col_idx);
        min_col = col_idx + 1;
    }

    Some(assigned)
}

fn match_header_line_to_columns(
    chunks: &[LineChunk],
    cols: &[ColumnProfile],
) -> Option<Vec<usize>> {
    let mut assigned = Vec::with_capacity(chunks.len());
    let mut min_col = 0_usize;

    for ch in chunks {
        let mut found = None;
        let ch_cx = 0.5 * (ch.x0 + ch.x1);
        for (c_idx, col) in cols.iter().enumerate().skip(min_col) {
            let left_bound = if c_idx == 0 {
                col.box_x0 - 24.0
            } else {
                0.5 * (cols[c_idx - 1].box_x1 + col.box_x0)
            };
            let right_bound = if c_idx + 1 >= cols.len() {
                col.box_x1 + 24.0
            } else {
                0.5 * (col.box_x1 + cols[c_idx + 1].box_x0)
            };
            let in_slot = ch_cx >= left_bound && ch_cx <= right_bound;
            let clear_prev = c_idx == 0 || ch.x0 > cols[c_idx - 1].box_x1 - 2.0;
            let clear_next = c_idx + 1 >= cols.len() || ch.x1 < cols[c_idx + 1].box_x0 + 2.0;
            if in_slot && clear_prev && clear_next {
                found = Some(c_idx);
                break;
            }
        }
        let col_idx = found?;
        assigned.push(col_idx);
        min_col = col_idx + 1;
    }

    Some(assigned)
}

fn is_prose_columns_false_positive(
    cols: &[ColumnProfile],
    row_count: usize,
    band_height: f64,
    page_height_pt: f64,
) -> bool {
    if cols.len() < 2 {
        return true;
    }
    let total_words: usize = cols.iter().map(|c| c.total_words).sum();
    let total_chunks: usize = cols.iter().map(|c| c.chunk_count).sum();
    let avg_words = if total_chunks == 0 {
        0.0
    } else {
        total_words as f64 / total_chunks as f64
    };

    if cols.len() == 2 {
        let col1 = &cols[1];
        let right_aligned_numeric = col1.x1_spread() <= BORDERLESS_ALIGN_TOL_PT
            && col1.x0_spread() > BORDERLESS_ALIGN_TOL_PT;
        let center_aligned_varying = col1.cx_spread() <= BORDERLESS_ALIGN_TOL_PT
            && col1.x0_spread() > BORDERLESS_ALIGN_TOL_PT
            && col1.x1_spread() > BORDERLESS_ALIGN_TOL_PT;
        let compact_height = band_height < page_height_pt * 0.45;
        return !(compact_height
            && avg_words <= 5.0
            && (right_aligned_numeric || center_aligned_varying));
    }

    let tall_band = band_height >= page_height_pt * 0.70 && row_count >= 12;
    let all_left_aligned = cols
        .iter()
        .all(|c| c.x0_spread() <= BORDERLESS_ALIGN_TOL_PT);
    tall_band && all_left_aligned && avg_words >= 6.0
}

fn compute_borderless_col_widths(cols: &[ColumnProfile], page_width_pt: f64) -> Vec<f64> {
    let mut bounds = Vec::with_capacity(cols.len() + 1);
    let left_pad = 5.4;
    let first_edge = (cols[0].box_x0 - left_pad).max(0.0);
    bounds.push(first_edge);

    for pair in cols.windows(2) {
        let mid = 0.5 * (pair[0].box_x1 + pair[1].box_x0);
        bounds.push(mid);
    }

    let last_edge =
        (cols[cols.len() - 1].box_x1 + left_pad).min(page_width_pt.max(first_edge + 24.0));
    bounds.push(last_edge);

    bounds.windows(2).map(|w| (w[1] - w[0]).max(12.0)).collect()
}

fn chunk_to_cell_paragraph(ch: &LineChunk, col: &ColumnProfile) -> DocParagraph {
    let align = if col.cx_spread() <= BORDERLESS_ALIGN_TOL_PT
        && col.x0_spread() > BORDERLESS_ALIGN_TOL_PT
        && col.x1_spread() > BORDERLESS_ALIGN_TOL_PT
    {
        Some("center")
    } else if col.x1_spread() <= BORDERLESS_ALIGN_TOL_PT
        && col.x0_spread() > BORDERLESS_ALIGN_TOL_PT
    {
        Some("right")
    } else {
        None
    };

    let runs: Vec<DocRun> = ch.runs.clone();
    DocParagraph {
        heading_level: None,
        runs,
        align,
        indent_left_pt: 0.0,
        space_after_pt: 0.0,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use rocx_contracts::{ImportWarningKind, ResourceLimits};
    use rocx_paint_ir::Rgba8;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        NodeKind, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlElement, OoxmlNode, OoxmlPackage,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
        diff_semantic_digests, project_final_paragraph_text, semantic_digest,
        write_zip_deterministic,
    };

    use crate::limits::MAX_PDF_TABLE_GRID;
    use crate::pdf_import::collector::{ExtractedGlyphSpan, ExtractedPage, ExtractedRule};
    use crate::pdf_import::structure::{DocBlock, reconstruct_document};
    use crate::{
        CancellationToken, ExportContext, ExportOptions, FormatId, FormatRegistry, ImportOptions,
        IoError,
    };

    fn build_docx_package(doc_xml: &str) -> OoxmlPackage {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:name w:val="Normal"/>
                    <w:pPr><w:spacing w:after="120" w:line="240" w:lineRule="auto"/></w:pPr>
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
                </w:style>
                <w:style w:type="paragraph" w:styleId="Heading1">
                    <w:name w:val="heading 1"/>
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:outlineLvl w:val="0"/><w:spacing w:before="160" w:after="80"/></w:pPr>
                    <w:rPr><w:b/><w:sz w:val="36"/></w:rPr>
                </w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );

        let mut parts: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        parts.insert("[Content_Types].xml".to_owned(), ct.into_bytes());
        parts.insert("_rels/.rels".to_owned(), root_rels.into_bytes());
        parts.insert(
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.into_bytes(),
        );
        parts.insert("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec());
        parts.insert("word/styles.xml".to_owned(), styles.into_bytes());
        parts.insert("word/settings.xml".to_owned(), settings.into_bytes());

        let borrowed: Vec<(String, &[u8])> = parts
            .iter()
            .map(|(k, v)| (k.clone(), v.as_slice()))
            .collect();
        let zip = write_zip_deterministic(&borrowed).expect("zip");
        OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("open pkg")
            .0
    }

    fn collect_kind<'a>(root: &'a OoxmlElement, kind: NodeKind, out: &mut Vec<&'a OoxmlElement>) {
        if root.kind == kind {
            out.push(root);
        }
        for child in &root.children {
            if let OoxmlNode::Element(el) = child {
                collect_kind(el, kind, out);
            }
        }
    }

    fn find_wml_child<'a>(el: &'a OoxmlElement, name: &str) -> Option<&'a OoxmlElement> {
        el.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.is_wml(name))
            .map(std::convert::AsRef::as_ref)
    }

    fn cell_text(tc: &OoxmlElement) -> String {
        let mut paras = Vec::new();
        collect_kind(tc, NodeKind::Paragraph, &mut paras);
        paras
            .into_iter()
            .map(project_final_paragraph_text)
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn grid_span_val(tc: &OoxmlElement) -> usize {
        find_wml_child(tc, "tcPr")
            .and_then(|pr| find_wml_child(pr, "gridSpan"))
            .and_then(|gs| gs.wml_attr("val"))
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(1)
    }

    fn vmerge_state(tc: &OoxmlElement) -> Option<&str> {
        let vm = find_wml_child(tc, "tcPr").and_then(|pr| find_wml_child(pr, "vMerge"))?;
        Some(vm.wml_attr("val").unwrap_or("continue"))
    }

    fn body_direct_paragraph_texts(doc_root: &OoxmlElement) -> Vec<String> {
        let Some(body) = find_wml_child(doc_root, "body") else {
            return Vec::new();
        };
        body.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|el| el.kind == NodeKind::Paragraph)
            .map(|el| project_final_paragraph_text(el))
            .collect()
    }

    fn row_cells(row: &OoxmlElement) -> Vec<&OoxmlElement> {
        row.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::TableCell)
            .map(std::convert::AsRef::as_ref)
            .collect()
    }

    fn table_rows(tbl: &OoxmlElement) -> Vec<&OoxmlElement> {
        tbl.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::TableRow)
            .map(std::convert::AsRef::as_ref)
            .collect()
    }

    fn body_child_kinds(doc_root: &OoxmlElement) -> Vec<NodeKind> {
        let Some(body) = find_wml_child(doc_root, "body") else {
            return Vec::new();
        };
        body.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|el| matches!(el.kind, NodeKind::Paragraph | NodeKind::Table))
            .map(|el| el.kind)
            .collect()
    }

    fn make_span(text: &str, x0: f64, x1: f64, y: f64, fs: f64, bold: bool) -> ExtractedGlyphSpan {
        ExtractedGlyphSpan {
            text: text.to_owned(),
            x0,
            y0: y - fs * 0.8,
            x1,
            y1: y + fs * 0.2,
            baseline_y: y,
            font_size_pt: fs,
            font_family: "Carlito".to_owned(),
            bold,
            italic: false,
            color: Rgba8::BLACK,
            preceded_by_space: false,
        }
    }

    fn make_h_rule(x0: f64, x1: f64, y: f64) -> ExtractedRule {
        ExtractedRule {
            x0,
            y0: y - 0.5,
            x1,
            y1: y + 0.5,
            horizontal: true,
            thickness_pt: 1.0,
            color: Rgba8::BLACK,
        }
    }

    fn make_v_rule(x: f64, y0: f64, y1: f64) -> ExtractedRule {
        ExtractedRule {
            x0: x - 0.5,
            y0,
            x1: x + 0.5,
            y1,
            horizontal: false,
            thickness_pt: 1.0,
            color: Rgba8::BLACK,
        }
    }

    #[test]
    fn reconstructs_line_ruled_table_with_grid_span_and_vmerge() {
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:t>Table 1 summary below:</w:t></w:r></w:p>
                <w:tbl>
                  <w:tblPr>
                    <w:tblW w:w="8640" w:type="dxa"/>
                    <w:tblBorders>
                      <w:top w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:left w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:bottom w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:right w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:insideH w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:insideV w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                    </w:tblBorders>
                  </w:tblPr>
                  <w:tblGrid>
                    <w:gridCol w:w="2880"/>
                    <w:gridCol w:w="2880"/>
                    <w:gridCol w:w="2880"/>
                  </w:tblGrid>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="5760" w:type="dxa"/><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>Merged Header</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Notes</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Alpha</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>100</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>Grouped Status</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Beta</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>200</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/><w:vMerge/></w:tcPr><w:p/></w:tc>
                  </w:tr>
                </w:tbl>
                <w:p><w:r><w:t>Following paragraph after table.</w:t></w:r></w:p>
              </w:body>
            </w:document>"#
        );

        let pkg = build_docx_package(&doc_xml);
        let registry = FormatRegistry::with_builtin_codecs();
        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };
        let pdf_artifact = registry
            .export_bytes(&FormatId::Pdf, &ctx, &ExportOptions::default())
            .expect("export pdf");

        let imported = registry
            .import_bytes(
                &FormatId::Pdf,
                &pdf_artifact.bytes,
                &ImportOptions::default(),
            )
            .expect("import pdf via FormatRegistry");
        assert_eq!(imported.format, FormatId::Pdf);
        assert!(imported.lossy_source);
        imported
            .package
            .validate_invariants()
            .expect("valid package invariants");

        let saved = imported.package.to_bytes().expect("save docx");
        let (reopened, reopen_warnings) =
            OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen docx");
        assert!(reopen_warnings.is_empty(), "warnings: {reopen_warnings:?}");
        assert!(
            diff_semantic_digests(
                &semantic_digest(&imported.package),
                &semantic_digest(&reopened)
            )
            .is_empty()
        );

        let root = &imported.package.main_part().root;
        assert_ruled_table_3x3_structure(root);

        let body_paras = body_direct_paragraph_texts(root);
        assert_eq!(body_paras.len(), 2, "got {body_paras:?}");
        assert!(body_paras[0].contains("Table 1 summary below:"));
        assert!(body_paras[1].contains("Following paragraph after table."));
        assert_eq!(
            body_child_kinds(root),
            vec![NodeKind::Paragraph, NodeKind::Table, NodeKind::Paragraph]
        );
    }

    fn assert_ruled_table_3x3_structure(root: &OoxmlElement) {
        let mut tables = Vec::new();
        collect_kind(root, NodeKind::Table, &mut tables);
        assert_eq!(tables.len(), 1, "expected 1 reconstructed table");
        let tbl = tables[0];

        let tbl_grid = find_wml_child(tbl, "tblGrid").expect("tblGrid");
        let grid_col_count = tbl_grid
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("gridCol"))
            .count();
        assert_eq!(grid_col_count, 3, "expected 3 gridCol elements");

        let tbl_pr = find_wml_child(tbl, "tblPr").expect("tblPr");
        let tbl_borders = find_wml_child(tbl_pr, "tblBorders").expect("tblBorders");
        assert_eq!(
            find_wml_child(tbl_borders, "top").and_then(|e| e.wml_attr("val")),
            Some("single")
        );

        let rows = table_rows(tbl);
        assert_eq!(rows.len(), 3, "expected 3 rows");

        let r0 = row_cells(rows[0]);
        assert_eq!(r0.len(), 2);
        assert_eq!(grid_span_val(r0[0]), 2);
        assert_eq!(cell_text(r0[0]).trim(), "Merged Header");
        assert_eq!(grid_span_val(r0[1]), 1);
        assert_eq!(cell_text(r0[1]).trim(), "Notes");

        let r1 = row_cells(rows[1]);
        assert_eq!(r1.len(), 3);
        assert_eq!(cell_text(r1[0]).trim(), "Alpha");
        assert_eq!(cell_text(r1[1]).trim(), "100");
        assert_eq!(vmerge_state(r1[2]), Some("restart"));
        assert_eq!(cell_text(r1[2]).trim(), "Grouped Status");

        let r2 = row_cells(rows[2]);
        assert_eq!(r2.len(), 3);
        assert_eq!(cell_text(r2[0]).trim(), "Beta");
        assert_eq!(cell_text(r2[1]).trim(), "200");
        assert_eq!(vmerge_state(r2[2]), Some("continue"));
        assert_eq!(cell_text(r2[2]).trim(), "");
    }

    #[test]
    fn reconstructs_whitespace_aligned_borderless_table() {
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:t>Quarterly regional breakdown follows below for all active business units.</w:t></w:r></w:p>
                <w:tbl>
                  <w:tblPr>
                    <w:tblW w:w="8640" w:type="dxa"/>
                    <w:tblBorders>
                      <w:top w:val="nil"/>
                      <w:left w:val="nil"/>
                      <w:bottom w:val="nil"/>
                      <w:right w:val="nil"/>
                      <w:insideH w:val="nil"/>
                      <w:insideV w:val="nil"/>
                    </w:tblBorders>
                  </w:tblPr>
                  <w:tblGrid>
                    <w:gridCol w:w="2880"/>
                    <w:gridCol w:w="2880"/>
                    <w:gridCol w:w="2880"/>
                  </w:tblGrid>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Region</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Units</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>Revenue</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>North America</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>120</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>$4,200</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Europe</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>8500</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>$950</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Asia Pacific</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>42</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>$12,300</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
                <w:p><w:r><w:t>Concluding remarks appear outside the table structure below.</w:t></w:r></w:p>
              </w:body>
            </w:document>"#
        );

        let pkg = build_docx_package(&doc_xml);
        let registry = FormatRegistry::with_builtin_codecs();
        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };
        let pdf_artifact = registry
            .export_bytes(&FormatId::Pdf, &ctx, &ExportOptions::default())
            .expect("export pdf");

        let imported = registry
            .import_bytes(
                &FormatId::Pdf,
                &pdf_artifact.bytes,
                &ImportOptions::default(),
            )
            .expect("import borderless table pdf");
        imported
            .package
            .validate_invariants()
            .expect("valid package");

        let root = &imported.package.main_part().root;
        let mut tables = Vec::new();
        collect_kind(root, NodeKind::Table, &mut tables);
        assert_eq!(tables.len(), 1, "expected 1 borderless table");

        let tbl = tables[0];
        let tbl_pr = find_wml_child(tbl, "tblPr").expect("tblPr");
        let tbl_borders = find_wml_child(tbl_pr, "tblBorders").expect("tblBorders");
        let top_val = find_wml_child(tbl_borders, "top")
            .and_then(|e| e.wml_attr("val"))
            .unwrap_or("");
        assert!(
            matches!(top_val, "nil" | "none"),
            "expected nil/none border for borderless table, got {top_val:?}"
        );

        let rows: Vec<_> = tbl
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::TableRow)
            .collect();
        assert_eq!(rows.len(), 4, "expected 4 aligned rows");

        let expected_rows = [
            ["Region", "Units", "Revenue"],
            ["North America", "120", "$4,200"],
            ["Europe", "8500", "$950"],
            ["Asia Pacific", "42", "$12,300"],
        ];
        for (r_idx, row_el) in rows.iter().enumerate() {
            let cells: Vec<_> = row_el
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.kind == NodeKind::TableCell)
                .collect();
            assert_eq!(cells.len(), 3, "row {r_idx} expected 3 cells");
            for (c_idx, cell) in cells.iter().enumerate() {
                assert_eq!(cell_text(cell).trim(), expected_rows[r_idx][c_idx]);
            }
        }

        let body_paras = body_direct_paragraph_texts(root);
        assert_eq!(body_paras.len(), 2, "got {body_paras:?}");
        assert!(body_paras[0].contains("Quarterly regional breakdown follows below"));
        assert!(body_paras[1].contains("Concluding remarks appear outside"));
        assert_eq!(
            body_child_kinds(root),
            vec![NodeKind::Paragraph, NodeKind::Table, NodeKind::Paragraph]
        );
    }

    #[test]
    fn does_not_duplicate_table_cell_text_into_body_paragraphs() {
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Inventory Report</w:t></w:r></w:p>
                <w:p><w:r><w:t>Lead paragraph before ruled table.</w:t></w:r></w:p>
                <w:tbl>
                  <w:tblPr>
                    <w:tblW w:w="8640" w:type="dxa"/>
                    <w:tblBorders>
                      <w:top w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:left w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:bottom w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:right w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:insideH w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:insideV w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                    </w:tblBorders>
                  </w:tblPr>
                  <w:tblGrid><w:gridCol w:w="4320"/><w:gridCol w:w="4320"/></w:tblGrid>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="4320" w:type="dxa"/></w:tcPr><w:p><w:r><w:rPr><w:b/><w:sz w:val="28"/></w:rPr><w:t>RuledHeaderA</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="4320" w:type="dxa"/></w:tcPr><w:p><w:r><w:rPr><w:b/><w:sz w:val="28"/></w:rPr><w:t>RuledHeaderB</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="4320" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>RuledCellOne</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="4320" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>RuledCellTwo</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
                <w:p><w:r><w:t>Bridge prose between tables.</w:t></w:r></w:p>
                <w:tbl>
                  <w:tblPr>
                    <w:tblW w:w="8640" w:type="dxa"/>
                    <w:tblBorders>
                      <w:top w:val="nil"/><w:left w:val="nil"/><w:bottom w:val="nil"/>
                      <w:right w:val="nil"/><w:insideH w:val="nil"/><w:insideV w:val="nil"/>
                    </w:tblBorders>
                  </w:tblPr>
                  <w:tblGrid><w:gridCol w:w="2880"/><w:gridCol w:w="2880"/><w:gridCol w:w="2880"/></w:tblGrid>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>OpenColA</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>OpenColB</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>OpenColC</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>OpenVal1</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>OpenVal2</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>OpenVal3</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
                <w:p><w:r><w:t>Final paragraph after all tables.</w:t></w:r></w:p>
              </w:body>
            </w:document>"#
        );

        let pkg = build_docx_package(&doc_xml);
        let registry = FormatRegistry::with_builtin_codecs();
        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };
        let pdf_artifact = registry
            .export_bytes(&FormatId::Pdf, &ctx, &ExportOptions::default())
            .expect("export pdf");
        let imported = registry
            .import_bytes(
                &FormatId::Pdf,
                &pdf_artifact.bytes,
                &ImportOptions::default(),
            )
            .expect("import pdf");

        let root = &imported.package.main_part().root;
        let body_paras = body_direct_paragraph_texts(root);

        let mut tables = Vec::new();
        collect_kind(root, NodeKind::Table, &mut tables);
        assert_eq!(tables.len(), 2, "expected 1 ruled + 1 borderless table");

        let mut cell_texts = Vec::new();
        for tbl in &tables {
            let mut tcs = Vec::new();
            collect_kind(tbl, NodeKind::TableCell, &mut tcs);
            for tc in tcs {
                cell_texts.push(cell_text(tc));
            }
        }

        let expected_cell_tokens = [
            "RuledHeaderA",
            "RuledHeaderB",
            "RuledCellOne",
            "RuledCellTwo",
            "OpenColA",
            "OpenColB",
            "OpenColC",
            "OpenVal1",
            "OpenVal2",
            "OpenVal3",
        ];
        for token in expected_cell_tokens {
            let in_body: usize = body_paras.iter().map(|p| p.matches(token).count()).sum();
            let in_cells: usize = cell_texts.iter().map(|c| c.matches(token).count()).sum();
            assert_eq!(
                in_body, 0,
                "cell token {token} leaked into body: {body_paras:?}"
            );
            assert_eq!(
                in_cells, 1,
                "cell token {token} count mismatch: {cell_texts:?}"
            );
        }

        let expected_body_tokens = [
            "Inventory Report",
            "Lead paragraph before ruled table.",
            "Bridge prose between tables.",
            "Final paragraph after all tables.",
        ];
        for token in expected_body_tokens {
            let in_body: usize = body_paras.iter().map(|p| p.matches(token).count()).sum();
            let in_cells: usize = cell_texts.iter().map(|c| c.matches(token).count()).sum();
            assert_eq!(
                in_body, 1,
                "body token {token} count mismatch: {body_paras:?}"
            );
            assert_eq!(
                in_cells, 0,
                "body token {token} leaked into cells: {cell_texts:?}"
            );
        }

        let body = find_wml_child(root, "body").expect("body");
        let first_p = body
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|el| el.kind == NodeKind::Paragraph)
            .expect("first body p");
        let h_style = find_wml_child(first_p, "pPr")
            .and_then(|p| find_wml_child(p, "pStyle"))
            .and_then(|s| s.wml_attr("val"));
        assert_eq!(h_style, Some("Heading1"));
    }

    #[test]
    fn does_not_merge_two_column_flowing_prose_or_1x1_callout_box_into_table() {
        let mut spans = Vec::new();
        for row in 0..26 {
            let y = 80.0 + f64::from(row) * 20.0;
            spans.push(make_span(
                &format!("Left prose line {row} continues flowing smoothly across column."),
                54.0,
                274.0,
                y,
                11.0,
                false,
            ));
            spans.push(make_span(
                &format!("Right prose line {row} continues independently down column."),
                336.0,
                556.0,
                y,
                11.0,
                false,
            ));
        }
        spans.push(make_span(
            "Callout box text",
            64.0,
            180.0,
            650.0,
            11.0,
            false,
        ));
        let rules = vec![
            make_h_rule(54.0, 558.0, 48.0),
            make_h_rule(54.0, 558.0, 744.0),
            make_h_rule(54.0, 274.0, 634.0),
            make_h_rule(54.0, 274.0, 666.0),
            make_v_rule(54.0, 634.0, 666.0),
            make_v_rule(274.0, 634.0, 666.0),
        ];

        let page = ExtractedPage {
            page_index: 0,
            width_pt: 612.0,
            height_pt: 792.0,
            spans,
            rules,
            images: Vec::new(),
        };

        let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
        let table_count = doc
            .blocks
            .iter()
            .filter(|b| matches!(b, DocBlock::Table(_)))
            .count();
        assert_eq!(
            table_count, 0,
            "2-col prose and 1x1 box must not emit tables"
        );
    }

    #[test]
    fn respects_max_pdf_table_grid_and_cancellation_on_dense_synthetic_rules() {
        let grid_lines = 80_usize; // 79 * 79 = 6_241 > MAX_PDF_TABLE_GRID (4_096)
        const { assert!(79 * 79 > MAX_PDF_TABLE_GRID) };
        let mut rules = Vec::with_capacity(grid_lines * 2);
        for i in 0..grid_lines {
            let pos = 50.0 + (i as f64) * 6.0;
            rules.push(make_h_rule(
                50.0,
                50.0 + ((grid_lines - 1) as f64) * 6.0,
                pos,
            ));
            rules.push(make_v_rule(
                pos,
                50.0,
                50.0 + ((grid_lines - 1) as f64) * 6.0,
            ));
        }
        let page = ExtractedPage {
            page_index: 0,
            width_pt: 612.0,
            height_pt: 792.0,
            spans: vec![
                make_span("CellText", 52.0, 96.0, 55.0, 8.0, false),
                make_span("Body paragraph survives", 54.0, 220.0, 650.0, 11.0, false),
            ],
            rules,
            images: Vec::new(),
        };

        let doc = reconstruct_document(std::slice::from_ref(&page), &CancellationToken::new())
            .expect("oversized rule grid should be bounded/skipped without OOM");
        assert!(
            doc.warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss),
            "expected Loss warning when skipping grid > MAX_PDF_TABLE_GRID"
        );
        let table_count = doc
            .blocks
            .iter()
            .filter(|b| matches!(b, DocBlock::Table(_)))
            .count();
        assert_eq!(table_count, 0);
        let has_body = doc.blocks.iter().any(|b| match b {
            DocBlock::Paragraph(p) => p
                .runs
                .iter()
                .map(|r| r.text.as_str())
                .collect::<String>()
                .contains("Body paragraph survives"),
            _ => false,
        });
        assert!(
            has_body,
            "surviving body paragraph missing: {:?}",
            doc.blocks
        );

        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let err = reconstruct_document(&[page], &cancelled).expect_err("cancelled must abort");
        assert_eq!(err, IoError::Cancelled);
    }

    #[test]
    fn reconstructs_2x2_combined_merge_and_centered_vmerge_and_header_over_right_aligned_numbers() {
        // 1) Ruled 3x3 table where (0..=1, 0..=1) is a 2x2 merged block and text sits right on y1.
        let ruled_page = ExtractedPage {
            page_index: 0,
            width_pt: 612.0,
            height_pt: 792.0,
            spans: vec![
                make_span("2x2Block", 90.0, 160.0, 132.0, 11.0, true),
                make_span("TopRight", 310.0, 370.0, 118.0, 11.0, false),
                make_span("MidRight", 310.0, 370.0, 146.0, 11.0, false),
                make_span("Bot0", 80.0, 120.0, 174.0, 11.0, false),
                make_span("Bot1", 200.0, 240.0, 174.0, 11.0, false),
                make_span("Bot2", 310.0, 350.0, 174.0, 11.0, false),
            ],
            rules: vec![
                // Outer box: x = 72..432, y = 100..184 (rows: 100..128..156..184, cols: 72..192..300..432)
                make_h_rule(72.0, 432.0, 100.0),
                make_h_rule(300.0, 432.0, 128.0),
                make_h_rule(72.0, 432.0, 156.0),
                make_h_rule(72.0, 432.0, 184.0),
                make_v_rule(72.0, 100.0, 184.0),
                make_v_rule(192.0, 156.0, 184.0),
                make_v_rule(300.0, 100.0, 184.0),
                make_v_rule(432.0, 100.0, 184.0),
            ],
            images: Vec::new(),
        };

        let doc =
            reconstruct_document(&[ruled_page], &CancellationToken::new()).expect("reconstruct");
        assert_eq!(doc.blocks.len(), 1);
        let DocBlock::Table(tbl) = &doc.blocks[0] else {
            panic!("expected ruled table, got {:?}", doc.blocks);
        };
        assert!(tbl.ruled);
        assert_eq!(tbl.rows.len(), 3);
        assert_eq!(tbl.rows[0].cells[0].col_span, 2);
        assert_eq!(
            tbl.rows[0].cells[0].v_merge,
            Some(super::DocTableVMerge::Restart)
        );
        assert_eq!(tbl.rows[1].cells[0].col_span, 2);
        assert_eq!(
            tbl.rows[1].cells[0].v_merge,
            Some(super::DocTableVMerge::Continue)
        );
        assert_eq!(tbl.rows[0].cells[0].paragraphs[0].runs[0].text, "2x2Block");

        // 2) Borderless table with left-aligned header over right-aligned numeric column.
        let borderless_page = ExtractedPage {
            page_index: 0,
            width_pt: 612.0,
            height_pt: 792.0,
            spans: vec![
                // Left-aligned header over right-aligned column 2 (x: 420..460 vs body x1=470)
                make_span("Item", 72.0, 100.0, 120.0, 11.0, true),
                make_span("Code", 220.0, 250.0, 120.0, 11.0, true),
                make_span("Cost", 418.0, 446.0, 120.0, 11.0, true),
                make_span("Desk", 72.0, 104.0, 140.0, 11.0, false),
                make_span("A10", 220.0, 242.0, 140.0, 11.0, false),
                make_span("$12.00", 434.0, 470.0, 140.0, 11.0, false),
                make_span("Chair", 72.0, 106.0, 160.0, 11.0, false),
                make_span("B20", 220.0, 242.0, 160.0, 11.0, false),
                make_span("$1,250.00", 418.0, 470.0, 160.0, 11.0, false),
            ],
            rules: Vec::new(),
            images: Vec::new(),
        };
        let doc2 = reconstruct_document(&[borderless_page], &CancellationToken::new())
            .expect("borderless");
        assert_eq!(doc2.blocks.len(), 1);
        let DocBlock::Table(tbl2) = &doc2.blocks[0] else {
            panic!("expected borderless table, got {:?}", doc2.blocks);
        };
        assert!(!tbl2.ruled);
        assert_eq!(tbl2.rows.len(), 3);
        assert_eq!(tbl2.rows[0].cells[2].paragraphs[0].runs[0].text, "Cost");
        assert_eq!(
            tbl2.rows[2].cells[2].paragraphs[0].runs[0].text,
            "$1,250.00"
        );
        assert_eq!(tbl2.rows[2].cells[2].paragraphs[0].align, Some("right"));
    }

    #[test]
    fn reconstructs_subtable_inside_two_column_prose_and_bounds_massive_rule_crossing() {
        // 1) Left prose column contains prose + 3-col borderless sub-table; right column has prose.
        let mut spans = vec![
            make_span(
                "Left column intro prose line.",
                50.0,
                260.0,
                80.0,
                11.0,
                false,
            ),
            make_span(
                "Left column second intro line.",
                50.0,
                260.0,
                96.0,
                11.0,
                false,
            ),
            make_span("K1", 50.0, 80.0, 124.0, 11.0, false),
            make_span("V1", 130.0, 160.0, 124.0, 11.0, false),
            make_span("N1", 210.0, 240.0, 124.0, 11.0, false),
            make_span("K2", 50.0, 80.0, 142.0, 11.0, false),
            make_span("V2", 130.0, 160.0, 142.0, 11.0, false),
            make_span("N2", 210.0, 240.0, 142.0, 11.0, false),
            make_span(
                "Left column closing prose line.",
                50.0,
                260.0,
                172.0,
                11.0,
                false,
            ),
        ];
        for r in 0..7 {
            spans.push(make_span(
                &format!("Right prose line {r} stays separate."),
                340.0,
                550.0,
                80.0 + f64::from(r) * 16.0,
                11.0,
                false,
            ));
        }
        let page = ExtractedPage {
            page_index: 0,
            width_pt: 612.0,
            height_pt: 792.0,
            spans,
            rules: Vec::new(),
            images: Vec::new(),
        };
        let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
        let tables: Vec<_> = doc
            .blocks
            .iter()
            .filter_map(|b| match b {
                DocBlock::Table(t) => Some(t),
                _ => None,
            })
            .collect();
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].col_widths_pt.len(), 3);
        assert_eq!(tables[0].rows.len(), 2);

        // 2) Pathological 400x400 crossing rules (160,000 potential pairs) stay fast and bounded.
        let mut dense_rules = Vec::with_capacity(800);
        for i in 0..400 {
            let coord = 20.0 + f64::from(i) * 1.6;
            dense_rules.push(make_h_rule(20.0, 660.0, coord));
            dense_rules.push(make_v_rule(coord, 20.0, 660.0));
        }
        let dense_page = ExtractedPage {
            page_index: 0,
            width_pt: 700.0,
            height_pt: 700.0,
            spans: vec![make_span("Still alive", 40.0, 120.0, 680.0, 11.0, false)],
            rules: dense_rules,
            images: Vec::new(),
        };
        let started = std::time::Instant::now();
        let dense_doc =
            reconstruct_document(&[dense_page], &CancellationToken::new()).expect("dense rules");
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        assert!(
            dense_doc
                .warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss)
        );
    }

    #[test]
    fn borderless_table_exceeding_max_pdf_table_grid_emits_single_warning_and_no_truncated_tail() {
        let row_count = 1_500_usize; // 3 * 1_500 = 4_500 > MAX_PDF_TABLE_GRID (4_096)
        const { assert!(3 * 1_500 > MAX_PDF_TABLE_GRID) };
        let mut spans = Vec::with_capacity(row_count * 3 + 1);
        for r in 0..row_count {
            let y = 60.0 + (r as f64) * 14.0;
            spans.push(make_span(&format!("A{r}"), 60.0, 100.0, y, 10.0, false));
            spans.push(make_span(&format!("B{r}"), 220.0, 260.0, y, 10.0, false));
            spans.push(make_span(&format!("C{r}"), 380.0, 420.0, y, 10.0, false));
        }
        let tail_y = 60.0 + (row_count as f64) * 14.0 + 40.0;
        spans.push(make_span(
            "After oversized borderless table",
            60.0,
            280.0,
            tail_y,
            11.0,
            false,
        ));

        let page = ExtractedPage {
            page_index: 0,
            width_pt: 612.0,
            height_pt: tail_y + 60.0,
            spans,
            rules: Vec::new(),
            images: Vec::new(),
        };

        let started = std::time::Instant::now();
        let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(1),
            "oversized borderless scan took too long: {:?}",
            started.elapsed()
        );

        let loss_warnings: Vec<_> = doc
            .warnings
            .iter()
            .filter(|w| w.kind == ImportWarningKind::Loss)
            .collect();
        assert_eq!(
            loss_warnings.len(),
            1,
            "expected exactly 1 Loss warning, got {loss_warnings:?}"
        );
        assert!(
            loss_warnings[0].message.contains("MAX_PDF_TABLE_GRID"),
            "unexpected warning message: {:?}",
            loss_warnings[0]
        );

        let table_count = doc
            .blocks
            .iter()
            .filter(|b| matches!(b, DocBlock::Table(_)))
            .count();
        assert_eq!(
            table_count, 0,
            "must not emit truncated suffix table past MAX_PDF_TABLE_GRID"
        );
        let has_tail = doc.blocks.iter().any(|b| match b {
            DocBlock::Paragraph(p) => p
                .runs
                .iter()
                .map(|r| r.text.as_str())
                .collect::<String>()
                .contains("After oversized borderless table"),
            _ => false,
        });
        assert!(has_tail, "surviving tail paragraph missing");
    }

    #[test]
    fn tall_three_column_left_aligned_prose_emits_zero_tables() {
        let rows = 28_usize; // y from 60 to 60 + 27*23 = 681 => band_height >= 621 >= 0.70 * 792
        let mut spans = Vec::with_capacity(rows * 3);
        for r in 0..rows {
            let y = 60.0 + (r as f64) * 23.0;
            spans.push(make_span(
                &format!("First prose column sentence row {r} flows down page."),
                45.0,
                195.0,
                y,
                10.0,
                false,
            ));
            spans.push(make_span(
                &format!("Second prose column sentence row {r} flows down page."),
                225.0,
                375.0,
                y,
                10.0,
                false,
            ));
            spans.push(make_span(
                &format!("Third prose column sentence row {r} flows down page."),
                405.0,
                555.0,
                y,
                10.0,
                false,
            ));
        }

        let page = ExtractedPage {
            page_index: 0,
            width_pt: 612.0,
            height_pt: 792.0,
            spans,
            rules: Vec::new(),
            images: Vec::new(),
        };

        let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
        let table_count = doc
            .blocks
            .iter()
            .filter(|b| matches!(b, DocBlock::Table(_)))
            .count();
        assert_eq!(
            table_count, 0,
            "tall 3-column prose must emit zero tables anywhere (including bottom tail)"
        );
    }

    #[test]
    fn reconstructs_open_sided_ruled_tables_with_three_columns_and_three_rows() {
        // A) Export a .docx 3x3 table with top/bottom/insideH/insideV and omitted left/right outer borders.
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:t>Open-sided intro text.</w:t></w:r></w:p>
                <w:tbl>
                  <w:tblPr>
                    <w:tblW w:w="8640" w:type="dxa"/>
                    <w:tblBorders>
                      <w:top w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:left w:val="nil"/>
                      <w:bottom w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:right w:val="nil"/>
                      <w:insideH w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                      <w:insideV w:val="single" w:sz="4" w:space="0" w:color="000000"/>
                    </w:tblBorders>
                  </w:tblPr>
                  <w:tblGrid>
                    <w:gridCol w:w="2880"/>
                    <w:gridCol w:w="2880"/>
                    <w:gridCol w:w="2880"/>
                  </w:tblGrid>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>LeftH</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>MidH</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>RightH</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Left1</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Mid1</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Right1</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Left2</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Mid2</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Right2</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
                <w:p><w:r><w:t>Open-sided outro text.</w:t></w:r></w:p>
              </w:body>
            </w:document>"#
        );

        let pkg = build_docx_package(&doc_xml);
        let registry = FormatRegistry::with_builtin_codecs();
        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };
        let pdf = registry
            .export_bytes(&FormatId::Pdf, &ctx, &ExportOptions::default())
            .expect("export open-sided table pdf");
        let imported = registry
            .import_bytes(&FormatId::Pdf, &pdf.bytes, &ImportOptions::default())
            .expect("import open-sided table pdf");
        let root = &imported.package.main_part().root;

        let mut tables = Vec::new();
        collect_kind(root, NodeKind::Table, &mut tables);
        assert_eq!(tables.len(), 1, "expected 1 open-sided table");
        let rows = table_rows(tables[0]);
        assert_eq!(rows.len(), 3, "expected 3 rows");
        let expected = [
            ["LeftH", "MidH", "RightH"],
            ["Left1", "Mid1", "Right1"],
            ["Left2", "Mid2", "Right2"],
        ];
        let mut all_cells = Vec::new();
        for (r_idx, row_el) in rows.iter().enumerate() {
            let cells = row_cells(row_el);
            assert_eq!(cells.len(), 3, "row {r_idx} expected 3 cells");
            for (c_idx, cell) in cells.iter().enumerate() {
                let txt = cell_text(cell);
                assert_eq!(txt.trim(), expected[r_idx][c_idx]);
                all_cells.push(txt);
            }
        }
        let body_paras = body_direct_paragraph_texts(root);
        for token in expected.into_iter().flatten() {
            let in_body: usize = body_paras.iter().map(|p| p.matches(token).count()).sum();
            let in_cells: usize = all_cells.iter().map(|c| c.matches(token).count()).sum();
            assert_eq!(
                in_body, 0,
                "outer/inner cell {token} leaked to body: {body_paras:?}"
            );
            assert_eq!(in_cells, 1, "cell {token} count mismatch");
        }

        // B) Gridlines-only 3x3 table (insideH + insideV only, zero outer borders).
        let grid_only_page = ExtractedPage {
            page_index: 0,
            width_pt: 612.0,
            height_pt: 792.0,
            spans: vec![
                make_span("G00", 80.0, 120.0, 114.0, 11.0, false),
                make_span("G01", 200.0, 240.0, 114.0, 11.0, false),
                make_span("G02", 320.0, 360.0, 114.0, 11.0, false),
                make_span("G10", 80.0, 120.0, 144.0, 11.0, false),
                make_span("G11", 200.0, 240.0, 144.0, 11.0, false),
                make_span("G12", 320.0, 360.0, 144.0, 11.0, false),
                make_span("G20", 80.0, 120.0, 174.0, 11.0, false),
                make_span("G21", 200.0, 240.0, 174.0, 11.0, false),
                make_span("G22", 320.0, 360.0, 174.0, 11.0, false),
            ],
            rules: vec![
                make_h_rule(72.0, 432.0, 130.0),
                make_h_rule(72.0, 432.0, 160.0),
                make_v_rule(192.0, 100.0, 190.0),
                make_v_rule(312.0, 100.0, 190.0),
            ],
            images: Vec::new(),
        };
        let grid_doc =
            reconstruct_document(&[grid_only_page], &CancellationToken::new()).expect("grid-only");
        assert_eq!(grid_doc.blocks.len(), 1);
        let DocBlock::Table(grid_tbl) = &grid_doc.blocks[0] else {
            panic!("expected 3x3 grid-only table, got {:?}", grid_doc.blocks);
        };
        assert_eq!(grid_tbl.col_widths_pt.len(), 3);
        assert_eq!(grid_tbl.rows.len(), 3);
        assert_eq!(grid_tbl.rows[0].cells[0].paragraphs[0].runs[0].text, "G00");
        assert_eq!(grid_tbl.rows[2].cells[2].paragraphs[0].runs[0].text, "G22");
    }
}
