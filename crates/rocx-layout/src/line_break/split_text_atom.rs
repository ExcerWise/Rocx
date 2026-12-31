use super::{
    CharGridSpec, CompatibilityProfile, CompatibilityRule, Cow, DEFAULT_FONT_FAMILY,
    FontFallbackSpec, HyphenationSettings, HyphenationWordOptions, LanguageTag, LayoutError,
    LineBuildCtx, LineSplitInputs, ParagraphAlignment, PositionedRunKind, ResolvedParagraphStyle,
    ResolvedRunStyle, Script, ShapedRun, ShapingOptions, SplitTextOutcome, TabStopAlignment,
    TextAtom, TextMeasurer, VerticalAlign, VerticalLayoutMode, VerticalOrientation,
    VerticalRunOrientation, apply_cjk_and_space_adjustments, char_script, cjk_boundary_gap,
    collect_space_utf16_offsets, collect_text_break_candidates, contains_rtl_char,
    effective_line_alignment, extract_hyphenatable_word, is_ea_overflow_punct,
    is_overflow_punct_enabled, line_atoms_trimmed_and_spaces_w, measure_text_spaces_w,
    measurer_space_pt, resolve_char_run_orientation, should_prefer_whole_word_break,
    uax50_vertical_orientation,
};

#[derive(Clone, Copy)]
struct SplitFitParams {
    remaining_w: f64,
    wrap_trail: bool,
    allow_hang: bool,
    max_hang_w: f64,
}

fn is_whole_word_break(text: &str, cand: &str, byte_idx: usize) -> bool {
    text[..byte_idx].ends_with(' ')
        && !cand
            .trim_end()
            .ends_with(['-', '/', '\u{2013}', '\u{2014}', '(', '[', '‘', '“'])
        && !text[byte_idx..].starts_with([',', '.', ';', ':', ')', ']', '’', '”', '—'])
}

fn candidate_slice(text: &str, byte_idx: usize, wrap_trail: bool) -> &str {
    if wrap_trail {
        &text[..byte_idx]
    } else {
        text[..byte_idx].trim_end_matches(' ')
    }
}

fn break_candidate_fits(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
    byte_idx: usize,
    params: SplitFitParams,
) -> Result<bool, LayoutError> {
    let cand = candidate_slice(&txt.text, byte_idx, params.wrap_trail);
    let w = measure_text_advance(ctx, cand, &txt.style)?;
    if w <= params.remaining_w + 1e-6 {
        Ok(true)
    } else if params.allow_hang
        && let Some(last_ch) = cand.chars().next_back()
        && is_ea_overflow_punct(last_ch)
    {
        let without_last = &cand[..cand.len() - last_ch.len_utf8()];
        let w_before = measure_text_advance(ctx, without_last, &txt.style)?;
        let punct_w = (w - w_before).max(0.0);
        Ok(w_before <= params.remaining_w + 1e-6 && punct_w <= params.max_hang_w + 1e-6)
    } else {
        Ok(false)
    }
}

fn advance_ascii_space_boundary(text: &str, start: usize) -> usize {
    let end = text.len().min(start.saturating_add(64));
    match text.as_bytes()[start..end].iter().position(|&b| b == b' ') {
        Some(rel) => start + rel + 1,
        None => start,
    }
}

fn collect_bounded_split_candidates(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
    params: SplitFitParams,
) -> Result<Vec<usize>, LayoutError> {
    if ctx.vertical_mode == VerticalLayoutMode::Horizontal
        && !ctx.para_style.bidi()
        && txt.style.letter_spacing_pt >= 0.0
        && txt.text.len() > 512
        && !contains_rtl_char(&txt.text)
    {
        let font_sz = f64::from(effective_run_font_size(&txt.style)).max(1.0);
        let char_scale = f64::from(txt.style.horizontal_scale_pct.max(100)) / 100.0;
        let mut window = ((params.remaining_w / (font_sz * 0.20)).ceil() as usize).clamp(256, 1024);
        while window + 128 < txt.text.len() {
            let slice_end =
                advance_ascii_space_boundary(&txt.text, txt.text.ceil_char_boundary(window));
            if slice_end + 64 >= txt.text.len() {
                break;
            }
            let probe_cand = candidate_slice(&txt.text, slice_end, params.wrap_trail);
            let probe_w = measure_text_advance(ctx, probe_cand, &txt.style)?;
            if probe_w > params.remaining_w + params.max_hang_w + font_sz * 2.0 * char_scale + 1e-6
            {
                let ctx_start = txt
                    .text
                    .ceil_char_boundary((slice_end + 64).min(txt.text.len()));
                let ctx_end = advance_ascii_space_boundary(&txt.text, ctx_start);
                let mut cands =
                    collect_text_break_candidates(ctx, &txt.text[..ctx_end], |_| &txt.style);
                cands.retain(|&b| b <= slice_end);
                if let Some(&last_b) = cands.last()
                    && !break_candidate_fits(ctx, txt, last_b, params)?
                {
                    return Ok(cands);
                }
            }
            window = window.saturating_mul(2);
        }
    }
    Ok(collect_text_break_candidates(ctx, &txt.text, |_| {
        &txt.style
    }))
}

struct SplitCandidateBounds {
    best_fit: Option<usize>,
    whole_word: Option<usize>,
    overflow_end: Option<usize>,
}

fn binary_search_split_candidates(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
    cands: &[usize],
    params: SplitFitParams,
) -> Result<SplitCandidateBounds, LayoutError> {
    if !break_candidate_fits(ctx, txt, cands[0], params)? {
        return Ok(SplitCandidateBounds {
            best_fit: None,
            whole_word: None,
            overflow_end: Some(cands[0]),
        });
    }
    let mut lo = 0usize;
    let mut step = 2usize;
    let mut hi = None;
    while lo + 1 < cands.len() {
        let probe = (lo + step).min(cands.len() - 1);
        if break_candidate_fits(ctx, txt, cands[probe], params)? {
            lo = probe;
            step = step.saturating_mul(2);
        } else {
            hi = Some(probe);
            break;
        }
    }
    let overflow_idx = if let Some(mut hi_idx) = hi {
        while lo + 1 < hi_idx {
            let mid = lo + (hi_idx - lo) / 2;
            if break_candidate_fits(ctx, txt, cands[mid], params)? {
                lo = mid;
            } else {
                hi_idx = mid;
            }
        }
        Some(hi_idx)
    } else {
        None
    };
    let whole_word = cands[..=lo].iter().rev().copied().find(|&byte_idx| {
        let cand = candidate_slice(&txt.text, byte_idx, params.wrap_trail);
        is_whole_word_break(&txt.text, cand, byte_idx)
    });
    Ok(SplitCandidateBounds {
        best_fit: Some(cands[lo]),
        whole_word,
        overflow_end: overflow_idx.map(|idx| cands[idx]),
    })
}

pub(super) fn scan_linebreaks_for_split(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
    remaining_w: f64,
) -> Result<(Option<usize>, Option<usize>), LayoutError> {
    let params = SplitFitParams {
        remaining_w,
        wrap_trail: ctx.compat.applies(CompatibilityRule::WrapTrailSpaces),
        allow_hang: is_overflow_punct_enabled(ctx),
        max_hang_w: f64::from(effective_run_font_size(&txt.style)) * 1.05,
    };
    let cands = collect_bounded_split_candidates(ctx, txt, params)?;
    let use_binary = !params.allow_hang
        && txt.style.letter_spacing_pt >= 0.0
        && !ctx.para_style.bidi()
        && !contains_rtl_char(&txt.text)
        && ctx.vertical_mode == VerticalLayoutMode::Horizontal
        && cands.len() >= 6;

    let SplitCandidateBounds {
        mut best_fit,
        whole_word,
        overflow_end,
    } = if use_binary {
        binary_search_split_candidates(ctx, txt, &cands, params)?
    } else {
        let mut best_fit: Option<usize> = None;
        let mut whole_word = None;
        let mut overflow_end: Option<usize> = None;
        for byte_idx in cands {
            if break_candidate_fits(ctx, txt, byte_idx, params)? {
                best_fit = Some(byte_idx);
                let cand = candidate_slice(&txt.text, byte_idx, params.wrap_trail);
                if is_whole_word_break(&txt.text, cand, byte_idx) {
                    whole_word = best_fit;
                }
            } else {
                overflow_end = Some(byte_idx);
                break;
            }
        }
        SplitCandidateBounds {
            best_fit,
            whole_word,
            overflow_end,
        }
    };
    if ctx.para_style.suppress_auto_hyphens()
        && let Some(end) = best_fit
        && should_prefer_whole_word_break(&txt.text, end)
    {
        best_fit = whole_word.or(best_fit);
    }
    Ok((best_fit, overflow_end))
}

pub(super) fn should_trigger_auto_hyphen(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
    split_in: &LineSplitInputs<'_>,
    best_fit: Option<usize>,
) -> Result<bool, LayoutError> {
    if !split_in.allow_auto_hyphen || txt.kind != PositionedRunKind::Text {
        return Ok(false);
    }
    if best_fit.is_none()
        && split_in.prev_char.is_some_and(char::is_alphabetic)
        && !txt.text.starts_with(' ')
    {
        return Ok(false);
    }
    let has_prior = !split_in.cur_atoms.is_empty();
    if !has_prior && best_fit.is_none() {
        return Ok(true);
    }
    let (used_before_pt, internal_spaces_w) = if let Some(b) = best_fit {
        let prefix_trimmed = txt.text[..b].trim_end_matches(' ');
        if prefix_trimmed.is_empty() {
            let (tr_w, int_sp, _) =
                line_atoms_trimmed_and_spaces_w(ctx, split_in.cur_atoms, split_in.line_idx)?;
            (tr_w, int_sp)
        } else {
            let (_, _, all_sp) =
                line_atoms_trimmed_and_spaces_w(ctx, split_in.cur_atoms, split_in.line_idx)?;
            let prefix_w = measure_text_advance(ctx, prefix_trimmed, &txt.style)?;
            let prefix_sp = measure_text_spaces_w(ctx, prefix_trimmed, &txt.style)?;
            (
                split_in.cur_w + split_in.boundary_gap + prefix_w,
                all_sp + prefix_sp,
            )
        }
    } else {
        let (tr_w, int_sp, _) =
            line_atoms_trimmed_and_spaces_w(ctx, split_in.cur_atoms, split_in.line_idx)?;
        (tr_w, int_sp)
    };
    let slack_pt = (split_in.avail - used_before_pt).max(0.0);
    let zone_pt = f64::from(ctx.hyphenation.hyphenation_zone_twips) / 20.0;
    if slack_pt > zone_pt + 1e-6 {
        return Ok(true);
    }
    let is_justified = effective_line_alignment(ctx.para_style) == ParagraphAlignment::Both;
    if is_justified && ctx.hyphenation.word_spacing.enabled && internal_spaces_w > 1e-6 {
        let desired_pct = f64::from(ctx.hyphenation.word_spacing.desired_pct.max(1));
        let base_sp = internal_spaces_w * (100.0 / desired_pct);
        let max_sp = base_sp * (f64::from(ctx.hyphenation.word_spacing.max_pct) / 100.0);
        let max_stretch = (max_sp - internal_spaces_w).max(0.0);
        if slack_pt > max_stretch + 1e-6 {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn find_auto_hyphen_split_byte(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
    split_in: &LineSplitInputs<'_>,
    best_fit: Option<usize>,
    overflow_end: Option<usize>,
) -> Result<Option<usize>, LayoutError> {
    if !should_trigger_auto_hyphen(ctx, txt, split_in, best_fit)? {
        return Ok(None);
    }
    let seg_start = best_fit.unwrap_or(0);
    let seg_end = overflow_end.unwrap_or(txt.text.len());
    let Some((word_rel_start, word)) = extract_hyphenatable_word(&txt.text[seg_start..seg_end])
    else {
        return Ok(None);
    };
    let lang_tag = LanguageTag::from_ooxml(txt.style.lang.as_deref());
    let Some(hyph) = ctx.hyphenators.resolve(&lang_tag) else {
        return Ok(None);
    };
    let word_opts = HyphenationWordOptions {
        min_word_length: ctx.hyphenation.min_word_length,
        min_leading_chars: ctx.hyphenation.min_leading_chars,
        min_trailing_chars: ctx.hyphenation.min_trailing_chars,
        hyphenate_caps: ctx.hyphenation.hyphenate_caps,
    };
    let splits = hyph.hyphenate_word(word, word_opts);
    if splits.is_empty() {
        return Ok(None);
    }
    let hyphen_w = measure_text_advance(ctx, "-", &txt.style)?;
    for rel_split in splits.into_iter().rev() {
        let abs_split = seg_start + word_rel_start + rel_split;
        if abs_split == 0 || abs_split >= txt.text.len() || txt.text[..abs_split].ends_with('-') {
            continue;
        }
        let prefix_w = measure_text_advance(ctx, &txt.text[..abs_split], &txt.style)?;
        if prefix_w + hyphen_w <= split_in.rem + 1e-6 {
            return Ok(Some(abs_split));
        }
    }
    Ok(None)
}

pub(super) fn wrap_trail_space_split(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
    remaining_w: f64,
) -> Result<Option<usize>, LayoutError> {
    if !ctx.compat.applies(CompatibilityRule::WrapTrailSpaces) || !txt.text.ends_with(' ') {
        return Ok(None);
    }
    let trimmed_end = txt.text.trim_end_matches(' ').len();
    if trimmed_end == 0 || trimmed_end >= txt.text.len() {
        return Ok(None);
    }
    let trimmed_w = measure_text_advance(ctx, &txt.text[..trimmed_end], &txt.style)?;
    if trimmed_w > remaining_w + 1e-6 {
        return Ok(None);
    }
    let mut fit_idx = trimmed_end;
    for (i, _) in txt.text[trimmed_end..].char_indices().skip(1) {
        let abs = trimmed_end + i;
        if measure_text_advance(ctx, &txt.text[..abs], &txt.style)? <= remaining_w + 1e-6 {
            fit_idx = abs;
        } else {
            break;
        }
    }
    Ok(Some(fit_idx))
}

pub(super) fn split_text_atom_at_width(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
    split_in: LineSplitInputs<'_>,
) -> Result<SplitTextOutcome, LayoutError> {
    let (mut best_fit, overflow_end) = scan_linebreaks_for_split(ctx, txt, split_in.rem)?;
    let has_prior_on_line = !split_in.cur_atoms.is_empty();
    if ctx.para_style.suppress_auto_hyphens()
        && has_prior_on_line
        && split_in.prev_char.is_some_and(char::is_whitespace)
        && let Some(end) = best_fit
        && should_prefer_whole_word_break(&txt.text, end)
    {
        best_fit = None;
    }

    let auto_hyphen_split =
        find_auto_hyphen_split_byte(ctx, txt, &split_in, best_fit, overflow_end)?;
    let trail_space_split = if auto_hyphen_split.is_none() && best_fit.is_none() {
        wrap_trail_space_split(ctx, txt, split_in.rem)?
    } else {
        None
    };
    let mut emit_synthetic_hyphen = false;
    let mut had_emergency_break = false;

    let split_at = if let Some(h_split) = auto_hyphen_split {
        emit_synthetic_hyphen = true;
        h_split
    } else if let Some(b) = best_fit.or(trail_space_split) {
        b
    } else if has_prior_on_line {
        return Ok(SplitTextOutcome {
            head: None,
            synthetic_hyphen: None,
            tail: Some(txt.clone()),
            had_emergency_break: false,
        });
    } else {
        had_emergency_break = true;
        // Emergency break inside single overlong unbreakable word.
        let char_ends: Vec<usize> = txt.text.char_indices().skip(1).map(|(i, _)| i).collect();
        if char_ends.is_empty() {
            txt.text.len()
        } else if ctx.vertical_mode == VerticalLayoutMode::Horizontal
            && !ctx.para_style.bidi()
            && !contains_rtl_char(&txt.text)
            && txt.style.letter_spacing_pt >= 0.0
            && char_ends.len() >= 6
        {
            if measure_text_advance(ctx, &txt.text[..char_ends[0]], &txt.style)?
                > split_in.rem + 1e-6
            {
                char_ends[0]
            } else {
                let mut lo = 0usize;
                let mut hi = char_ends.len();
                while lo + 1 < hi {
                    let mid = lo + (hi - lo) / 2;
                    if measure_text_advance(ctx, &txt.text[..char_ends[mid]], &txt.style)?
                        <= split_in.rem + 1e-6
                    {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                char_ends[lo]
            }
        } else {
            let mut fallback = char_ends[0];
            for i in char_ends {
                let w = measure_text_advance(ctx, &txt.text[..i], &txt.style)?;
                if w > split_in.rem + 1e-6 {
                    break;
                }
                fallback = i;
            }
            fallback
        }
    };

    let head_str = &txt.text[..split_at];
    let tail_str = &txt.text[split_at..];
    let head_u16 = head_str.encode_utf16().count() as u32;
    let tail_u16 = tail_str.encode_utf16().count() as u32;

    let (head_len, tail_start, tail_len) = if txt.kind == PositionedRunKind::Text {
        (
            head_u16.min(txt.utf16_len),
            txt.utf16_start.saturating_add(head_u16),
            tail_u16,
        )
    } else {
        let clamped_head = head_u16.min(txt.utf16_len);
        (
            clamped_head,
            txt.utf16_start.saturating_add(clamped_head),
            txt.utf16_len.saturating_sub(clamped_head),
        )
    };

    let head = TextAtom {
        node_id: txt.node_id,
        text: head_str.to_owned(),
        utf16_start: txt.utf16_start,
        utf16_len: head_len,
        style: txt.style.clone(),
        hyperlink: txt.hyperlink.clone(),
        kind: txt.kind,
        revision_decoration: txt.revision_decoration,
    };
    let synthetic_hyphen = emit_synthetic_hyphen.then(|| TextAtom {
        node_id: txt.node_id,
        text: "-".to_owned(),
        utf16_start: tail_start,
        utf16_len: 0,
        style: txt.style.clone(),
        hyperlink: txt.hyperlink.clone(),
        kind: PositionedRunKind::SyntheticHyphen,
        revision_decoration: txt.revision_decoration,
    });
    let tail = TextAtom {
        node_id: txt.node_id,
        text: tail_str.to_owned(),
        utf16_start: tail_start,
        utf16_len: tail_len,
        style: txt.style.clone(),
        hyperlink: txt.hyperlink.clone(),
        kind: txt.kind,
        revision_decoration: txt.revision_decoration,
    };
    Ok(SplitTextOutcome {
        head: Some(head),
        synthetic_hyphen,
        tail: Some(tail),
        had_emergency_break,
    })
}

pub(super) fn line_start_indent(para_style: &ResolvedParagraphStyle, line_index: usize) -> f64 {
    if line_index == 0 {
        para_style.indent_left_pt + para_style.indent_first_line_pt - para_style.indent_hanging_pt
    } else {
        para_style.indent_left_pt
    }
}

pub(super) fn line_visual_horizontal_bounds(
    para_style: &ResolvedParagraphStyle,
    col_width: f64,
    line_index: usize,
    char_grid_pitch_pt: Option<f64>,
) -> (f64, f64) {
    let start_indent = line_start_indent(para_style, line_index);
    let end_indent = para_style.indent_right_pt;
    let (mut left, mut right) = if para_style.bidi() {
        let l = end_indent;
        let r = (col_width - start_indent).max(l + 12.0);
        (l, r)
    } else {
        let l = start_indent;
        let r = (col_width - end_indent).max(l + 12.0);
        (l, r)
    };
    if let Some(char_pitch) = char_grid_pitch_pt
        && char_pitch > 0.0
        && para_style.snap_to_grid()
        && para_style.adjust_right_ind()
    {
        let raw_w = (right - left).max(12.0);
        let snapped_w = ((raw_w + 1e-6) / char_pitch).floor() * char_pitch;
        if snapped_w >= 12.0 && snapped_w < raw_w - 1e-6 {
            if para_style.bidi() {
                left = right - snapped_w;
            } else {
                right = left + snapped_w;
            }
        }
    }
    (left, right)
}

pub(super) fn line_start_rel(ctx: &LineBuildCtx<'_>, line_index: usize) -> f64 {
    line_start_indent(ctx.para_style, line_index)
}

pub(crate) fn line_available_width(ctx: &LineBuildCtx<'_>, line_index: usize) -> f64 {
    let (wrap_col_w, pitch) = if ctx.no_wrap {
        (ctx.col_width.max(10_000.0), None)
    } else {
        (ctx.col_width, ctx.char_grid_pitch_pt())
    };
    let (start, end) = line_visual_horizontal_bounds(ctx.para_style, wrap_col_w, line_index, pitch);
    (end - start).max(12.0)
}

pub(super) fn next_tab_stop_rel(
    abs_rel_x: f64,
    para_style: &ResolvedParagraphStyle,
    default_tab_stop_pt: f64,
) -> f64 {
    for stop in para_style.tab_stops.iter() {
        if !matches!(
            stop.alignment,
            TabStopAlignment::Clear | TabStopAlignment::Bar
        ) && stop.position_pt > abs_rel_x + 1e-6
        {
            return stop.position_pt;
        }
    }
    let step = default_tab_stop_pt.max(6.0);
    ((abs_rel_x / step + 1e-9).floor() + 1.0) * step
}

pub(crate) fn measure_text_advance(
    ctx: &LineBuildCtx<'_>,
    text: &str,
    style: &ResolvedRunStyle,
) -> Result<f64, LayoutError> {
    if text.is_empty() {
        return Ok(0.0);
    }
    if ctx.vertical_mode == VerticalLayoutMode::Horizontal {
        return measure_text_advance_horizontal(ctx, text, style);
    }
    measure_text_advance_vertical(ctx, text, style)
}

pub(super) fn measure_text_advance_horizontal(
    ctx: &LineBuildCtx<'_>,
    text: &str,
    style: &ResolvedRunStyle,
) -> Result<f64, LayoutError> {
    let mut total = 0.0_f64;
    let is_rtl = ctx.para_style.bidi() && contains_rtl_char(text);
    let mut prev_last_char: Option<char> = None;
    for (seg_text, script) in split_by_script(text) {
        if let (Some(prev_ch), Some(first_ch)) = (prev_last_char, seg_text.chars().next()) {
            total += cjk_boundary_gap(
                prev_ch,
                style,
                first_ch,
                style,
                ctx.para_style,
                ctx.compat,
                ctx.char_grid.grid_type,
            );
        }
        let shaped = shape_slice(seg_text, style, is_rtl, script, ctx.compat, ctx.measurer)?;
        total += apply_cjk_and_space_adjustments(ctx, seg_text, &shaped, style);
        if let Some(last_ch) = seg_text.chars().last() {
            prev_last_char = Some(last_ch);
        }
    }
    Ok(total)
}

pub(super) fn measure_text_advance_vertical(
    ctx: &LineBuildCtx<'_>,
    text: &str,
    style: &ResolvedRunStyle,
) -> Result<f64, LayoutError> {
    let mut total = 0.0_f64;
    let is_rtl = ctx.para_style.bidi() && contains_rtl_char(text);
    let mut prev_last_char: Option<char> = None;

    for (seg_text, script) in split_by_script(text) {
        let sub_runs =
            split_vertical_runs_in_slice(seg_text, style, script, ctx.vertical_mode, ctx.measurer);
        for (_, piece, run_orient) in sub_runs {
            if let (Some(prev_ch), Some(first_ch)) = (prev_last_char, piece.chars().next()) {
                total += cjk_boundary_gap(
                    prev_ch,
                    style,
                    first_ch,
                    style,
                    ctx.para_style,
                    ctx.compat,
                    ctx.char_grid.grid_type,
                );
            }
            let shaped = shape_slice_with_vertical(
                piece,
                style,
                is_rtl,
                script,
                ctx.compat,
                ctx.measurer,
                run_orient.is_upright_vertical(),
            )?;
            total += if shaped.is_vertical {
                shaped.vertical_advance_pt()
            } else {
                apply_cjk_and_space_adjustments(ctx, piece, &shaped, style)
            };
            if let Some(last_ch) = piece.chars().last() {
                prev_last_char = Some(last_ch);
            }
        }
    }
    Ok(total)
}

pub(super) fn shape_slice(
    text: &str,
    style: &ResolvedRunStyle,
    is_rtl: bool,
    script: Script,
    compat: &CompatibilityProfile,
    measurer: &dyn TextMeasurer,
) -> Result<ShapedRun, LayoutError> {
    shape_slice_with_vertical(text, style, is_rtl, script, compat, measurer, false)
}

pub(crate) fn shape_slice_with_vertical(
    text: &str,
    style: &ResolvedRunStyle,
    is_rtl: bool,
    script: Script,
    compat: &CompatibilityProfile,
    measurer: &dyn TextMeasurer,
    vertical: bool,
) -> Result<ShapedRun, LayoutError> {
    let size = effective_run_font_size(style);
    let primary = primary_family_for_script(style, script);
    let spec = FontFallbackSpec {
        ascii: style.font_family.as_deref().or(Some(primary)),
        h_ansi: style.font_family.as_deref().or(Some(primary)),
        east_asia: style.font_family_east_asia.as_deref(),
        cs: style.font_family_cs(),
        hint: None,
    };
    let mut opts = ShapingOptions {
        font_size_pt: f64::from(size),
        char_scale_pct: f64::from(style.horizontal_scale_pct),
        tracking_pt: f64::from(style.letter_spacing_pt),
        optional_ligatures: compat.applies(CompatibilityRule::OptionalLigatures)
            || style.optional_ligatures(),
        kerning_min_pt: if style.kerning_enabled() {
            Some(f64::from(style.kerning_min_pt))
        } else {
            None
        },
        bold: style.is_bold(),
        italic: style.is_italic(),
        small_caps: style.is_small_caps(),
        all_caps: style.is_caps(),
        opentype: style.opentype(),
        vertical,
        ..ShapingOptions::default()
    };
    if let Some(vars) = style.variations() {
        opts.with_variations(vars.as_ref());
    }
    let cow_text: Cow<'_, str> =
        if compat.applies(CompatibilityRule::DoNotLeaveBackslashAlone) && text.contains('\\') {
            Cow::Owned(text.replace('\\', "\u{00A5}"))
        } else {
            Cow::Borrowed(text)
        };
    measurer
        .shape_text(&cow_text, &spec, is_rtl, script, &opts)
        .map_err(|e| LayoutError::InvalidDefinition(e.to_string()))
}

pub(crate) fn split_vertical_runs_in_slice<'a>(
    text: &'a str,
    style: &ResolvedRunStyle,
    script: Script,
    mode: VerticalLayoutMode,
    measurer: &dyn TextMeasurer,
) -> Vec<(usize, &'a str, VerticalRunOrientation)> {
    if text.is_empty() {
        return Vec::new();
    }
    if !mode.uses_uax50() {
        let uniform = resolve_char_run_orientation(' ', mode, false);
        return vec![(0, text, uniform)];
    }
    let primary = primary_family_for_script(style, script);
    let spec = FontFallbackSpec {
        ascii: style.font_family.as_deref().or(Some(primary)),
        h_ansi: style.font_family.as_deref().or(Some(primary)),
        east_asia: style.font_family_east_asia.as_deref(),
        cs: style.font_family_cs(),
        hint: None,
    };
    let check_opts = ShapingOptions {
        font_size_pt: f64::from(effective_run_font_size(style)),
        bold: style.is_bold(),
        italic: style.is_italic(),
        ..ShapingOptions::default()
    };
    let mut out = Vec::new();
    let mut seg_start = 0usize;
    let mut cur_orient: Option<VerticalRunOrientation> = None;
    for (idx, ch) in text.char_indices() {
        let tr_subst = if uax50_vertical_orientation(ch) == VerticalOrientation::TransformedRotated
        {
            measurer.supports_vert_subst(ch, &spec, script, &check_opts)
        } else {
            false
        };
        let orient = resolve_char_run_orientation(ch, mode, tr_subst);
        if let Some(prev) = cur_orient
            && prev != orient
        {
            out.push((seg_start, &text[seg_start..idx], prev));
            seg_start = idx;
        }
        cur_orient = Some(orient);
    }
    if let Some(last) = cur_orient {
        out.push((seg_start, &text[seg_start..], last));
    }
    out
}

pub(crate) fn effective_run_font_size(style: &ResolvedRunStyle) -> f32 {
    let base = style.font_size_pt.max(1.0);
    match style.vertical_align {
        VerticalAlign::Baseline => base,
        VerticalAlign::Superscript | VerticalAlign::Subscript => (base * 0.65).max(1.0),
    }
}

pub(super) fn is_east_asian_script(sc: Script) -> bool {
    matches!(
        sc,
        Script::Han | Script::Hiragana | Script::Katakana | Script::Hangul | Script::Bopomofo
    )
}

pub(super) fn primary_family_for_script(style: &ResolvedRunStyle, script: Script) -> &str {
    if is_east_asian_script(script) {
        style
            .font_family_east_asia
            .as_deref()
            .or(style.font_family.as_deref())
            .unwrap_or(DEFAULT_FONT_FAMILY)
    } else if matches!(
        script,
        Script::Arabic | Script::Hebrew | Script::Syriac | Script::Thaana
    ) {
        style
            .font_family_cs()
            .or(style.font_family.as_deref())
            .unwrap_or(DEFAULT_FONT_FAMILY)
    } else {
        style.font_family.as_deref().unwrap_or(DEFAULT_FONT_FAMILY)
    }
}

pub(crate) fn split_by_script(text: &str) -> Vec<(&str, Script)> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut cur_script = None;
    for (idx, ch) in text.char_indices() {
        let sc = char_script(ch);
        if matches!(sc, Script::Common | Script::Inherited) {
            continue;
        }
        match cur_script {
            None => cur_script = Some(sc),
            Some(prev) if prev != sc => {
                if idx > start {
                    out.push((&text[start..idx], prev));
                    start = idx;
                }
                cur_script = Some(sc);
            }
            Some(_) => {}
        }
    }
    if start < text.len() {
        out.push((&text[start..], cur_script.unwrap_or(Script::Latin)));
    }
    out
}

pub(super) fn desired_word_spacing_scale(
    para_style: &ResolvedParagraphStyle,
    hyphenation: HyphenationSettings,
) -> Option<f64> {
    if hyphenation.word_spacing.enabled
        && effective_line_alignment(para_style) == ParagraphAlignment::Both
        && hyphenation.word_spacing.desired_pct != 100
    {
        Some(f64::from(hyphenation.word_spacing.desired_pct) / 100.0)
    } else {
        None
    }
}

pub(super) fn effective_space_advance_pt(
    raw_adv: f64,
    is_ascii_space: bool,
    balanced_target: Option<f64>,
) -> f64 {
    if is_ascii_space && let Some(target) = balanced_target {
        target
    } else {
        raw_adv.max(0.0)
    }
}

pub(super) fn desired_ws_text_delta(
    ctx: &LineBuildCtx<'_>,
    text: &str,
    shaped: &ShapedRun,
    style: &ResolvedRunStyle,
    balanced_target: Option<f64>,
    ws_scale: f64,
) -> f64 {
    let ascii_space_u16 = collect_space_utf16_offsets(text, false);
    let word_space_u16 = collect_space_utf16_offsets(text, true);
    let mut delta = 0.0_f64;
    if !shaped.glyphs.is_empty() {
        for g in &shaped.glyphs {
            if word_space_u16.binary_search(&g.cluster_utf16).is_ok() {
                let is_ascii_sp = ascii_space_u16.binary_search(&g.cluster_utf16).is_ok();
                let adv = effective_space_advance_pt(g.x_advance_pt, is_ascii_sp, balanced_target);
                delta += adv * (ws_scale - 1.0);
            }
        }
        return delta;
    }
    if !word_space_u16.is_empty() {
        let fam = style.font_family.as_deref().unwrap_or(DEFAULT_FONT_FAMILY);
        let raw_sp = measurer_space_pt(ctx.measurer, fam, style);
        for &u16_off in &word_space_u16 {
            let is_ascii_sp = ascii_space_u16.binary_search(&u16_off).is_ok();
            let adv = effective_space_advance_pt(raw_sp, is_ascii_sp, balanced_target);
            delta += adv * (ws_scale - 1.0);
        }
    }
    delta
}

pub(super) fn hangul_fixed_width_pt(style: &ResolvedRunStyle) -> f64 {
    f64::from(effective_run_font_size(style)) * (f64::from(style.horizontal_scale_pct) / 100.0)
}

pub(super) fn collect_hangul_utf16_offsets(text: &str) -> Vec<u32> {
    let mut out = Vec::new();
    let mut u16 = 0u32;
    for ch in text.chars() {
        if char_script(ch) == Script::Hangul {
            out.push(u16);
        }
        u16 += ch.len_utf16() as u32;
    }
    out
}

pub(super) fn is_cjk_grid_char(ch: char, style: &ResolvedRunStyle, para_has_cjk: bool) -> bool {
    is_east_asian_script(char_script(ch))
        || ('\u{3000}'..='\u{303F}').contains(&ch)
        || ('\u{FF01}'..='\u{FF60}').contains(&ch)
        || ('\u{FFE0}'..='\u{FFE6}').contains(&ch)
        || ((style.east_asian_font_authored() || para_has_cjk)
            && matches!(
                ch,
                '\u{2014}'
                    | '\u{2018}'
                    | '\u{2019}'
                    | '\u{201C}'
                    | '\u{201D}'
                    | '\u{2025}'
                    | '\u{2026}'
            ))
}

pub(super) fn collect_cjk_grid_utf16_offsets(
    text: &str,
    style: &ResolvedRunStyle,
    para_has_cjk: bool,
) -> Vec<u32> {
    let mut out = Vec::new();
    let mut u16 = 0u32;
    for ch in text.chars() {
        if is_cjk_grid_char(ch, style, para_has_cjk) {
            out.push(u16);
        }
        u16 += ch.len_utf16() as u32;
    }
    out
}

pub(super) fn char_grid_slot_advance(
    char_grid: CharGridSpec,
    base_ea_size_pt: f64,
    style: &ResolvedRunStyle,
) -> Option<f64> {
    let pitch = char_grid.char_pitch_pt(base_ea_size_pt)?;
    let run_em =
        f64::from(effective_run_font_size(style)) * (f64::from(style.horizontal_scale_pct) / 100.0);
    let slots = ((run_em - 0.01) / base_ea_size_pt.max(1.0)).ceil().max(1.0);
    Some(slots * pitch)
}
