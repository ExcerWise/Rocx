//! Detection of inline text underlines and horizontal-rule signature blocks.

use crate::pdf_import::collector::{ExtractedGlyphSpan, ExtractedPage, ExtractedRule};
use crate::pdf_import::structure::{
    DocBorder, DocTable, DocTableCell, DocTableRow, empty_doc_paragraph,
    reconstruct_cell_paragraphs,
};
use crate::pdf_import::tables::{DetectedTable, MERGE_GAP_PT, SNAP_TOL_PT};
use rocx_paint_ir::Rgba8;

const MAX_UNDERLINE_THICKNESS_PT: f64 = 2.5;
const MIN_SIG_RULE_WIDTH_PT: f64 = 36.0;
const MIN_SIG_RULE_GAP_PT: f64 = 10.0;
const MIN_SPACER_COL_WIDTH_PT: f64 = 4.0;
const SIG_LABEL_X_TOL_PT: f64 = 8.0;

#[derive(Debug, Clone)]
struct HRuleEntry {
    rule_idx: usize,
    y: f64,
    x0: f64,
    x1: f64,
    thickness_pt: f64,
    color: Rgba8,
}

#[derive(Debug, Clone)]
struct MergedSigRule {
    y: f64,
    x0: f64,
    x1: f64,
    thickness_pt: f64,
    color: Rgba8,
    source_indices: Vec<usize>,
}

/// Detects horizontal rules that act as underlines beneath text spans.
///
/// Returns `(underlined_spans, consumed_rules)` masks indexed into `page.spans` and `page.rules`.
pub(crate) fn detect_underline_rules(
    page: &ExtractedPage,
    skip_rules: &[bool],
) -> (Vec<bool>, Vec<bool>) {
    let mut underlined = vec![false; page.spans.len()];
    let mut consumed_rules = skip_rules.to_vec();
    consumed_rules.resize(page.rules.len(), false);

    for (r_idx, rule) in page.rules.iter().enumerate() {
        if consumed_rules[r_idx] {
            continue;
        }
        if !rule.horizontal || rule.color.a == 0 || rule.thickness_pt > MAX_UNDERLINE_THICKNESS_PT {
            continue;
        }
        if !rule.x0.is_finite()
            || !rule.y0.is_finite()
            || !rule.x1.is_finite()
            || !rule.y1.is_finite()
        {
            continue;
        }
        if rule_touches_vertical_rule(rule, page) {
            continue;
        }
        let rx0 = rule.x0.min(rule.x1);
        let rx1 = rule.x0.max(rule.x1);
        let rw = rx1 - rx0;
        if rw <= 0.0 {
            continue;
        }

        let mut matched_indices = Vec::new();
        let mut intervals = Vec::new();
        let mut total_span_w = 0.0_f64;

        for (s_idx, span) in page.spans.iter().enumerate() {
            if !span.text.chars().any(|c| !c.is_whitespace()) {
                continue;
            }
            let fs = span.font_size_pt.max(6.0);
            let y_ok = rule.y0 >= span.baseline_y - 0.5 && rule.y1 <= span.baseline_y + 0.45 * fs;
            let x_ok = span.x1 > rx0 - 1.5 && span.x0 < rx1 + 1.5;
            if y_ok && x_ok {
                let lo = span.x0.max(rx0);
                let hi = span.x1.min(rx1);
                if hi > lo {
                    matched_indices.push(s_idx);
                    intervals.push((lo, hi));
                    total_span_w += (span.x1 - span.x0).max(0.0);
                }
            }
        }

        if matched_indices.is_empty() {
            continue;
        }
        let covered = merged_interval_len(intervals);
        if covered / rw >= 0.80 && rw <= total_span_w * 1.15 {
            consumed_rules[r_idx] = true;
            for s_idx in matched_indices {
                underlined[s_idx] = true;
            }
        }
    }

    (underlined, consumed_rules)
}

/// Detects horizontal-rule signature rows (2+ collinear rules separated by gaps) and emits
/// borderless tables whose segment cells carry top or bottom borders.
pub(crate) fn detect_signature_rule_tables(
    page: &ExtractedPage,
    body_font_size: f64,
    page_left_x0: f64,
    consumed_spans: &mut [bool],
    consumed_rules: &mut [bool],
) -> Vec<DetectedTable> {
    let entries = collect_candidate_hrules(page, consumed_rules);
    if entries.len() < 2 {
        return Vec::new();
    }

    let groups = group_and_merge_hrules(entries);
    let mut tables = Vec::new();

    for group in groups {
        if group.len() < 2 {
            continue;
        }
        if !has_valid_signature_gaps(&group) {
            continue;
        }
        if let Some(table) = build_signature_table(
            page,
            &group,
            body_font_size,
            page_left_x0,
            consumed_spans,
            consumed_rules,
        ) {
            tables.push(table);
        }
    }

    tables
}

fn collect_candidate_hrules(page: &ExtractedPage, consumed_rules: &[bool]) -> Vec<HRuleEntry> {
    let mut entries = Vec::new();
    for (rule_idx, rule) in page.rules.iter().enumerate() {
        if consumed_rules.get(rule_idx).copied().unwrap_or(false) {
            continue;
        }
        if !rule.horizontal || rule.color.a == 0 {
            continue;
        }
        if !rule.x0.is_finite()
            || !rule.y0.is_finite()
            || !rule.x1.is_finite()
            || !rule.y1.is_finite()
        {
            continue;
        }
        if rule_touches_vertical_rule(rule, page) {
            continue;
        }
        let x0 = rule.x0.min(rule.x1);
        let x1 = rule.x0.max(rule.x1);
        if x1 - x0 < MIN_SIG_RULE_WIDTH_PT {
            continue;
        }
        entries.push(HRuleEntry {
            rule_idx,
            y: 0.5 * (rule.y0 + rule.y1),
            x0,
            x1,
            thickness_pt: rule.thickness_pt.max(0.25),
            color: rule.color,
        });
    }
    entries.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x0.total_cmp(&b.x0)));
    entries
}

fn group_and_merge_hrules(entries: Vec<HRuleEntry>) -> Vec<Vec<MergedSigRule>> {
    let mut groups: Vec<Vec<MergedSigRule>> = Vec::new();
    let mut start = 0_usize;

    for idx in 1..=entries.len() {
        let split = idx == entries.len() || entries[idx].y - entries[start].y > SNAP_TOL_PT;
        if split {
            groups.push(merge_row_segments(&entries[start..idx]));
            start = idx;
        }
    }

    groups
}

fn merge_row_segments(cluster: &[HRuleEntry]) -> Vec<MergedSigRule> {
    let mean_y = cluster.iter().map(|r| r.y).sum::<f64>() / cluster.len() as f64;
    let mut sorted = cluster.to_vec();
    sorted.sort_by(|a, b| a.x0.total_cmp(&b.x0).then_with(|| a.x1.total_cmp(&b.x1)));

    let mut out: Vec<MergedSigRule> = Vec::new();
    for seg in sorted {
        if let Some(last) = out.last_mut()
            && seg.x0 <= last.x1 + MERGE_GAP_PT
        {
            last.x1 = last.x1.max(seg.x1);
            last.thickness_pt = last.thickness_pt.max(seg.thickness_pt);
            last.source_indices.push(seg.rule_idx);
        } else {
            out.push(MergedSigRule {
                y: mean_y,
                x0: seg.x0,
                x1: seg.x1,
                thickness_pt: seg.thickness_pt,
                color: seg.color,
                source_indices: vec![seg.rule_idx],
            });
        }
    }
    out
}

fn has_valid_signature_gaps(segs: &[MergedSigRule]) -> bool {
    segs.windows(2)
        .all(|pair| pair[1].x0 - pair[0].x1 >= MIN_SIG_RULE_GAP_PT)
}

fn build_signature_table(
    page: &ExtractedPage,
    segs: &[MergedSigRule],
    body_font_size: f64,
    page_left_x0: f64,
    consumed_spans: &mut [bool],
    consumed_rules: &mut [bool],
) -> Option<DetectedTable> {
    let rule_y = segs[0].y;
    let fs = body_font_size.max(8.0);
    let below_band = collect_signature_spans(
        page,
        segs,
        consumed_spans,
        (rule_y - 1.0, rule_y + 4.0 * fs),
        2.2 * fs,
        true,
    );
    let (matched, labels_below) = if !below_band.is_empty() {
        (below_band, true)
    } else {
        let above_band = collect_signature_spans(
            page,
            segs,
            consumed_spans,
            (rule_y - 3.0 * fs, rule_y + 1.0),
            2.2 * fs,
            false,
        );
        (above_band, false)
    };
    if matched.is_empty() {
        return None;
    }

    let mut seg_spans: Vec<Vec<&ExtractedGlyphSpan>> = vec![Vec::new(); segs.len()];
    let mut min_y0 = rule_y;
    let mut max_y1 = rule_y;

    for (seg_idx, span_idx) in &matched {
        let span = &page.spans[*span_idx];
        seg_spans[*seg_idx].push(span);
        min_y0 = min_y0.min(span.y0);
        max_y1 = max_y1.max(span.y1);
        consumed_spans[*span_idx] = true;
    }

    for seg in segs {
        for &r_idx in &seg.source_indices {
            if let Some(flag) = consumed_rules.get_mut(r_idx) {
                *flag = true;
            }
        }
    }

    let mut col_widths_pt = Vec::with_capacity(segs.len() * 2 - 1);
    let mut cells = Vec::with_capacity(segs.len() * 2 - 1);

    for (idx, seg) in segs.iter().enumerate() {
        if idx > 0 {
            let gap = seg.x0 - segs[idx - 1].x1;
            if gap >= MIN_SPACER_COL_WIDTH_PT {
                col_widths_pt.push(gap);
                cells.push(DocTableCell {
                    col_span: 1,
                    v_merge: None,
                    paragraphs: vec![empty_doc_paragraph()],
                    top_border: None,
                    bottom_border: None,
                });
            }
        }

        let border = DocBorder {
            thickness_pt: seg.thickness_pt,
            color: seg.color,
        };
        let mut paragraphs = reconstruct_cell_paragraphs(seg.x0, seg.x1, &seg_spans[idx]);
        if labels_below
            && let Some(first_span_y0) = seg_spans[idx]
                .iter()
                .map(|s| s.y0)
                .reduce(f64::min)
            && let Some(first_para) = paragraphs.first_mut()
        {
            first_para.space_before_pt = (first_span_y0 - rule_y).clamp(0.0, 24.0);
        }

        let (top_border, bottom_border) = if labels_below {
            (Some(border), None)
        } else {
            (None, Some(border))
        };

        col_widths_pt.push((seg.x1 - seg.x0).max(12.0));
        cells.push(DocTableCell {
            col_span: 1,
            v_merge: None,
            paragraphs,
            top_border,
            bottom_border,
        });
    }

    let x0 = segs[0].x0;
    let x1 = segs[segs.len() - 1].x1;
    let indent_left_pt = (x0 - page_left_x0).max(0.0);

    Some(DetectedTable {
        x0,
        y0: min_y0,
        x1,
        y1: max_y1,
        table: DocTable {
            ruled: false,
            border_color: Rgba8::BLACK,
            indent_left_pt,
            col_widths_pt,
            rows: vec![DocTableRow { cells }],
        },
    })
}

fn collect_signature_spans(
    page: &ExtractedPage,
    segs: &[MergedSigRule],
    consumed_spans: &[bool],
    y_band: (f64, f64),
    max_line_gap: f64,
    from_top: bool,
) -> Vec<(usize, usize)> {
    let mut candidates: Vec<(usize, usize, f64)> = Vec::new();
    for (s_idx, span) in page.spans.iter().enumerate() {
        if consumed_spans.get(s_idx).copied().unwrap_or(false) {
            continue;
        }
        if !span.text.chars().any(|c| !c.is_whitespace()) {
            continue;
        }
        let cy = 0.5 * (span.y0 + span.y1);
        if cy < y_band.0 || cy > y_band.1 {
            continue;
        }
        if let Some(seg_idx) = match_span_to_unique_segment(span, segs) {
            candidates.push((seg_idx, s_idx, span.baseline_y));
        } else {
            return Vec::new();
        }
    }

    if candidates.is_empty() {
        return Vec::new();
    }

    let mut baselines: Vec<f64> = candidates.iter().map(|c| c.2).collect();
    baselines.sort_by(f64::total_cmp);
    if !from_top {
        baselines.reverse();
    }

    let mut kept_baselines = vec![baselines[0]];
    for &b in &baselines[1..] {
        let prev = *kept_baselines.last().unwrap_or(&b);
        if (b - prev).abs() <= max_line_gap {
            kept_baselines.push(b);
        } else {
            break;
        }
    }
    let min_keep = kept_baselines.iter().copied().fold(f64::INFINITY, f64::min) - 1.0;
    let max_keep = kept_baselines
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max)
        + 1.0;

    candidates
        .into_iter()
        .filter(|c| c.2 >= min_keep && c.2 <= max_keep)
        .map(|(seg_idx, s_idx, _)| (seg_idx, s_idx))
        .collect()
}

fn match_span_to_unique_segment(span: &ExtractedGlyphSpan, segs: &[MergedSigRule]) -> Option<usize> {
    let mut matched = None;
    for (idx, seg) in segs.iter().enumerate() {
        let lo = seg.x0 - SIG_LABEL_X_TOL_PT;
        let hi = seg.x1 + SIG_LABEL_X_TOL_PT;
        if span.x0 >= lo && span.x1 <= hi {
            if matched.is_some() {
                return None;
            }
            matched = Some(idx);
        }
    }
    matched
}

fn rule_touches_vertical_rule(rule: &ExtractedRule, page: &ExtractedPage) -> bool {
    let rx0 = rule.x0.min(rule.x1);
    let rx1 = rule.x0.max(rule.x1);
    let ry0 = rule.y0.min(rule.y1);
    let ry1 = rule.y0.max(rule.y1);
    let tol = SNAP_TOL_PT;
    page.rules.iter().any(|vr| {
        if vr.horizontal || vr.color.a == 0 {
            return false;
        }
        let vx = 0.5 * (vr.x0 + vr.x1);
        let vy0 = vr.y0.min(vr.y1);
        let vy1 = vr.y0.max(vr.y1);
        vx >= rx0 - tol && vx <= rx1 + tol && ry1 >= vy0 - tol && ry0 <= vy1 + tol
    })
}

fn merged_interval_len(mut intervals: Vec<(f64, f64)>) -> f64 {
    if intervals.is_empty() {
        return 0.0;
    }
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut total = 0.0_f64;
    let mut cur_lo = intervals[0].0;
    let mut cur_hi = intervals[0].1;
    for &(lo, hi) in &intervals[1..] {
        if lo <= cur_hi {
            cur_hi = cur_hi.max(hi);
        } else {
            total += cur_hi - cur_lo;
            cur_lo = lo;
            cur_hi = hi;
        }
    }
    total + (cur_hi - cur_lo)
}
