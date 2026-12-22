use super::{
    BTreeMap, BTreeSet, BaselineLine, CancellationToken, DetectedTable, DocTable, DocTableCell,
    DocTableRow, DocTableVMerge, Dsu, EDGE_MATCH_TOL_PT, ExtractedGlyphSpan, ExtractedPage,
    ExtractedRule, INTERSECT_TOL_PT, ImportWarning, ImportWarningKind, IoError, LineChunk,
    MAX_PDF_TABLE_COLS, MAX_PDF_TABLE_GRID, MAX_SWEEP_CROSSINGS_PER_RULE, MAX_TOTAL_SWEEP_STEPS,
    MERGE_GAP_PT, MIN_CELL_EDGE_GAP_PT, MIN_RULE_SEG_LEN_PT, MIN_TABLE_HEIGHT_PT,
    MIN_TABLE_WIDTH_PT, OrderedF64, Rgba8, RuleComponent, RuleSeg, RuledCellGrid, RuledCellSpec,
    SNAP_TOL_PT, SweepEvent, WhitespaceBandOutcome, WhitespaceTableBand, empty_doc_paragraph,
    reconstruct_cell_paragraphs, try_build_whitespace_band,
};

pub(crate) type RuledTablesOutput = (Vec<DetectedTable>, Vec<bool>, Vec<bool>);

/// Detects line-ruled tables on `page`, returning detected tables, consumed spans, and consumed rules.
pub(crate) fn detect_ruled_tables(
    page: &ExtractedPage,
    cancel: &CancellationToken,
    warnings: &mut Vec<ImportWarning>,
) -> Result<RuledTablesOutput, IoError> {
    cancel.check()?;
    let mut consumed = vec![false; page.spans.len()];
    let mut consumed_rules = vec![false; page.rules.len()];
    if page.rules.is_empty() {
        return Ok((Vec::new(), consumed, consumed_rules));
    }

    let h_segs = collect_snapped_segments(&page.rules, true);
    let v_segs = collect_snapped_segments(&page.rules, false);
    if h_segs.is_empty() || v_segs.is_empty() {
        return Ok((Vec::new(), consumed, consumed_rules));
    }

    let (components, mut hit_limit) = cluster_intersecting_components(&h_segs, &v_segs, cancel)?;
    let mut tables = Vec::new();

    for comp in components {
        cancel.check()?;
        let comp_h: Vec<RuleSeg> = comp.h_idxs.iter().map(|&i| h_segs[i].clone()).collect();
        let comp_v: Vec<RuleSeg> = comp.v_idxs.iter().map(|&i| v_segs[i].clone()).collect();
        if let Some(table) = build_ruled_table_from_component(
            &comp_h,
            &comp_v,
            &page.spans,
            &mut consumed,
            &mut hit_limit,
        ) {
            for seg in comp_h.iter().chain(comp_v.iter()) {
                for &r_idx in &seg.source_rule_indices {
                    if let Some(flag) = consumed_rules.get_mut(r_idx) {
                        *flag = true;
                    }
                }
            }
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

    Ok((tables, consumed, consumed_rules))
}

pub(super) fn collect_snapped_segments(rules: &[ExtractedRule], horizontal: bool) -> Vec<RuleSeg> {
    let mut raw = Vec::new();
    for (source_rule_idx, r) in rules.iter().enumerate() {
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
                source_rule_indices: vec![source_rule_idx],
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

pub(super) fn merge_collinear_cluster(cluster: &[RuleSeg], out: &mut Vec<RuleSeg>) {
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
                cur.source_rule_indices.extend(seg.source_rule_indices);
            }
            Some(cur) => {
                out.push(cur.clone());
                active = Some(RuleSeg {
                    coord: mean_coord,
                    start: seg.start,
                    end: seg.end,
                    color: seg.color,
                    source_rule_indices: seg.source_rule_indices,
                });
            }
            None => {
                active = Some(RuleSeg {
                    coord: mean_coord,
                    start: seg.start,
                    end: seg.end,
                    color: seg.color,
                    source_rule_indices: seg.source_rule_indices,
                });
            }
        }
    }
    if let Some(cur) = active {
        out.push(cur);
    }
}

pub(super) fn cluster_intersecting_components(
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
                let h = &h_segs[ev.idx];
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

pub(super) fn build_ruled_table_from_component(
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
                top_border: None,
                bottom_border: None,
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
            indent_left_pt: 0.0,
            col_widths_pt,
            rows: doc_rows,
        },
    })
}

pub(super) fn derive_grid_edges(primary_segs: &[RuleSeg], cross_segs: &[RuleSeg]) -> Vec<f64> {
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

pub(super) fn cluster_scalar_edges(values: &[f64]) -> Vec<f64> {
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

pub(super) fn collapse_close_edges(edges: &[f64], min_gap: f64) -> Vec<f64> {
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

pub(super) fn build_ruled_cell_grid(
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

pub(super) fn has_segment_covering(segs: &[RuleSeg], coord: f64, span_a: f64, span_b: f64) -> bool {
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

pub(super) fn perimeter_rule_coverage(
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

pub(super) fn collect_spans_in_box<'a>(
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

pub(super) fn locate_grid_bin(edges: &[f64], val: f64) -> usize {
    let max_bin = edges.len().saturating_sub(2);
    let pos = edges.partition_point(|&e| e <= val);
    pos.saturating_sub(1).min(max_bin)
}

pub(super) fn dominant_rule_color(comp_h: &[RuleSeg], comp_v: &[RuleSeg]) -> Rgba8 {
    let mut counts: BTreeMap<(u8, u8, u8), usize> = BTreeMap::new();
    for s in comp_h.iter().chain(comp_v.iter()) {
        *counts.entry((s.color.r, s.color.g, s.color.b)).or_insert(0) += 1;
    }
    counts
        .into_iter()
        .max_by_key(|(_, count)| *count)
        .map_or(Rgba8::BLACK, |((r, g, b), _)| Rgba8::rgb(r, g, b))
}

pub(super) fn chunk_word_count(ch: &LineChunk) -> usize {
    ch.runs
        .iter()
        .flat_map(|r| r.text.split_whitespace())
        .count()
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

pub(super) fn estimate_baseline_pitch(lines: &[BaselineLine]) -> f64 {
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
