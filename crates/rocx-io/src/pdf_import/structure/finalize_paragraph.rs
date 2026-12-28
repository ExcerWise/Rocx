use super::{
    BASELINE_CLUSTER_RATIO, BTreeMap, BaselineLine, DocParagraph, DocRun, ExtractedGlyphSpan,
    IndexedSpan, LineChunk, MAX_HEADING_CHARS, MAX_HEADING_LINES, PendingBlockKind,
    PendingParagraph, PositionedBlock, RegionLines, TextLine, WORD_SPACE_GAP_RATIO,
};

const LIST_TAB_GAP_RATIO: f64 = 0.45;
const JUSTIFIED_WORD_GAP_RATIO: f64 = 0.34;
const DEFAULT_LINE_HEIGHT_FACTOR: f64 = 1.22;
const MAX_PROSE_LEFT_INDENT_PT: f64 = 72.0;
const MAX_PROSE_HANGING_PT: f64 = 48.0;
const MAX_PROSE_FIRST_LINE_PT: f64 = 48.0;

struct MarkerInfo {
    starts_with_list_marker: bool,
    body_x0: Option<f64>,
    has_tab_gap: bool,
    marker_byte_len: usize,
}

struct IndentSpec {
    left_pt: f64,
    hanging_pt: f64,
    first_line_pt: f64,
}

pub(super) struct ParagraphAlignCtx {
    pub(super) col_x0: f64,
    pub(super) col_x1: f64,
    pub(super) page_width_pt: f64,
}

pub(crate) fn cluster_indexed_spans_into_baseline_lines(
    spans: &[IndexedSpan<'_>],
) -> Vec<BaselineLine> {
    let mut sorted = spans.to_vec();
    sorted.sort_by(|a, b| {
        a.span
            .baseline_y
            .total_cmp(&b.span.baseline_y)
            .then_with(|| a.span.x0.total_cmp(&b.span.x0))
    });

    let mut groups: Vec<Vec<IndexedSpan<'_>>> = Vec::new();
    let mut group_baselines: Vec<(f64, f64)> = Vec::new();

    for item in sorted {
        let mut target_idx: Option<usize> = None;
        for (idx, &(base_y, max_fs)) in group_baselines.iter().enumerate().rev() {
            let tol = BASELINE_CLUSTER_RATIO * max_fs.max(item.span.font_size_pt).max(4.0);
            if (item.span.baseline_y - base_y).abs() <= tol {
                target_idx = Some(idx);
                break;
            }
            if base_y < item.span.baseline_y - tol * 2.0 {
                break;
            }
        }
        if let Some(idx) = target_idx {
            groups[idx].push(item);
            let n = groups[idx].len() as f64;
            let (cur_y, cur_fs) = group_baselines[idx];
            group_baselines[idx] = (
                (cur_y * (n - 1.0) + item.span.baseline_y) / n,
                cur_fs.max(item.span.font_size_pt),
            );
        } else {
            group_baselines.push((item.span.baseline_y, item.span.font_size_pt));
            groups.push(vec![item]);
        }
    }

    let mut lines: Vec<BaselineLine> = groups.into_iter().filter_map(build_baseline_line).collect();
    lines.sort_by(|a, b| {
        a.baseline_y
            .total_cmp(&b.baseline_y)
            .then_with(|| a.x0.total_cmp(&b.x0))
    });
    lines
}

pub(super) fn build_baseline_line(mut spans: Vec<IndexedSpan<'_>>) -> Option<BaselineLine> {
    spans.sort_by(|a, b| {
        a.span
            .x0
            .total_cmp(&b.span.x0)
            .then_with(|| a.span.baseline_y.total_cmp(&b.span.baseline_y))
    });

    let mut chunk_groups: Vec<Vec<IndexedSpan<'_>>> = Vec::new();
    for item in spans {
        let start_new = chunk_groups
            .last()
            .and_then(|grp| grp.last())
            .is_some_and(|prev| {
                let eff_fs = prev.span.font_size_pt.max(item.span.font_size_pt).max(1.0);
                let gap = item.span.x0 - prev.span.x1;
                gap >= (1.5 * eff_fs).max(10.0)
            });
        if start_new || chunk_groups.is_empty() {
            chunk_groups.push(vec![item]);
        } else if let Some(last_grp) = chunk_groups.last_mut() {
            last_grp.push(item);
        }
    }

    let chunks: Vec<LineChunk> = chunk_groups
        .into_iter()
        .filter_map(build_line_chunk)
        .collect();
    if chunks.is_empty() {
        return None;
    }

    let x0 = chunks.iter().map(|c| c.x0).fold(f64::INFINITY, f64::min);
    let y0 = chunks.iter().map(|c| c.y0).fold(f64::INFINITY, f64::min);
    let x1 = chunks
        .iter()
        .map(|c| c.x1)
        .fold(f64::NEG_INFINITY, f64::max);
    let y1 = chunks
        .iter()
        .map(|c| c.y1)
        .fold(f64::NEG_INFINITY, f64::max);
    let baseline_y = chunks.iter().map(|c| c.baseline_y).sum::<f64>() / chunks.len() as f64;
    let dominant_font_size = chunks
        .iter()
        .map(|c| c.dominant_font_size)
        .fold(0.0_f64, f64::max)
        .max(1.0);

    Some(BaselineLine {
        x0,
        y0,
        x1,
        y1,
        baseline_y,
        dominant_font_size,
        chunks,
    })
}

pub(super) fn build_line_chunk(spans: Vec<IndexedSpan<'_>>) -> Option<LineChunk> {
    let (runs, _) = if super::bidi_line::is_rtl_line(&spans) {
        super::bidi_line::build_rtl_runs_from_visual_spans(&spans)
    } else if super::bidi_line::has_any_rtl(&spans) {
        super::bidi_line::build_ltr_runs_with_rtl_islands(&spans)
    } else {
        build_runs_from_indexed_spans(&spans)
    };
    if runs.is_empty() {
        return None;
    }
    let x0 = spans
        .iter()
        .map(|s| s.span.x0)
        .fold(f64::INFINITY, f64::min);
    let y0 = spans
        .iter()
        .map(|s| s.span.y0)
        .fold(f64::INFINITY, f64::min);
    let x1 = spans
        .iter()
        .map(|s| s.span.x1)
        .fold(f64::NEG_INFINITY, f64::max);
    let y1 = spans
        .iter()
        .map(|s| s.span.y1)
        .fold(f64::NEG_INFINITY, f64::max);
    let baseline_y = spans.iter().map(|s| s.span.baseline_y).sum::<f64>() / spans.len() as f64;
    let (dominant_font_size, _, _) = summarize_line_runs(&runs);
    let orig_indices = spans.into_iter().map(|s| s.orig_idx).collect();

    Some(LineChunk {
        x0,
        y0,
        x1,
        y1,
        baseline_y,
        dominant_font_size,
        runs,
        orig_indices,
    })
}

pub(super) fn build_runs_from_indexed_spans(spans: &[IndexedSpan<'_>]) -> (Vec<DocRun>, Vec<f64>) {
    let mut runs: Vec<DocRun> = Vec::new();
    let mut word_gap_ratios: Vec<f64> = Vec::new();
    let mut prev_span: Option<&ExtractedGlyphSpan> = None;

    for &item in spans {
        let span = item.span;
        let mut prefix_space = false;
        if let Some(prev) = prev_span {
            let gap = span.x0 - prev.x1;
            let eff_fs = prev.font_size_pt.max(span.font_size_pt).max(1.0);
            let min_fs = prev.font_size_pt.min(span.font_size_pt).max(1.0);
            let prev_ends_ws = runs
                .last()
                .is_some_and(|r| r.text.chars().last().is_some_and(char::is_whitespace));
            let next_starts_ws = span.text.chars().next().is_some_and(char::is_whitespace);
            if !prev_ends_ws
                && !next_starts_ws
                && (gap > WORD_SPACE_GAP_RATIO * eff_fs
                    || ((span.preceded_by_space || prev.followed_by_space) && gap > -0.15 * min_fs))
            {
                prefix_space = true;
                word_gap_ratios.push((gap / eff_fs).max(0.0));
            }
        }
        append_span_to_runs(&mut runs, span, item.underlined, prefix_space);
        prev_span = Some(span);
    }

    (runs, word_gap_ratios)
}

pub(super) fn cluster_spans_into_lines(spans: &[IndexedSpan<'_>]) -> Vec<TextLine> {
    let region_has_rtl = super::bidi_line::has_any_rtl(spans);
    let mut sorted = spans.to_vec();
    sorted.sort_by(|a, b| {
        a.span
            .baseline_y
            .total_cmp(&b.span.baseline_y)
            .then_with(|| a.span.x0.total_cmp(&b.span.x0))
    });

    let mut groups: Vec<Vec<IndexedSpan<'_>>> = Vec::new();
    let mut group_baselines: Vec<(f64, f64)> = Vec::new();

    for item in sorted {
        let mut target_idx: Option<usize> = None;
        for (idx, &(base_y, max_fs)) in group_baselines.iter().enumerate().rev() {
            let tol = BASELINE_CLUSTER_RATIO * max_fs.max(item.span.font_size_pt).max(4.0);
            if (item.span.baseline_y - base_y).abs() <= tol {
                target_idx = Some(idx);
                break;
            }
            if base_y < item.span.baseline_y - tol * 2.0 {
                break;
            }
        }
        if let Some(idx) = target_idx {
            groups[idx].push(item);
            let n = groups[idx].len() as f64;
            let (cur_y, cur_fs) = group_baselines[idx];
            group_baselines[idx] = (
                (cur_y * (n - 1.0) + item.span.baseline_y) / n,
                cur_fs.max(item.span.font_size_pt),
            );
        } else {
            group_baselines.push((item.span.baseline_y, item.span.font_size_pt));
            groups.push(vec![item]);
        }
    }

    let mut lines: Vec<TextLine> = groups
        .into_iter()
        .filter_map(|group| build_text_line(group, region_has_rtl))
        .collect();
    lines.sort_by(|a, b| {
        a.baseline_y
            .total_cmp(&b.baseline_y)
            .then_with(|| a.x0.total_cmp(&b.x0))
    });
    lines
}

pub(super) fn build_text_line(
    mut spans: Vec<IndexedSpan<'_>>,
    region_has_rtl: bool,
) -> Option<TextLine> {
    spans.sort_by(|a, b| {
        a.span
            .x0
            .total_cmp(&b.span.x0)
            .then_with(|| a.span.baseline_y.total_cmp(&b.span.baseline_y))
    });

    let is_rtl = super::bidi_line::is_rtl_line(&spans);
    let (runs, word_gap_ratios) = if is_rtl {
        super::bidi_line::build_rtl_runs_from_visual_spans(&spans)
    } else if super::bidi_line::has_any_rtl(&spans) {
        super::bidi_line::build_ltr_runs_with_rtl_islands(&spans)
    } else {
        build_runs_from_indexed_spans(&spans)
    };
    if runs.is_empty() {
        return None;
    }
    let ends_with_explicit_space = if is_rtl {
        spans.first().is_some_and(|s| s.span.preceded_by_space)
    } else {
        spans.last().is_some_and(|s| s.span.followed_by_space)
    } || runs
        .last()
        .is_some_and(|r| r.text.ends_with(char::is_whitespace));
    let rtl_alt = if region_has_rtl && !is_rtl {
        let (alt_runs, _) = super::bidi_line::build_rtl_runs_from_visual_spans(&spans);
        let alt_ends_space = spans.first().is_some_and(|s| s.span.preceded_by_space)
            || alt_runs
                .last()
                .is_some_and(|r| r.text.ends_with(char::is_whitespace));
        Some((alt_runs, alt_ends_space))
    } else {
        None
    };

    let x0 = spans
        .iter()
        .map(|s| s.span.x0)
        .fold(f64::INFINITY, f64::min);
    let y0 = spans
        .iter()
        .map(|s| s.span.y0)
        .fold(f64::INFINITY, f64::min);
    let x1 = spans
        .iter()
        .map(|s| s.span.x1)
        .fold(f64::NEG_INFINITY, f64::max);
    let y1 = spans
        .iter()
        .map(|s| s.span.y1)
        .fold(f64::NEG_INFINITY, f64::max);
    let baseline_y = spans.iter().map(|s| s.span.baseline_y).sum::<f64>() / spans.len() as f64;
    let first_word_width = compute_first_word_width(&spans);
    let (dominant_font_size, all_bold, char_count) = summarize_line_runs(&runs);
    let marker = analyze_list_marker(&spans, &runs, dominant_font_size);

    let skip_first = usize::from(marker.has_tab_gap);
    let max_word_gap_ratio = word_gap_ratios
        .iter()
        .skip(skip_first)
        .copied()
        .fold(0.0_f64, f64::max);

    Some(TextLine {
        x0,
        y0,
        x1,
        y1,
        baseline_y,
        dominant_font_size,
        first_word_width,
        all_bold,
        char_count,
        starts_with_list_marker: marker.starts_with_list_marker,
        list_marker_body_x0: marker.body_x0,
        list_marker_has_tab_gap: marker.has_tab_gap,
        marker_byte_len: marker.marker_byte_len,
        max_word_gap_ratio,
        ends_with_explicit_space,
        is_rtl,
        rtl_alt,
        runs,
    })
}

pub(crate) fn append_span_to_runs(
    runs: &mut Vec<DocRun>,
    span: &ExtractedGlyphSpan,
    underlined: bool,
    prefix_space: bool,
) {
    if let Some(last) = runs.last_mut() {
        if runs_style_match(last, span, underlined) {
            if prefix_space {
                last.text.push(' ');
            }
            last.text.push_str(&span.text);
            return;
        }
        if prefix_space {
            last.text.push(' ');
        }
    }
    runs.push(DocRun {
        text: span.text.clone(),
        font_family: span.font_family.clone(),
        font_size_pt: span.font_size_pt,
        bold: span.bold,
        italic: span.italic,
        underline: underlined,
        hidden: span.invisible,
        color: span.color,
    });
}

pub(super) fn runs_style_match(run: &DocRun, span: &ExtractedGlyphSpan, underlined: bool) -> bool {
    run.bold == span.bold
        && run.italic == span.italic
        && run.underline == underlined
        && run.hidden == span.invisible
        && run.color == span.color
        && run.font_family == span.font_family
        && (run.font_size_pt - span.font_size_pt).abs() <= 0.4
}

pub(super) fn summarize_line_runs(runs: &[DocRun]) -> (f64, bool, usize) {
    let mut size_weights: BTreeMap<u32, usize> = BTreeMap::new();
    let mut all_bold = true;
    let mut char_count = 0_usize;

    for run in runs {
        let non_ws = run.text.chars().filter(|c| !c.is_whitespace()).count();
        if non_ws == 0 {
            continue;
        }
        char_count = char_count.saturating_add(non_ws);
        if !run.bold {
            all_bold = false;
        }
        let hp = (run.font_size_pt * 2.0).round().clamp(2.0, 400.0) as u32;
        *size_weights.entry(hp).or_insert(0) += non_ws;
    }

    let dominant_hp = size_weights
        .into_iter()
        .max_by_key(|(_, weight)| *weight)
        .map_or(22, |(hp, _)| hp);
    (
        f64::from(dominant_hp) / 2.0,
        all_bold && char_count > 0,
        char_count,
    )
}

pub(crate) fn empty_doc_paragraph() -> DocParagraph {
    DocParagraph {
        heading_level: None,
        is_ocr_layer: false,
        runs: Vec::new(),
        align: None,
        indent_left_pt: 0.0,
        indent_hanging_pt: 0.0,
        indent_first_line_pt: 0.0,
        line_spacing_pt: None,
        space_before_pt: 0.0,
        space_after_pt: 0.0,
        top_border: None,
        bottom_border: None,
    }
}

pub(crate) fn reconstruct_cell_paragraphs(
    cell_x0: f64,
    cell_x1: f64,
    spans: &[&ExtractedGlyphSpan],
) -> Vec<DocParagraph> {
    let non_ws: Vec<&ExtractedGlyphSpan> = spans
        .iter()
        .copied()
        .filter(|s| s.text.chars().any(|c| !c.is_whitespace()))
        .collect();
    if non_ws.is_empty() {
        return vec![empty_doc_paragraph()];
    }
    let first_dir = non_ws[0].vertical_dir;
    let uniform_vertical = first_dir != 0 && non_ws.iter().all(|s| s.vertical_dir == first_dir);
    let projected: Vec<ExtractedGlyphSpan> = if uniform_vertical {
        let max_x = non_ws.iter().map(|s| s.x1).fold(0.0_f64, f64::max);
        let max_y = non_ws.iter().map(|s| s.y1).fold(0.0_f64, f64::max);
        non_ws
            .iter()
            .map(|s| super::page_blocks::project_vertical_span(s, first_dir, max_x, max_y))
            .collect()
    } else {
        Vec::new()
    };
    let indexed: Vec<IndexedSpan<'_>> = if uniform_vertical {
        projected
            .iter()
            .enumerate()
            .map(|(orig_idx, span)| IndexedSpan {
                orig_idx,
                span,
                underlined: false,
            })
            .collect()
    } else {
        non_ws
            .iter()
            .enumerate()
            .map(|(orig_idx, &span)| IndexedSpan {
                orig_idx,
                span,
                underlined: false,
            })
            .collect()
    };
    let lines = cluster_spans_into_lines(&indexed);
    if lines.is_empty() {
        return vec![empty_doc_paragraph()];
    }
    let (reg_x0, reg_x1) = if uniform_vertical {
        let x0 = lines.iter().map(|l| l.x0).fold(f64::INFINITY, f64::min);
        let x1 = lines.iter().map(|l| l.x1).fold(f64::NEG_INFINITY, f64::max);
        (x0, x1.max(x0 + 1.0))
    } else {
        (cell_x0, cell_x1)
    };
    let cell_w = (reg_x1 - reg_x0).max(1.0);
    let region = RegionLines {
        col_x0: reg_x0,
        col_x1: reg_x1,
        lines,
    };
    let pending = merge_region_lines_into_paragraphs(cell_w, &region, None, &[]);
    let mut out = Vec::with_capacity(pending.len());
    for p in pending {
        let align = if uniform_vertical {
            None
        } else {
            detect_cell_paragraph_align(cell_x0, cell_x1, p.x0, p.x1, p.line_count)
        };
        out.push(DocParagraph {
            heading_level: None,
            is_ocr_layer: !p.runs.is_empty() && p.runs.iter().all(|r| r.hidden),
            runs: p.runs,
            align,
            indent_left_pt: 0.0,
            indent_hanging_pt: 0.0,
            indent_first_line_pt: 0.0,
            line_spacing_pt: None,
            space_before_pt: 0.0,
            space_after_pt: 0.0,
            top_border: None,
            bottom_border: None,
        });
    }
    if out.is_empty() {
        out.push(empty_doc_paragraph());
    }
    out
}

pub(super) fn detect_cell_paragraph_align(
    cell_x0: f64,
    cell_x1: f64,
    para_x0: f64,
    para_x1: f64,
    line_count: usize,
) -> Option<&'static str> {
    if line_count == 0 || (cell_x1 - cell_x0) <= 24.0 {
        return None;
    }
    let left_pad = para_x0 - cell_x0;
    let right_pad = cell_x1 - para_x1;
    if left_pad > 6.0 && right_pad > 6.0 && (left_pad - right_pad).abs() <= 6.0 {
        Some("center")
    } else if line_count == 1 && left_pad > 12.0 && right_pad <= 8.0 && right_pad < left_pad * 0.4 {
        Some("right")
    } else {
        None
    }
}

struct ParagraphBreakCtx<'a> {
    col_bounds: (f64, f64),
    local_bounds: (f64, f64),
    typical_pitch: f64,
    image_boxes: &'a [(f64, f64, f64, f64)],
}

pub(super) fn merge_region_lines_into_paragraphs(
    page_width_pt: f64,
    region: &RegionLines,
    fallback_pitch: Option<f64>,
    image_boxes: &[(f64, f64, f64, f64)],
) -> Vec<PendingParagraph> {
    if region.lines.is_empty() {
        return Vec::new();
    }

    let typical_pitch = estimate_typical_line_pitch(&region.lines, fallback_pitch);
    let col_x0 = region.col_x0;
    let col_x1 = region.col_x1;
    let local_x0 = region
        .lines
        .iter()
        .map(|l| l.x0)
        .fold(f64::INFINITY, f64::min);
    let local_x1 = region
        .lines
        .iter()
        .map(|l| l.x1)
        .fold(f64::NEG_INFINITY, f64::max);
    let align_ctx = ParagraphAlignCtx {
        col_x0,
        col_x1,
        page_width_pt,
    };
    let break_ctx = ParagraphBreakCtx {
        col_bounds: (col_x0, col_x1),
        local_bounds: (local_x0, local_x1),
        typical_pitch,
        image_boxes,
    };

    let mut out = Vec::new();
    let mut cur_lines: Vec<&TextLine> = vec![&region.lines[0]];

    for pair in region.lines.windows(2) {
        let prev = &pair[0];
        let next = &pair[1];
        if should_break_paragraph(&cur_lines, next, &break_ctx) {
            let para_line_h = compute_own_line_pitch(&cur_lines)
                .unwrap_or(prev.dominant_font_size * DEFAULT_LINE_HEIGHT_FACTOR);
            let gap = (next.baseline_y - prev.baseline_y - para_line_h).max(0.0);
            out.push(finalize_paragraph(&align_ctx, &cur_lines, gap));
            cur_lines.clear();
        }
        cur_lines.push(next);
    }

    if !cur_lines.is_empty() {
        out.push(finalize_paragraph(&align_ctx, &cur_lines, 0.0));
    }

    out
}

pub(super) fn estimate_typical_line_pitch(lines: &[TextLine], fallback_pitch: Option<f64>) -> f64 {
    let mut pitches = Vec::new();
    for pair in lines.windows(2) {
        let prev = &pair[0];
        let next = &pair[1];
        if (prev.dominant_font_size - next.dominant_font_size).abs() <= 1.0 {
            let delta = next.baseline_y - prev.baseline_y;
            if delta > 0.5 * prev.dominant_font_size && delta < 2.2 * prev.dominant_font_size {
                pitches.push(delta);
            }
        }
    }
    if pitches.is_empty() {
        if let Some(fb) = fallback_pitch {
            return fb;
        }
        let base_fs = lines.first().map_or(11.0, |l| l.dominant_font_size);
        return base_fs * 1.3;
    }
    pitches.sort_by(f64::total_cmp);
    pitches[pitches.len() / 2]
}

fn compute_own_line_pitch(lines: &[&TextLine]) -> Option<f64> {
    if lines.len() < 2 {
        return None;
    }
    let dominant_fs = lines
        .iter()
        .map(|l| l.dominant_font_size)
        .fold(0.0_f64, f64::max)
        .max(1.0);
    let mut deltas = Vec::with_capacity(lines.len() - 1);
    for pair in lines.windows(2) {
        let d = pair[1].baseline_y - pair[0].baseline_y;
        if d > 0.8 * dominant_fs && d < 3.0 * dominant_fs {
            deltas.push(d);
        }
    }
    if deltas.is_empty() {
        return None;
    }
    deltas.sort_by(f64::total_cmp);
    Some(deltas[deltas.len() / 2])
}

fn is_line_centered(line: &TextLine, col_x0: f64, col_x1: f64) -> bool {
    let col_w = col_x1 - col_x0;
    if line.starts_with_list_marker || col_w <= 120.0 {
        return false;
    }
    let left_pad = line.x0 - col_x0;
    let right_pad = col_x1 - line.x1;
    let line_w = line.x1 - line.x0;
    left_pad > 16.0
        && right_pad > 16.0
        && line_w < col_w * 0.85
        && (left_pad - right_pad).abs() <= 12.0
}

fn should_break_center_change(
    prev: &TextLine,
    next: &TextLine,
    col_x0: f64,
    col_x1: f64,
    max_fs: f64,
) -> bool {
    if is_line_centered(prev, col_x0, col_x1) == is_line_centered(next, col_x0, col_x1) {
        return false;
    }
    let col_cx = 0.5 * (col_x0 + col_x1);
    let both_centered_axis = (0.5 * (prev.x0 + prev.x1) - col_cx).abs() <= 12.0
        && (0.5 * (next.x0 + next.x1) - col_cx).abs() <= 12.0;
    if both_centered_axis {
        let prev_slack = (prev.x0 - col_x0).max(0.0) + (col_x1 - prev.x1).max(0.0);
        return prev_slack > next.first_word_width + 2.0 * max_fs;
    }
    true
}

fn prev_ends_soft_continuation(prev: &TextLine) -> bool {
    prev.runs.last().is_some_and(|r| {
        (r.text.ends_with('\u{00AD}') || r.text.ends_with('\u{2013}'))
            && r.text
                .chars()
                .rev()
                .nth(1)
                .is_some_and(|ch| !ch.is_whitespace())
    })
}

fn has_intervening_image(
    prev: &TextLine,
    next: &TextLine,
    col_x0: f64,
    col_x1: f64,
    image_boxes: &[(f64, f64, f64, f64)],
) -> bool {
    image_boxes.iter().any(|&(ix0, iy0, ix1, iy1)| {
        ix1 > col_x0 && ix0 < col_x1 && iy0 >= prev.y1 - 2.0 && iy1 <= next.y0 + 2.0
    })
}

fn should_break_paragraph(
    cur_lines: &[&TextLine],
    next: &TextLine,
    ctx: &ParagraphBreakCtx<'_>,
) -> bool {
    let (col_x0, col_x1) = ctx.col_bounds;
    let (local_x0, local_x1) = ctx.local_bounds;
    let typical_pitch = ctx.typical_pitch;
    let Some(&prev) = cur_lines.last() else {
        return false;
    };
    if has_intervening_image(prev, next, col_x0, col_x1, ctx.image_boxes) {
        return true;
    }
    if next.starts_with_list_marker && !prev_ends_soft_continuation(prev) {
        return true;
    }
    if (prev.dominant_font_size - next.dominant_font_size).abs() > 1.2 {
        return true;
    }
    if prev.all_bold
        && !next.all_bold
        && prev.char_count <= 100
        && prev.dominant_font_size >= next.dominant_font_size + 0.5
    {
        return true;
    }

    let max_fs = prev
        .dominant_font_size
        .max(next.dominant_font_size)
        .max(1.0);
    let delta = next.baseline_y - prev.baseline_y;
    let boundary_guard = !prev.ends_with_explicit_space
        && is_no_space_boundary(&runs_tail_str(&prev.runs), runs_head_str(&next.runs));
    if delta > 2.0 * max_fs && boundary_guard {
        return true;
    }
    if delta < -0.5 * max_fs || delta > (typical_pitch * 1.35).max(max_fs * 1.65) {
        return true;
    }

    if should_break_center_change(prev, next, col_x0, col_x1, max_fs) {
        return true;
    }

    let rtl_flush_right = prev.is_rtl
        && (col_x1 - prev.x1).abs() <= 0.6 * max_fs
        && (col_x1 - next.x1).abs() <= 0.6 * max_fs;
    let is_hanging_cont = prev
        .list_marker_body_x0
        .is_some_and(|bx| (next.x0 - bx).abs() <= 0.6 * max_fs);
    if !is_hanging_cont && !rtl_flush_right {
        if (next.x0 - prev.x0) > 0.8 * max_fs
            && ((prev.x0 - col_x0).abs() <= 0.6 * max_fs || cur_lines.len() >= 2)
        {
            return true;
        }
        if (prev.x0 - next.x0) > 0.8 * max_fs
            && (cur_lines.len() >= 2
                || prev.starts_with_list_marker
                || (prev.x0 - next.x0) > MAX_PROSE_FIRST_LINE_PT)
        {
            return true;
        }
    }

    let local_w = (local_x1 - local_x0).max(1.0);
    if rtl_flush_right {
        let leading_gap = prev.x0 - local_x0;
        return !boundary_guard
            && local_w > 120.0
            && leading_gap > 0.25 * local_w
            && next.first_word_width > 0.0
            && leading_gap > next.first_word_width + 1.5 * max_fs;
    }
    let trailing_gap = local_x1 - prev.x1;
    !boundary_guard
        && local_w > 120.0
        && trailing_gap > 0.25 * local_w
        && next.first_word_width > 0.0
        && trailing_gap > next.first_word_width + 1.5 * max_fs
}

fn analyze_list_marker(
    spans: &[IndexedSpan<'_>],
    runs: &[DocRun],
    dominant_font_size: f64,
) -> MarkerInfo {
    let empty = MarkerInfo {
        starts_with_list_marker: false,
        body_x0: None,
        has_tab_gap: false,
        marker_byte_len: 0,
    };
    let Some(first_run) = runs.first() else {
        return empty;
    };
    let trimmed = first_run.text.trim_start();
    if trimmed.is_empty() {
        return empty;
    }

    let has_more_runs = runs.len() >= 2
        && runs[1..]
            .iter()
            .any(|r| r.text.chars().any(|c| !c.is_whitespace()));
    let (body_x0, has_tab_gap) = marker_body_geometry(spans, dominant_font_size);
    let Some(marker_len) = match_list_marker_prefix(trimmed, has_tab_gap, has_more_runs) else {
        return empty;
    };

    MarkerInfo {
        starts_with_list_marker: true,
        body_x0,
        has_tab_gap,
        marker_byte_len: marker_len,
    }
}

fn marker_body_geometry(spans: &[IndexedSpan<'_>], dominant_font_size: f64) -> (Option<f64>, bool) {
    if spans.len() < 2 {
        return (None, false);
    }
    let first = spans[0].span;
    let first_trim = first.text.trim();
    let max_fs = first.font_size_pt.max(dominant_font_size).max(1.0);

    // Marker might span 1 or 2 spans (e.g., `1` + `.` or `a` + `.` in separate fonts).
    let (marker_end_x1, body_idx) = if is_bare_marker_token(first_trim)
        && spans.len() >= 3
        && matches!(spans[1].span.text.trim(), "." | ")")
        && (spans[1].span.x0 - first.x1) <= 0.35 * max_fs
    {
        (spans[1].span.x1, 2)
    } else {
        (first.x1, 1)
    };

    let body = spans[body_idx].span;
    let gap = body.x0 - marker_end_x1;
    let eff_fs = first.font_size_pt.max(body.font_size_pt).max(1.0);
    let has_tab_gap = gap > LIST_TAB_GAP_RATIO * eff_fs;
    (Some(body.x0), has_tab_gap)
}

fn is_bare_marker_token(text: &str) -> bool {
    let digits = (1..=3).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit());
    let letter = text.len() == 1 && text.as_bytes()[0].is_ascii_alphabetic();
    digits || letter
}

fn match_list_marker_prefix(text: &str, has_tab_gap: bool, has_more_runs: bool) -> Option<usize> {
    for bullet in [
        "•", "-", "*", "\u{25AA}", "\u{25E6}", "\u{2023}", "\u{2043}",
    ] {
        if let Some(rest) = text.strip_prefix(bullet)
            && rest.starts_with(char::is_whitespace)
        {
            return Some(bullet.len());
        }
    }
    if let Some(len) = match_paren_marker(text, has_more_runs) {
        return Some(len);
    }
    if let Some(len) = match_decimal_or_alpha_marker(text, has_tab_gap, has_more_runs) {
        return Some(len);
    }
    None
}

fn match_paren_marker(text: &str, has_more_runs: bool) -> Option<usize> {
    let rest = text.strip_prefix('(')?;
    let (token, tail) = rest.split_once(')')?;
    let numeric = (1..=3).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_digit());
    let alpha = token.len() == 1 && token.as_bytes()[0].is_ascii_alphabetic();
    if (numeric || alpha)
        && ((tail.is_empty() && has_more_runs) || tail.starts_with(char::is_whitespace))
    {
        Some(1 + token.len() + 1)
    } else {
        None
    }
}

fn match_decimal_or_alpha_marker(
    text: &str,
    has_tab_gap: bool,
    has_more_runs: bool,
) -> Option<usize> {
    let token_end = text.find(['.', ')'])?;
    if token_end == 0 || token_end > 4 {
        return None;
    }
    let token = &text[..token_end];
    let after = &text[token_end + 1..];
    if !after.starts_with(char::is_whitespace) && !(after.is_empty() && has_more_runs) {
        return None;
    }

    let is_decimal = token.len() <= 3 && token.bytes().all(|b| b.is_ascii_digit());
    if is_decimal {
        return Some(token_end + 1);
    }

    let is_lower_single = token.len() == 1 && token.as_bytes()[0].is_ascii_lowercase();
    if is_lower_single {
        return Some(token_end + 1);
    }

    let is_upper_single = token.len() == 1 && token.as_bytes()[0].is_ascii_uppercase();
    let is_short_roman = matches!(
        token,
        "ii" | "iii" | "iv" | "v" | "vi" | "vii" | "viii" | "ix" | "x"
    );
    if has_tab_gap && (is_upper_single || is_short_roman) {
        return Some(token_end + 1);
    }

    None
}

pub(super) fn ends_without_join_space(text: &str) -> bool {
    if text.ends_with(char::is_whitespace) || text.ends_with(['(', '[', '‘', '“']) {
        return true;
    }
    (text.ends_with('-')
        || text.ends_with('\u{00AD}')
        || text.ends_with('/')
        || text.ends_with('\u{2013}')
        || text.ends_with('\u{2014}'))
        && text
            .chars()
            .rev()
            .nth(1)
            .is_some_and(|prev| !prev.is_whitespace())
}

fn is_cjk_no_space_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3000..=0x303F
            | 0x3040..=0x30FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF
    )
}

pub(super) fn is_no_space_line_join_pair(prev_text: &str, next_text: &str) -> bool {
    let (Some(prev_ch), Some(next_ch)) = (prev_text.chars().next_back(), next_text.chars().next())
    else {
        return false;
    };
    if is_cjk_no_space_char(prev_ch) && is_cjk_no_space_char(next_ch) {
        return true;
    }
    if prev_ch == '\u{2212}' && next_ch == '\u{2212}' {
        return true;
    }
    if matches!(prev_ch, '}' | ']' | ')') && matches!(next_ch, '{' | '[') {
        return true;
    }
    if matches!(prev_ch, ',' | '.' | ':' | '$' | '/') && next_ch == '\\' {
        return true;
    }
    if prev_ch == '\u{FFFD}' && next_ch == '\u{FFFD}' {
        return true;
    }
    if prev_ch == '?'
        && (next_ch.is_ascii_alphanumeric() || next_ch == '&')
        && prev_text
            .chars()
            .rev()
            .nth(1)
            .is_some_and(|c| c == '/' || c.is_ascii_alphanumeric())
        && next_text.contains('=')
    {
        return true;
    }
    if prev_ch == '\\' && next_ch == '\\' {
        return true;
    }
    prev_ch == '|'
        && next_ch.is_alphanumeric()
        && prev_text
            .chars()
            .rev()
            .nth(1)
            .is_some_and(|c| !c.is_whitespace())
}

pub(crate) fn is_no_space_boundary(prev_text: &str, next_text: &str) -> bool {
    if prev_text.is_empty()
        || next_text.is_empty()
        || prev_text.ends_with(char::is_whitespace)
        || next_text.starts_with(char::is_whitespace)
    {
        return false;
    }
    (ends_without_join_space(prev_text)
        && !(prev_text.ends_with('“') && next_text.starts_with('‘')))
        || next_text.starts_with([',', '.', ';', ':', ')', ']', '’', '”', '—'])
        || is_no_space_line_join_pair(prev_text, next_text)
}

fn runs_tail_str(runs: &[DocRun]) -> String {
    let mut chars: Vec<char> = Vec::with_capacity(2);
    for run in runs.iter().rev() {
        for ch in run.text.chars().rev() {
            chars.push(ch);
            if chars.len() == 2 {
                chars.reverse();
                return chars.into_iter().collect();
            }
        }
    }
    chars.reverse();
    chars.into_iter().collect()
}

fn runs_head_str(runs: &[DocRun]) -> &str {
    runs.iter()
        .find(|r| !r.text.is_empty())
        .map_or("", |r| r.text.as_str())
}

fn compute_first_word_width(spans: &[IndexedSpan<'_>]) -> f64 {
    let Some(first) = spans.first().map(|s| s.span) else {
        return 0.0;
    };
    let total_chars = first.text.chars().count();
    let lead_chars = first
        .text
        .chars()
        .take_while(|c| !c.is_whitespace())
        .count();
    if lead_chars < total_chars {
        let span_w = (first.x1 - first.x0).max(0.0);
        return if total_chars == 0 {
            0.0
        } else {
            span_w * (lead_chars as f64 / total_chars as f64)
        };
    }
    let start_x0 = first.x0;
    let mut end_x1 = first.x1;
    let mut prev = first;
    for item in &spans[1..] {
        let next = item.span;
        let eff_fs = prev.font_size_pt.max(next.font_size_pt).max(1.0);
        let gap = next.x0 - prev.x1;
        if prev.followed_by_space || next.preceded_by_space || gap > WORD_SPACE_GAP_RATIO * eff_fs {
            break;
        }
        let n_total = next.text.chars().count();
        let n_lead = next.text.chars().take_while(|c| !c.is_whitespace()).count();
        if n_lead < n_total {
            if n_total > 0 {
                end_x1 = end_x1
                    .max(next.x0 + (next.x1 - next.x0).max(0.0) * (n_lead as f64 / n_total as f64));
            }
            break;
        }
        end_x1 = end_x1.max(next.x1);
        prev = next;
    }
    (end_x1 - start_x0).max(0.0)
}

pub(super) fn finalize_paragraph<'a>(
    ctx: &ParagraphAlignCtx,
    lines: &[&'a TextLine],
    space_after_pt: f64,
) -> PendingParagraph {
    let mut para_rtl = 0_usize;
    let mut para_ltr = 0_usize;
    for line in lines {
        let (r, l) = super::bidi_line::count_strong_dirs(&line.runs);
        para_rtl += r;
        para_ltr += l;
    }
    let use_rtl_for_lines = lines.len() >= 2 && para_rtl > 0 && para_rtl > para_ltr;
    let line_runs_and_space = |line: &'a TextLine| -> (&'a [DocRun], bool) {
        if use_rtl_for_lines && let Some((alt_runs, alt_space)) = line.rtl_alt.as_ref() {
            (alt_runs.as_slice(), *alt_space)
        } else {
            (line.runs.as_slice(), line.ends_with_explicit_space)
        }
    };

    let mut runs: Vec<DocRun> = Vec::new();
    let mut text_preview = String::new();

    for (line_idx, line) in lines.iter().enumerate() {
        let (cur_runs, _) = line_runs_and_space(line);
        if line_idx > 0 {
            let (_, prev_ends_space) = line_runs_and_space(lines[line_idx - 1]);
            let last_already_ws = runs
                .last()
                .is_some_and(|r| r.text.ends_with(char::is_whitespace));
            let needs_space = if last_already_ws {
                false
            } else if prev_ends_space {
                true
            } else {
                let next_text = runs_head_str(cur_runs);
                !is_no_space_boundary(text_preview.as_str(), next_text)
            };
            if needs_space && let Some(last) = runs.last_mut() {
                last.text.push(' ');
                text_preview.push(' ');
            }
        }
        for run in cur_runs {
            text_preview.push_str(&run.text);
            if let Some(last) = runs.last_mut()
                && last.bold == run.bold
                && last.italic == run.italic
                && last.underline == run.underline
                && last.hidden == run.hidden
                && last.color == run.color
                && last.font_family == run.font_family
                && (last.font_size_pt - run.font_size_pt).abs() <= 0.4
            {
                last.text.push_str(&run.text);
            } else {
                runs.push(run.clone());
            }
        }
    }

    let (dominant_font_size, all_bold, char_count) = summarize_line_runs(&runs);
    let x0 = lines.iter().map(|l| l.x0).fold(f64::INFINITY, f64::min);
    let y0 = lines.iter().map(|l| l.y0).fold(f64::INFINITY, f64::min);
    let x1 = lines.iter().map(|l| l.x1).fold(f64::NEG_INFINITY, f64::max);
    let y1 = lines.iter().map(|l| l.y1).fold(f64::NEG_INFINITY, f64::max);
    let first_line_x1 = lines.first().map_or(x1, |l| l.x1);
    let first_baseline_y = lines.first().map_or(y0, |l| l.baseline_y);
    let last_baseline_y = lines.last().map_or(y1, |l| l.baseline_y);
    let line_spacing_pt = compute_own_line_pitch(lines);

    let align = detect_paragraph_align(ctx, lines);
    let indent = compute_paragraph_indent(ctx.col_x0, ctx.col_x1, lines, align);
    if indent.hanging_pt > 1.0 && lines[0].list_marker_has_tab_gap && lines[0].marker_byte_len > 0 {
        replace_marker_space_with_tab(&mut runs, lines[0].marker_byte_len);
    }

    PendingParagraph {
        y0,
        x0,
        x1,
        first_line_x1,
        first_baseline_y,
        last_baseline_y,
        line_count: lines.len(),
        dominant_font_size,
        char_count,
        all_bold,
        text_preview,
        runs,
        align,
        indent_left_pt: indent.left_pt,
        indent_hanging_pt: indent.hanging_pt,
        indent_first_line_pt: indent.first_line_pt,
        line_spacing_pt,
        space_before_pt: 0.0,
        space_after_pt: space_after_pt.clamp(0.0, 24.0),
        top_border: None,
        bottom_border: None,
        page_col_x1: ctx.col_x1,
    }
}

fn detect_paragraph_align(ctx: &ParagraphAlignCtx, lines: &[&TextLine]) -> Option<&'static str> {
    if lines.is_empty() {
        return None;
    }
    let col_w = ctx.col_x1 - ctx.col_x0;
    if col_w <= 120.0 || lines[0].starts_with_list_marker {
        return check_justified(ctx.col_x1, col_w, lines);
    }

    let all_centered_col = lines
        .iter()
        .all(|l| is_line_centered(l, ctx.col_x0, ctx.col_x1));
    let all_centered_page = lines.len() == 1
        && ctx.page_width_pt > 200.0
        && lines[0].x0 > 96.0
        && (ctx.page_width_pt - lines[0].x1) > 96.0
        && (0.5 * (lines[0].x0 + lines[0].x1) - 0.5 * ctx.page_width_pt).abs() <= 10.0;
    if all_centered_col || all_centered_page {
        return Some("center");
    }

    let all_right = lines.iter().all(|l| {
        l.x0 > ctx.col_x0 + 24.0
            && (ctx.col_x1 - l.x1).abs() <= 4.0
            && (lines.len() > 1 || (l.x1 - l.x0) < col_w * 0.70)
    });
    if all_right {
        return Some("right");
    }

    check_justified(ctx.col_x1, col_w, lines)
}

fn check_justified(col_x1: f64, col_w: f64, lines: &[&TextLine]) -> Option<&'static str> {
    if lines.len() < 2 || col_w <= 120.0 {
        return None;
    }
    let non_final = &lines[..lines.len() - 1];
    let flush_right = non_final.iter().all(|l| (col_x1 - l.x1).abs() <= 4.5);
    if !flush_right {
        return None;
    }
    if lines.len() >= 3
        || lines[0].max_word_gap_ratio > JUSTIFIED_WORD_GAP_RATIO
        || ((col_x1 - lines[0].x1).abs() <= 2.5 && lines[1].first_word_width >= 18.0)
    {
        Some("both")
    } else {
        None
    }
}

fn compute_paragraph_indent(
    col_x0: f64,
    col_x1: f64,
    lines: &[&TextLine],
    align: Option<&'static str>,
) -> IndentSpec {
    let zero = IndentSpec {
        left_pt: 0.0,
        hanging_pt: 0.0,
        first_line_pt: 0.0,
    };
    if matches!(align, Some("center" | "right")) || lines.is_empty() {
        return zero;
    }

    let col_w = (col_x1 - col_x0).max(1.0);
    let max_left = (col_w * 0.25).min(MAX_PROSE_LEFT_INDENT_PT);
    let first_x = lines[0].x0;
    if lines.len() >= 2 {
        let cont_x = lines[1..]
            .iter()
            .map(|l| l.x0)
            .fold(f64::INFINITY, f64::min);
        if cont_x > first_x + 4.0 {
            let raw_left = (cont_x - col_x0).max(0.0);
            let raw_hang = (cont_x - first_x).min(raw_left).max(0.0);
            if raw_hang <= MAX_PROSE_HANGING_PT
                && (lines[0].starts_with_list_marker || raw_left <= max_left)
            {
                let left_pt = raw_left.min(max_left);
                return IndentSpec {
                    left_pt,
                    hanging_pt: raw_hang.min(left_pt),
                    first_line_pt: 0.0,
                };
            }
            return zero;
        }
        if first_x > cont_x + 4.0 {
            let raw_left = (cont_x - col_x0).max(0.0);
            let raw_fl = (first_x - cont_x).max(0.0);
            if raw_fl <= MAX_PROSE_FIRST_LINE_PT && raw_left <= max_left {
                let left_pt = if raw_left < 3.0 { 0.0 } else { raw_left };
                return IndentSpec {
                    left_pt,
                    hanging_pt: 0.0,
                    first_line_pt: raw_fl,
                };
            }
            return zero;
        }
    } else if lines[0].list_marker_has_tab_gap
        && let Some(body_x) = lines[0].list_marker_body_x0
        && body_x > first_x + 4.0
    {
        let raw_left = (body_x - col_x0).max(0.0);
        let raw_hang = (body_x - first_x).min(raw_left).max(0.0);
        if raw_hang <= MAX_PROSE_HANGING_PT
            && (lines[0].starts_with_list_marker || raw_left <= max_left)
        {
            let left_pt = raw_left.min(max_left);
            return IndentSpec {
                left_pt,
                hanging_pt: raw_hang.min(left_pt),
                first_line_pt: 0.0,
            };
        }
        return zero;
    }

    let raw_left = (first_x - col_x0).max(0.0);
    IndentSpec {
        left_pt: if raw_left < 3.0 || raw_left > max_left {
            0.0
        } else {
            raw_left
        },
        hanging_pt: 0.0,
        first_line_pt: 0.0,
    }
}

fn replace_marker_space_with_tab(runs: &mut [DocRun], marker_byte_len: usize) {
    let Some(first) = runs.first_mut() else {
        return;
    };
    let leading_ws = first.text.len() - first.text.trim_start().len();
    let sep_pos = leading_ws.saturating_add(marker_byte_len);
    if sep_pos < first.text.len() && first.text.as_bytes()[sep_pos] == b' ' {
        first.text.replace_range(sep_pos..sep_pos + 1, "\t");
    } else if first.text.ends_with(' ') && first.text.trim_end().len() == sep_pos {
        let len = first.text.len();
        first.text.replace_range(len - 1..len, "\t");
    } else if sep_pos == first.text.len() && runs.len() >= 2 && runs[1].text.starts_with(' ') {
        runs[1].text.replace_range(0..1, "\t");
    }
}

pub(super) fn is_heading_candidate(para: &PendingParagraph, body_font_size: f64) -> bool {
    if para.char_count == 0
        || para.char_count > MAX_HEADING_CHARS
        || para.line_count > MAX_HEADING_LINES
    {
        return false;
    }
    let larger = para.dominant_font_size >= body_font_size + 0.9;
    let bold_larger = para.all_bold && para.dominant_font_size >= body_font_size * 1.08;
    if !larger && !bold_larger {
        return false;
    }
    let trimmed = para.text_preview.trim();
    !(para.char_count > 120 && trimmed.ends_with('.'))
}

pub(super) fn collect_heading_tiers(
    positioned: &[PositionedBlock],
    body_font_size: f64,
) -> Vec<u32> {
    let mut tier_buckets = Vec::new();
    for item in positioned {
        if let PendingBlockKind::Paragraph(para) = &item.block
            && is_heading_candidate(para, body_font_size)
        {
            let hp = (para.dominant_font_size * 2.0).round() as u32;
            if !tier_buckets.contains(&hp) {
                tier_buckets.push(hp);
            }
        }
    }
    tier_buckets.sort_by(|a, b| b.cmp(a));
    tier_buckets
}

pub(super) fn classify_heading(
    para: &PendingParagraph,
    body_font_size: f64,
    heading_tiers: &[u32],
) -> Option<u8> {
    if !is_heading_candidate(para, body_font_size) {
        return None;
    }
    let hp = (para.dominant_font_size * 2.0).round() as u32;
    let rank = heading_tiers
        .iter()
        .position(|&tier| tier == hp)
        .unwrap_or(0);
    let ratio = para.dominant_font_size / body_font_size.max(1.0);
    let min_level = if ratio >= 1.40 {
        1
    } else if ratio >= 1.15 {
        2
    } else if ratio >= 1.08 {
        3
    } else {
        4
    };
    let level = (rank + 1).max(min_level).clamp(1, 6);
    u8::try_from(level).ok()
}
