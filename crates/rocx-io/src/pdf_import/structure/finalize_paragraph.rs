use super::{
    BASELINE_CLUSTER_RATIO, BTreeMap, BaselineLine, DocParagraph, DocRun, ExtractedGlyphSpan,
    IndexedSpan, LineChunk, MAX_HEADING_CHARS, MAX_HEADING_LINES, PendingBlockKind,
    PendingParagraph, PositionedBlock, RegionLines, TextLine, WORD_SPACE_GAP_RATIO,
};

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
    let raw: Vec<&ExtractedGlyphSpan> = spans.iter().map(|s| s.span).collect();
    let runs = build_runs_from_sorted_spans(&raw);
    if runs.is_empty() {
        return None;
    }
    let x0 = raw.iter().map(|s| s.x0).fold(f64::INFINITY, f64::min);
    let y0 = raw.iter().map(|s| s.y0).fold(f64::INFINITY, f64::min);
    let x1 = raw.iter().map(|s| s.x1).fold(f64::NEG_INFINITY, f64::max);
    let y1 = raw.iter().map(|s| s.y1).fold(f64::NEG_INFINITY, f64::max);
    let baseline_y = raw.iter().map(|s| s.baseline_y).sum::<f64>() / raw.len() as f64;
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

pub(super) fn build_runs_from_sorted_spans(spans: &[&ExtractedGlyphSpan]) -> Vec<DocRun> {
    let mut runs: Vec<DocRun> = Vec::new();
    let mut prev_span: Option<&ExtractedGlyphSpan> = None;

    for &span in spans {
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
                    || (span.preceded_by_space && gap > -0.15 * min_fs))
            {
                prefix_space = true;
            }
        }
        append_span_to_runs(&mut runs, span, prefix_space);
        prev_span = Some(span);
    }

    runs
}

pub(super) fn cluster_spans_into_lines(spans: &[&ExtractedGlyphSpan]) -> Vec<TextLine> {
    let mut sorted = spans.to_vec();
    sorted.sort_by(|a, b| {
        a.baseline_y
            .total_cmp(&b.baseline_y)
            .then_with(|| a.x0.total_cmp(&b.x0))
    });

    let mut groups: Vec<Vec<&ExtractedGlyphSpan>> = Vec::new();
    let mut group_baselines: Vec<(f64, f64)> = Vec::new();

    for span in sorted {
        let mut target_idx: Option<usize> = None;
        for (idx, &(base_y, max_fs)) in group_baselines.iter().enumerate().rev() {
            let tol = BASELINE_CLUSTER_RATIO * max_fs.max(span.font_size_pt).max(4.0);
            if (span.baseline_y - base_y).abs() <= tol {
                target_idx = Some(idx);
                break;
            }
            if base_y < span.baseline_y - tol * 2.0 {
                break;
            }
        }
        if let Some(idx) = target_idx {
            groups[idx].push(span);
            let n = groups[idx].len() as f64;
            let (cur_y, cur_fs) = group_baselines[idx];
            group_baselines[idx] = (
                (cur_y * (n - 1.0) + span.baseline_y) / n,
                cur_fs.max(span.font_size_pt),
            );
        } else {
            group_baselines.push((span.baseline_y, span.font_size_pt));
            groups.push(vec![span]);
        }
    }

    let mut lines: Vec<TextLine> = groups
        .into_iter()
        .filter_map(|group| build_text_line(group))
        .collect();
    lines.sort_by(|a, b| {
        a.baseline_y
            .total_cmp(&b.baseline_y)
            .then_with(|| a.x0.total_cmp(&b.x0))
    });
    lines
}

pub(super) fn build_text_line(mut spans: Vec<&ExtractedGlyphSpan>) -> Option<TextLine> {
    spans.sort_by(|a, b| {
        a.x0.total_cmp(&b.x0)
            .then_with(|| a.baseline_y.total_cmp(&b.baseline_y))
    });

    let runs = build_runs_from_sorted_spans(&spans);
    if runs.is_empty() {
        return None;
    }

    let x0 = spans.iter().map(|s| s.x0).fold(f64::INFINITY, f64::min);
    let y0 = spans.iter().map(|s| s.y0).fold(f64::INFINITY, f64::min);
    let x1 = spans.iter().map(|s| s.x1).fold(f64::NEG_INFINITY, f64::max);
    let y1 = spans.iter().map(|s| s.y1).fold(f64::NEG_INFINITY, f64::max);
    let baseline_y = spans.iter().map(|s| s.baseline_y).sum::<f64>() / spans.len() as f64;
    let first_word_width = (spans[0].x1 - spans[0].x0).max(0.0);
    let (dominant_font_size, all_bold, char_count) = summarize_line_runs(&runs);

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
        runs,
    })
}

pub(super) fn append_span_to_runs(
    runs: &mut Vec<DocRun>,
    span: &ExtractedGlyphSpan,
    prefix_space: bool,
) {
    if let Some(last) = runs.last_mut() {
        if runs_style_match(last, span) {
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
        color: span.color,
    });
}

pub(super) fn runs_style_match(run: &DocRun, span: &ExtractedGlyphSpan) -> bool {
    run.bold == span.bold
        && run.italic == span.italic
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
        runs: Vec::new(),
        align: None,
        indent_left_pt: 0.0,
        space_after_pt: 0.0,
    }
}

pub(crate) fn reconstruct_cell_paragraphs(
    cell_x0: f64,
    cell_x1: f64,
    spans: &[&ExtractedGlyphSpan],
) -> Vec<DocParagraph> {
    let refs: Vec<&ExtractedGlyphSpan> = spans
        .iter()
        .copied()
        .filter(|s| s.text.chars().any(|c| !c.is_whitespace()))
        .collect();
    if refs.is_empty() {
        return vec![empty_doc_paragraph()];
    }
    let lines = cluster_spans_into_lines(&refs);
    if lines.is_empty() {
        return vec![empty_doc_paragraph()];
    }
    let x0 = lines.iter().map(|l| l.x0).fold(f64::INFINITY, f64::min);
    let x1 = lines.iter().map(|l| l.x1).fold(f64::NEG_INFINITY, f64::max);
    let cell_w = (cell_x1 - cell_x0).max(1.0);
    let region = RegionLines { x0, x1, lines };
    let pending = merge_region_lines_into_paragraphs(cell_w, &region);
    let mut out = Vec::with_capacity(pending.len());
    for p in pending {
        let align = detect_cell_paragraph_align(cell_x0, cell_x1, p.x0, p.x1, p.line_count);
        out.push(DocParagraph {
            heading_level: None,
            runs: p.runs,
            align,
            indent_left_pt: 0.0,
            space_after_pt: 0.0,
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
    if line_count != 1 || (cell_x1 - cell_x0) <= 24.0 {
        return None;
    }
    let left_pad = para_x0 - cell_x0;
    let right_pad = cell_x1 - para_x1;
    if left_pad > 6.0 && right_pad > 6.0 && (left_pad - right_pad).abs() <= 4.5 {
        Some("center")
    } else if left_pad > 12.0 && right_pad <= 8.0 && right_pad < left_pad * 0.4 {
        Some("right")
    } else {
        None
    }
}

pub(super) fn merge_region_lines_into_paragraphs(
    page_width_pt: f64,
    region: &RegionLines,
) -> Vec<PendingParagraph> {
    if region.lines.is_empty() {
        return Vec::new();
    }

    let typical_pitch = estimate_typical_line_pitch(&region.lines);
    let col_x0 = region.x0;
    let col_x1 = region.x1;

    let mut out = Vec::new();
    let mut cur_lines: Vec<&TextLine> = vec![&region.lines[0]];

    for pair in region.lines.windows(2) {
        let prev = &pair[0];
        let next = &pair[1];
        if should_break_paragraph(prev, next, col_x0, col_x1, typical_pitch) {
            let gap = (next.baseline_y - prev.baseline_y - prev.dominant_font_size).max(0.0);
            out.push(finalize_paragraph(page_width_pt, &cur_lines, gap));
            cur_lines.clear();
        }
        cur_lines.push(next);
    }

    if !cur_lines.is_empty() {
        out.push(finalize_paragraph(page_width_pt, &cur_lines, 6.0));
    }

    out
}

pub(super) fn estimate_typical_line_pitch(lines: &[TextLine]) -> f64 {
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
        let base_fs = lines.first().map_or(11.0, |l| l.dominant_font_size);
        return base_fs * 1.3;
    }
    pitches.sort_by(f64::total_cmp);
    pitches[pitches.len() / 2]
}

pub(super) fn should_break_paragraph(
    prev: &TextLine,
    next: &TextLine,
    col_x0: f64,
    col_x1: f64,
    typical_pitch: f64,
) -> bool {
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
    if delta > 2.0 * max_fs && prev.runs.last().is_some_and(|r| r.text.ends_with('-')) {
        return true;
    }
    if delta < -0.5 * max_fs || delta > (typical_pitch * 1.35).max(max_fs * 1.65) {
        return true;
    }

    if (next.x0 - prev.x0) > 0.8 * max_fs && (prev.x0 - col_x0).abs() <= 0.6 * max_fs {
        return true;
    }

    let col_w = (col_x1 - col_x0).max(1.0);
    let trailing_gap = col_x1 - prev.x1;
    if col_w > 120.0
        && trailing_gap > 0.25 * col_w
        && next.first_word_width > 0.0
        && trailing_gap > next.first_word_width + 1.5 * max_fs
    {
        return true;
    }

    starts_with_list_marker(next)
}

pub(super) fn starts_with_list_marker(line: &TextLine) -> bool {
    let text = line.runs.first().map_or("", |r| r.text.trim_start());
    let numbered = text.strip_prefix('(')
        .and_then(|rest| rest.split_once(')'))
        .is_some_and(|(number, tail)| {
            let numeric = (1..=3).contains(&number.len())
                && number.bytes().all(|b| b.is_ascii_digit());
            let alphabetic = number.len() == 1 && number.as_bytes()[0].is_ascii_alphabetic();
            (numeric || alphabetic)
                && (tail.is_empty() || tail.starts_with(char::is_whitespace))
        });
    numbered || text.starts_with("• ")
        || text.starts_with("- ")
        || text.starts_with("* ")
        || text.starts_with("\u{25AA} ")
        || text.starts_with("\u{25E6} ")
}

pub(super) fn ends_without_join_space(text: &str) -> bool {
    if text.ends_with(char::is_whitespace) || text.ends_with(['(', '[', '‘', '“', '—']) {
        return true;
    }
    // Line breaks after hyphenated words or `/` in URLs/compounds (`and/or`) omit the join space,
    // while standalone spaced punctuation (`foo -`, `foo /`) keeps the space.
    (text.ends_with('-') || text.ends_with('\u{00AD}') || text.ends_with('/'))
        && text
            .chars()
            .rev()
            .nth(1)
            .is_some_and(|prev| !prev.is_whitespace())
}

pub(super) fn finalize_paragraph(
    page_width_pt: f64,
    lines: &[&TextLine],
    space_after_pt: f64,
) -> PendingParagraph {
    let mut runs: Vec<DocRun> = Vec::new();
    let mut text_preview = String::new();

    for (line_idx, line) in lines.iter().enumerate() {
        if line_idx > 0 {
            let needs_space = runs
                .last()
                .is_some_and(|r| !ends_without_join_space(&r.text)
                    || (r.text.ends_with('“') && line.runs.first().is_some_and(|next| next.text.starts_with('‘'))))
                && !line.runs.first().is_some_and(|r| r.text.starts_with([',', '.', ';', ':', ')', ']', '’', '”', '—']));
            if needs_space && let Some(last) = runs.last_mut() {
                last.text.push(' ');
                text_preview.push(' ');
            }
        }
        for run in &line.runs {
            text_preview.push_str(&run.text);
            if let Some(last) = runs.last_mut()
                && last.bold == run.bold
                && last.italic == run.italic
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

    let align = if lines.len() == 1 && page_width_pt > 200.0 {
        let mid_para = 0.5 * (x0 + x1);
        let mid_page = 0.5 * page_width_pt;
        if x0 > 96.0 && (page_width_pt - x1) > 96.0 && (mid_para - mid_page).abs() <= 10.0 {
            Some("center")
        } else {
            None
        }
    } else {
        None
    };

    PendingParagraph {
        y0,
        x0,
        x1,
        line_count: lines.len(),
        dominant_font_size,
        char_count,
        all_bold,
        text_preview,
        runs,
        align,
        space_after_pt: space_after_pt.clamp(0.0, 24.0),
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
