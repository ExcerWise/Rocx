//! Visual-to-logical reordering for right-to-left (Arabic, Persian, Hebrew) PDF lines.

use unicode_bidi::{BidiClass, bidi_class};

use super::{DocRun, ExtractedGlyphSpan, IndexedSpan, WORD_SPACE_GAP_RATIO};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnitDir {
    Rtl,
    Ltr,
    Number,
    Neutral,
}

struct VisualUnit<'a> {
    text: String,
    dir: UnitDir,
    span: &'a ExtractedGlyphSpan,
    underlined: bool,
    space_after_visual: bool,
}

struct Cluster {
    text: String,
    base: char,
}

pub(super) fn is_rtl_strong(ch: char) -> bool {
    matches!(bidi_class(ch), BidiClass::R | BidiClass::AL)
}

pub(super) fn is_ltr_strong(ch: char) -> bool {
    matches!(bidi_class(ch), BidiClass::L)
}

fn is_digit(ch: char) -> bool {
    matches!(bidi_class(ch), BidiClass::EN | BidiClass::AN)
}

fn is_ascii_en_only(text: &str) -> bool {
    let mut has_en = false;
    for ch in text.chars() {
        match bidi_class(ch) {
            BidiClass::EN => has_en = true,
            BidiClass::AN => return false,
            _ => {}
        }
    }
    has_en
}

fn is_common_numeric_separator(ch: char) -> bool {
    matches!(ch, '/' | '.' | ':' | ',')
}

fn mirror_bracket(ch: char) -> char {
    match ch {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '«' => '»',
        '»' => '«',
        '\u{FD3E}' => '\u{FD3F}',
        '\u{FD3F}' => '\u{FD3E}',
        other => other,
    }
}

fn is_rtl_actual_text_paren_line(spans: &[IndexedSpan<'_>]) -> bool {
    let mut iter = spans
        .iter()
        .filter(|item| !item.span.text.trim().is_empty());
    let Some(first) = iter.next() else {
        return false;
    };
    let Some(last) = iter.next_back() else {
        return false;
    };
    first.span.from_actual_text
        && last.span.from_actual_text
        && first.span.text.trim() == ")"
        && last.span.text.trim() == "("
}

pub(super) fn has_any_rtl(spans: &[IndexedSpan<'_>]) -> bool {
    spans
        .iter()
        .any(|item| item.span.text.chars().any(is_rtl_strong))
}

pub(super) fn is_rtl_line(spans: &[IndexedSpan<'_>]) -> bool {
    let mut rtl = 0_usize;
    let mut ltr = 0_usize;
    for item in spans {
        for ch in item.span.text.chars() {
            if is_rtl_strong(ch) {
                rtl += 1;
            } else if is_ltr_strong(ch) {
                ltr += 1;
            }
        }
    }
    if rtl > 0 {
        return rtl > ltr;
    }
    ltr == 0 && is_rtl_actual_text_paren_line(spans)
}

pub(super) fn count_strong_dirs(runs: &[DocRun]) -> (usize, usize) {
    let mut rtl = 0_usize;
    let mut ltr = 0_usize;
    for run in runs {
        for ch in run.text.chars() {
            if is_rtl_strong(ch) {
                rtl += 1;
            } else if is_ltr_strong(ch) {
                ltr += 1;
            }
        }
    }
    (rtl, ltr)
}

pub(crate) fn is_rtl_runs(runs: &[DocRun]) -> bool {
    let (rtl, ltr) = count_strong_dirs(runs);
    rtl > 0 && rtl > ltr
}

fn span_al_context_right(spans: &[IndexedSpan<'_>], span_idx: usize) -> bool {
    for item in &spans[span_idx + 1..] {
        if item.span.from_actual_text {
            for ch in item.span.text.chars().rev() {
                match bidi_class(ch) {
                    BidiClass::AL => return true,
                    BidiClass::R | BidiClass::L => return false,
                    _ => {}
                }
            }
        } else {
            for ch in item.span.text.chars() {
                match bidi_class(ch) {
                    BidiClass::AL => return true,
                    BidiClass::R | BidiClass::L => return false,
                    _ => {}
                }
            }
        }
    }
    false
}

fn preceding_strong_is_al_units(units: &[VisualUnit<'_>], idx: usize) -> bool {
    for unit in &units[idx + 1..] {
        match unit.dir {
            UnitDir::Rtl => {
                return unit.text.chars().any(|c| bidi_class(c) == BidiClass::AL);
            }
            UnitDir::Ltr => return false,
            UnitDir::Number | UnitDir::Neutral => {}
        }
    }
    false
}

pub(super) fn build_rtl_runs_from_visual_spans(
    spans: &[IndexedSpan<'_>],
) -> (Vec<DocRun>, Vec<f64>) {
    if spans.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let (space_after, word_gap_ratios) = compute_visual_spaces(spans);
    let mut units: Vec<VisualUnit<'_>> = Vec::with_capacity(spans.len());
    for (idx, item) in spans.iter().enumerate() {
        let al_right = span_al_context_right(spans, idx);
        push_span_units(item, space_after[idx], al_right, &mut units);
    }
    promote_cross_unit_numeric_separators(&mut units);
    let runs = reorder_units_to_logical_runs(&units);
    (runs, word_gap_ratios)
}

/// Reorders embedded RTL islands inside an otherwise LTR visual line into logical order
/// while leaving surrounding LTR text in left-to-right order.
pub(super) fn build_ltr_runs_with_rtl_islands(
    spans: &[IndexedSpan<'_>],
) -> (Vec<DocRun>, Vec<f64>) {
    if spans.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let (space_after, word_gap_ratios) = compute_visual_spaces(spans);
    let mut units: Vec<VisualUnit<'_>> = Vec::with_capacity(spans.len());
    for (idx, item) in spans.iter().enumerate() {
        let al_right = span_al_context_right(spans, idx);
        push_span_units(item, space_after[idx], al_right, &mut units);
    }
    promote_cross_unit_numeric_separators(&mut units);
    let in_rtl = resolve_rtl_island_mask(&units);
    let runs = emit_ltr_line_with_rtl_islands(&units, &in_rtl);
    (runs, word_gap_ratios)
}

fn resolve_rtl_island_mask(units: &[VisualUnit<'_>]) -> Vec<bool> {
    let mut mask: Vec<bool> = units.iter().map(|u| u.dir == UnitDir::Rtl).collect();
    let mut start = 0usize;
    while start < units.len() {
        if units[start].dir == UnitDir::Ltr {
            start += 1;
            continue;
        }
        let mut end = start + 1;
        while end < units.len() && units[end].dir != UnitDir::Ltr {
            end += 1;
        }
        if let (Some(first_rtl), Some(last_rtl)) = (
            (start..end).find(|&i| units[i].dir == UnitDir::Rtl),
            (start..end).rfind(|&i| units[i].dir == UnitDir::Rtl),
        ) {
            for slot in &mut mask[first_rtl..=last_rtl] {
                *slot = true;
            }
        }
        start = end;
    }
    mask
}

fn emit_ltr_line_with_rtl_islands(units: &[VisualUnit<'_>], in_rtl: &[bool]) -> Vec<DocRun> {
    let mut runs: Vec<DocRun> = Vec::new();
    let mut pending_space = false;
    let mut idx = 0usize;

    while idx < units.len() {
        if !in_rtl[idx] {
            let unit = &units[idx];
            append_unit_to_runs(&mut runs, unit, &unit.text, pending_space);
            pending_space = unit.space_after_visual;
            idx += 1;
            continue;
        }

        let island_start = idx;
        while idx < units.len() && in_rtl[idx] {
            idx += 1;
        }
        let island_end = idx; // exclusive
        let mut inner_pending = pending_space;
        let mut cursor = island_end;
        while cursor > island_start {
            let end_incl = cursor - 1;
            let mut seg_start = end_incl;
            if units[end_incl].dir == UnitDir::Number {
                while seg_start > island_start
                    && units[seg_start - 1].dir == UnitDir::Number
                    && !units[seg_start - 1].space_after_visual
                {
                    seg_start -= 1;
                }
            }
            for offset in 0..=(end_incl - seg_start) {
                let u_idx = seg_start + offset;
                let unit = &units[u_idx];
                let prefix_space = if offset == 0 {
                    inner_pending
                } else {
                    units[u_idx - 1].space_after_visual
                };
                let text = if unit.dir == UnitDir::Neutral
                    && !unit.span.from_actual_text
                    && let Some(ch) = single_char(&unit.text)
                    && mirror_bracket(ch) != ch
                {
                    mirror_bracket(ch).to_string()
                } else {
                    unit.text.clone()
                };
                append_unit_to_runs(&mut runs, unit, &text, prefix_space);
            }
            inner_pending = seg_start > island_start && units[seg_start - 1].space_after_visual;
            cursor = seg_start;
        }
        pending_space = units[island_end - 1].space_after_visual;
    }

    runs
}

fn is_european_terminator(ch: char) -> bool {
    bidi_class(ch) == BidiClass::ET
}

fn is_et_only(text: &str) -> bool {
    !text.is_empty() && text.chars().all(is_european_terminator)
}

fn promote_unit_et_adjacent_to_en(units: &mut [VisualUnit<'_>]) {
    let len = units.len();
    let mut i = 0_usize;
    while i < len {
        if units[i].dir != UnitDir::Neutral
            || units[i].span.from_actual_text
            || !is_et_only(&units[i].text)
        {
            i += 1;
            continue;
        }
        let start = i;
        let mut end = i + 1;
        while end < len
            && !units[end - 1].space_after_visual
            && units[end].dir == UnitDir::Neutral
            && !units[end].span.from_actual_text
            && is_et_only(&units[end].text)
        {
            end += 1;
        }
        let left_en = start > 0
            && !units[start - 1].space_after_visual
            && units[start - 1].dir == UnitDir::Number
            && is_ascii_en_only(&units[start - 1].text);
        let right_en = end < len
            && !units[end - 1].space_after_visual
            && units[end].dir == UnitDir::Number
            && is_ascii_en_only(&units[end].text);
        if (left_en || right_en) && !preceding_strong_is_al_units(units, end - 1) {
            for unit in &mut units[start..end] {
                unit.dir = UnitDir::Number;
            }
        }
        i = end;
    }
}

fn promote_cross_unit_numeric_separators(units: &mut [VisualUnit<'_>]) {
    if units.len() >= 3 {
        for i in 1..units.len() - 1 {
            if units[i].dir != UnitDir::Neutral
                || units[i - 1].space_after_visual
                || units[i].space_after_visual
                || units[i - 1].dir != UnitDir::Number
                || units[i + 1].dir != UnitDir::Number
            {
                continue;
            }
            let Some(ch) = single_char(&units[i].text) else {
                continue;
            };
            let is_sep = is_common_numeric_separator(ch)
                || (ch == '-'
                    && is_ascii_en_only(&units[i - 1].text)
                    && is_ascii_en_only(&units[i + 1].text)
                    && !preceding_strong_is_al_units(units, i));
            if is_sep {
                units[i].dir = UnitDir::Number;
            }
        }
    }
    promote_unit_et_adjacent_to_en(units);
}

fn compute_visual_spaces(spans: &[IndexedSpan<'_>]) -> (Vec<bool>, Vec<f64>) {
    let mut space_after = vec![false; spans.len()];
    let mut word_gap_ratios = Vec::new();
    for i in 0..spans.len().saturating_sub(1) {
        let prev = spans[i].span;
        let next = spans[i + 1].span;
        let gap = next.x0 - prev.x1;
        let eff_fs = prev.font_size_pt.max(next.font_size_pt).max(1.0);
        let min_fs = prev.font_size_pt.min(next.font_size_pt).max(1.0);
        let prev_ends_ws = prev.text.chars().last().is_some_and(char::is_whitespace);
        let next_starts_ws = next.text.chars().next().is_some_and(char::is_whitespace);
        if !prev_ends_ws
            && !next_starts_ws
            && (gap > WORD_SPACE_GAP_RATIO * eff_fs
                || ((next.preceded_by_space || prev.followed_by_space) && gap > -0.15 * min_fs))
        {
            space_after[i] = true;
            word_gap_ratios.push((gap / eff_fs).max(0.0));
        }
    }
    (space_after, word_gap_ratios)
}

fn classify_actual_text_dir(text: &str) -> UnitDir {
    let mut rtl = 0_usize;
    let mut ltr = 0_usize;
    let mut has_digit = false;
    for ch in text.chars() {
        if is_rtl_strong(ch) {
            rtl += 1;
        } else if is_ltr_strong(ch) {
            ltr += 1;
        } else if is_digit(ch) {
            has_digit = true;
        }
    }
    if rtl > 0 && rtl >= ltr {
        UnitDir::Rtl
    } else if ltr > 0 {
        UnitDir::Ltr
    } else if has_digit {
        UnitDir::Number
    } else {
        UnitDir::Neutral
    }
}

fn group_combining_clusters(text: &str) -> Vec<Cluster> {
    let mut clusters: Vec<Cluster> = Vec::new();
    for ch in text.chars() {
        if bidi_class(ch) == BidiClass::NSM
            && let Some(last) = clusters.last_mut()
        {
            last.text.push(ch);
        } else {
            let mut s = String::new();
            s.push(ch);
            clusters.push(Cluster { text: s, base: ch });
        }
    }
    clusters
}

fn preceding_strong_is_al_clusters(clusters: &[Cluster], idx: usize, al_right: bool) -> bool {
    for c in &clusters[idx + 1..] {
        match bidi_class(c.base) {
            BidiClass::AL => return true,
            BidiClass::R | BidiClass::L => return false,
            _ => {}
        }
    }
    al_right
}

fn is_flanked_numeric_sep(clusters: &[Cluster], idx: usize, al_right: bool) -> bool {
    if idx == 0 || idx + 1 >= clusters.len() {
        return false;
    }
    let ch = clusters[idx].base;
    let prev = clusters[idx - 1].base;
    let next = clusters[idx + 1].base;
    if is_common_numeric_separator(ch) {
        return is_digit(prev) && is_digit(next);
    }
    ch == '-'
        && bidi_class(prev) == BidiClass::EN
        && bidi_class(next) == BidiClass::EN
        && !preceding_strong_is_al_clusters(clusters, idx, al_right)
}

fn promote_cluster_et_adjacent_to_en(clusters: &[Cluster], dirs: &mut [UnitDir], al_right: bool) {
    let len = clusters.len();
    let mut i = 0_usize;
    while i < len {
        if dirs[i] != UnitDir::Neutral || !is_european_terminator(clusters[i].base) {
            i += 1;
            continue;
        }
        let start = i;
        let mut end = i + 1;
        while end < len
            && dirs[end] == UnitDir::Neutral
            && is_european_terminator(clusters[end].base)
        {
            end += 1;
        }
        let left_en = start > 0 && bidi_class(clusters[start - 1].base) == BidiClass::EN;
        let right_en = end < len && bidi_class(clusters[end].base) == BidiClass::EN;
        if (left_en || right_en) && !preceding_strong_is_al_clusters(clusters, end - 1, al_right) {
            for dir in &mut dirs[start..end] {
                *dir = UnitDir::Number;
            }
        }
        i = end;
    }
}

fn classify_clusters(clusters: &[Cluster], al_right: bool) -> Vec<UnitDir> {
    let mut dirs = Vec::with_capacity(clusters.len());
    for (idx, cluster) in clusters.iter().enumerate() {
        let dir = if is_rtl_strong(cluster.base) {
            UnitDir::Rtl
        } else if is_ltr_strong(cluster.base) {
            UnitDir::Ltr
        } else if is_digit(cluster.base) || is_flanked_numeric_sep(clusters, idx, al_right) {
            UnitDir::Number
        } else {
            UnitDir::Neutral
        };
        dirs.push(dir);
    }
    promote_cluster_et_adjacent_to_en(clusters, &mut dirs, al_right);
    dirs
}

fn push_span_units<'a>(
    item: &IndexedSpan<'a>,
    space_after_visual: bool,
    al_right: bool,
    out: &mut Vec<VisualUnit<'a>>,
) {
    let start_len = out.len();
    if item.span.from_actual_text {
        out.push(VisualUnit {
            text: item.span.text.clone(),
            dir: classify_actual_text_dir(&item.span.text),
            span: item.span,
            underlined: item.underlined,
            space_after_visual,
        });
        return;
    }

    let clusters = group_combining_clusters(&item.span.text);
    let dirs = classify_clusters(&clusters, al_right);
    let mut i = 0_usize;
    while i < clusters.len() {
        let dir = dirs[i];
        if dir == UnitDir::Neutral {
            out.push(VisualUnit {
                text: clusters[i].text.clone(),
                dir,
                span: item.span,
                underlined: item.underlined,
                space_after_visual: false,
            });
            i += 1;
            continue;
        }
        let mut end = i + 1;
        while end < clusters.len() && dirs[end] == dir {
            end += 1;
        }
        let mut text = String::new();
        if dir == UnitDir::Rtl {
            for cluster in clusters[i..end].iter().rev() {
                text.push_str(&cluster.text);
            }
        } else {
            for cluster in &clusters[i..end] {
                text.push_str(&cluster.text);
            }
        }
        out.push(VisualUnit {
            text,
            dir,
            span: item.span,
            underlined: item.underlined,
            space_after_visual: false,
        });
        i = end;
    }

    if out.len() > start_len
        && let Some(last) = out.last_mut()
    {
        last.space_after_visual = space_after_visual;
    }
}

fn single_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let ch = chars.next()?;
    chars.next().is_none().then_some(ch)
}

fn matching_close_bracket(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        _ => None,
    }
}

fn matching_reversed_open(close: char) -> Option<char> {
    match close {
        ')' => Some('('),
        ']' => Some('['),
        '}' => Some('{'),
        _ => None,
    }
}

fn mark_slice_bracket_barriers(
    units: &[VisualUnit<'_>],
    start: usize,
    end: usize,
    barrier: &mut [bool],
    no_mirror: &mut [bool],
) {
    let mut rev_stack: Vec<(usize, char)> = Vec::new();
    let mut fwd_stack: Vec<(usize, char)> = Vec::new();
    let mut matched_fwd = vec![false; end - start];

    for i in start..end {
        if units[i].dir != UnitDir::Neutral {
            continue;
        }
        let Some(ch) = single_char(&units[i].text) else {
            continue;
        };
        if let Some(expected_open) = matching_reversed_open(ch) {
            rev_stack.push((i, expected_open));
        } else if matches!(ch, '(' | '[' | '{')
            && let Some(pos) = rev_stack.iter().rposition(|&(_, exp)| exp == ch)
        {
            let (close_idx, _) = rev_stack.remove(pos);
            rev_stack.truncate(pos);
            barrier[close_idx] = true;
            barrier[i] = true;
            no_mirror[close_idx] = true;
            no_mirror[i] = true;
        }
        if let Some(expected_close) = matching_close_bracket(ch) {
            fwd_stack.push((i, expected_close));
        } else if matches!(ch, ')' | ']' | '}')
            && let Some(pos) = fwd_stack.iter().rposition(|&(_, exp)| exp == ch)
        {
            let (open_idx, _) = fwd_stack.remove(pos);
            fwd_stack.truncate(pos);
            matched_fwd[open_idx - start] = true;
            matched_fwd[i - start] = true;
        }
    }

    for i in start..end {
        if units[i].dir == UnitDir::Neutral
            && units[i].span.from_actual_text
            && !matched_fwd[i - start]
            && single_char(&units[i].text)
                .is_some_and(|ch| matches!(ch, '(' | ')' | '[' | ']' | '{' | '}'))
        {
            barrier[i] = true;
        }
    }
}

fn find_rtl_bracket_barriers(units: &[VisualUnit<'_>]) -> (Vec<bool>, Vec<bool>) {
    let mut barrier: Vec<bool> = units.iter().map(|u| u.dir == UnitDir::Rtl).collect();
    let mut no_mirror = vec![false; units.len()];
    let mut slice_start = 0_usize;
    while slice_start < units.len() {
        if units[slice_start].dir == UnitDir::Rtl {
            slice_start += 1;
            continue;
        }
        let mut slice_end = slice_start + 1;
        while slice_end < units.len() && units[slice_end].dir != UnitDir::Rtl {
            slice_end += 1;
        }
        mark_slice_bracket_barriers(units, slice_start, slice_end, &mut barrier, &mut no_mirror);
        slice_start = slice_end;
    }
    (barrier, no_mirror)
}

fn apply_rule_w7_ltr_numbers(
    units: &[VisualUnit<'_>],
    start: usize,
    end: usize,
    mask: &mut [bool],
) {
    let mut seen_ltr = false;
    for i in start..end {
        if units[i].dir == UnitDir::Ltr {
            seen_ltr = true;
            mask[i] = true;
        } else if seen_ltr && units[i].dir == UnitDir::Number && is_ascii_en_only(&units[i].text) {
            mask[i] = true;
        }
    }
}

fn mark_ltr_bracket_pairs(units: &[VisualUnit<'_>], start: usize, end: usize, mask: &mut [bool]) {
    let mut stack: Vec<(usize, char)> = Vec::new();
    for i in start..end {
        if units[i].dir != UnitDir::Neutral {
            continue;
        }
        let Some(ch) = single_char(&units[i].text) else {
            continue;
        };
        if let Some(close) = matching_close_bracket(ch) {
            stack.push((i, close));
        } else if matches!(ch, ')' | ']' | '}')
            && let Some(pos) = stack.iter().rposition(|&(_, expected)| expected == ch)
        {
            let (open_idx, _) = stack.remove(pos);
            stack.truncate(pos);
            if mask[open_idx + 1..i].iter().any(|&m| m) {
                for slot in &mut mask[open_idx..=i] {
                    *slot = true;
                }
            }
        }
    }
}

fn fill_between_ltr(start: usize, end: usize, mask: &mut [bool]) {
    let Some(first) = (start..end).find(|&i| mask[i]) else {
        return;
    };
    let Some(last) = (start..end).rfind(|&i| mask[i]) else {
        return;
    };
    for slot in &mut mask[first..=last] {
        *slot = true;
    }
}

fn attach_unspaced_numbers(units: &[VisualUnit<'_>], start: usize, end: usize, mask: &mut [bool]) {
    for i in start + 1..end {
        if units[i].dir == UnitDir::Number && mask[i - 1] && !units[i - 1].space_after_visual {
            mask[i] = true;
        }
    }
    for i in (start..end.saturating_sub(1)).rev() {
        if units[i].dir == UnitDir::Number && mask[i + 1] && !units[i].space_after_visual {
            mask[i] = true;
        }
    }
}

fn resolve_ltr_island_mask(units: &[VisualUnit<'_>]) -> (Vec<bool>, Vec<bool>) {
    let (barrier, no_mirror) = find_rtl_bracket_barriers(units);
    let mut mask: Vec<bool> = units.iter().map(|u| u.dir == UnitDir::Ltr).collect();
    let mut slice_start = 0_usize;
    while slice_start < units.len() {
        if barrier[slice_start] {
            slice_start += 1;
            continue;
        }
        let mut slice_end = slice_start + 1;
        while slice_end < units.len() && !barrier[slice_end] {
            slice_end += 1;
        }
        apply_rule_w7_ltr_numbers(units, slice_start, slice_end, &mut mask);
        mark_ltr_bracket_pairs(units, slice_start, slice_end, &mut mask);
        fill_between_ltr(slice_start, slice_end, &mut mask);
        attach_unspaced_numbers(units, slice_start, slice_end, &mut mask);
        fill_between_ltr(slice_start, slice_end, &mut mask);
        slice_start = slice_end;
    }
    (mask, no_mirror)
}

fn reorder_units_to_logical_runs(units: &[VisualUnit<'_>]) -> Vec<DocRun> {
    let (in_ltr, no_mirror) = resolve_ltr_island_mask(units);
    let mut runs: Vec<DocRun> = Vec::new();
    let mut pending_space = false;
    let mut idx = units.len();

    while idx > 0 {
        let end_incl = idx - 1;
        let mut seg_start = end_incl;
        if in_ltr[end_incl] {
            while seg_start > 0 && in_ltr[seg_start - 1] {
                seg_start -= 1;
            }
        } else if units[end_incl].dir == UnitDir::Number {
            while seg_start > 0
                && !in_ltr[seg_start - 1]
                && units[seg_start - 1].dir == UnitDir::Number
                && !units[seg_start - 1].space_after_visual
            {
                seg_start -= 1;
            }
        }

        for offset in 0..=(end_incl - seg_start) {
            let u_idx = seg_start + offset;
            let unit = &units[u_idx];
            let prefix_space = if offset == 0 {
                pending_space
            } else {
                units[u_idx - 1].space_after_visual
            };
            let text = if !in_ltr[u_idx]
                && !no_mirror[u_idx]
                && unit.dir == UnitDir::Neutral
                && !unit.span.from_actual_text
                && let Some(ch) = single_char(&unit.text)
                && mirror_bracket(ch) != ch
            {
                mirror_bracket(ch).to_string()
            } else {
                unit.text.clone()
            };
            append_unit_to_runs(&mut runs, unit, &text, prefix_space);
        }

        pending_space = seg_start > 0 && units[seg_start - 1].space_after_visual;
        idx = seg_start;
    }

    runs
}

fn append_unit_to_runs(
    runs: &mut Vec<DocRun>,
    unit: &VisualUnit<'_>,
    text: &str,
    prefix_space: bool,
) {
    let last_ends_ws = runs
        .last()
        .is_some_and(|r| r.text.chars().last().is_some_and(char::is_whitespace));
    let next_starts_ws = text.chars().next().is_some_and(char::is_whitespace);
    let add_space = prefix_space && !last_ends_ws && !next_starts_ws;

    if let Some(last) = runs.last_mut() {
        let style_match = last.bold == unit.span.bold
            && last.italic == unit.span.italic
            && last.underline == unit.underlined
            && last.hidden == unit.span.invisible
            && last.color == unit.span.color
            && last.font_family == unit.span.font_family
            && (last.font_size_pt - unit.span.font_size_pt).abs() <= 0.4;
        if style_match {
            if add_space {
                last.text.push(' ');
            }
            last.text.push_str(text);
            return;
        }
        if add_space {
            last.text.push(' ');
        }
    }
    runs.push(DocRun {
        text: text.to_owned(),
        font_family: unit.span.font_family.clone(),
        font_size_pt: unit.span.font_size_pt,
        bold: unit.span.bold,
        italic: unit.span.italic,
        underline: unit.underlined,
        hidden: unit.span.invisible,
        color: unit.span.color,
    });
}
