use super::{
    AnchoredZeroWidth, ChunkMeasureState, ChunkSlice, CompatibilityRule, ComposedLogicalLine,
    ComposerChunk, FIT_EPS, ForcedSegment, HyphenationWordOptions, InlineBreakKind, LanguageTag,
    LayoutError, LineAtom, LineBuildCtx, MAX_COMPOSER_ITEMS, ParagraphAlignment, PositionedRunKind,
    ResolvedRunStyle, ScanPiece, ScanUnit, SegmentComposeCfg, TextAtom, TokenizedSegment,
    VerticalLayoutMode, ZeroWidthKind, attach_zero_width_atoms, build_prefix_sums,
    cjk_boundary_gap, collect_text_break_candidates, compose_single_segment,
    effective_line_alignment, effective_run_font_size, extract_hyphenatable_word,
    initial_line0_cursor_offset, is_ea_opening_punct, is_ea_overflow_punct,
    is_overflow_punct_enabled, line_available_width, measure_text_advance, note_ref_run_style,
    note_separator_rule_width, populate_cjk_gaps, resolve_note_ref_label,
};

/// Optimal line breaks across a paragraph's inline atom slice when eligible.
///
/// Returns `Ok(None)` when multi-line composition falls back cleanly to greedy breaking
/// (tabs, drop caps, oversized item counts, unsupported alignments, or zero multi-line segments).
pub(crate) fn compose_atoms_multi_line(
    ctx: &LineBuildCtx<'_>,
    atoms: &[LineAtom],
) -> Result<Option<Vec<ComposedLogicalLine>>, LayoutError> {
    if !is_paragraph_eligible(ctx, atoms) {
        return Ok(None);
    }

    let eff_align = effective_line_alignment(ctx.para_style);
    let segments = split_forced_segments(atoms);
    if segments.is_empty() {
        return Ok(None);
    }

    let line0_offset = initial_line0_cursor_offset(ctx)?;
    let avail_line0 = (line_available_width(ctx, 0) - line0_offset).max(12.0);
    let avail_subseq = line_available_width(ctx, 1).max(12.0);
    let allow_shrink = ctx.compat.applies(CompatibilityRule::JustifiedSpaceShrink);
    let unstretched_manual = ctx
        .compat
        .applies(CompatibilityRule::UnstretchedManualBreakLines);

    let mut tokenized = Vec::with_capacity(segments.len());
    let mut has_multi_line_segment = false;
    let mut total_chunks = 0usize;

    for (seg_idx, seg) in segments.iter().enumerate() {
        let first_avail = if seg_idx == 0 {
            avail_line0
        } else {
            avail_subseq
        };
        let Some(tok) = tokenize_segment(ctx, seg, avail_subseq)? else {
            return Ok(None);
        };
        total_chunks += tok.chunks.len();
        if total_chunks > MAX_COMPOSER_ITEMS {
            return Ok(None);
        }
        if tok.total_trimmed_width() > first_avail + FIT_EPS {
            has_multi_line_segment = true;
        }
        tokenized.push(tok);
    }

    if !has_multi_line_segment {
        return Ok(None);
    }

    let word_spacing = ctx.hyphenation.word_spacing;
    let consecutive_hyphen_limit = ctx.hyphenation.consecutive_hyphen_limit;
    let hyphenation_zone_pt = f64::from(ctx.hyphenation.hyphenation_zone_twips) / 20.0;
    let seg_count = segments.len();
    let mut out_lines = Vec::new();
    for (seg_idx, (seg, tok)) in segments.iter().zip(tokenized.iter()).enumerate() {
        let cfg = SegmentComposeCfg {
            is_first_segment: seg_idx == 0,
            is_para_final_seg: seg_idx + 1 == seg_count,
            has_list_marker: ctx.marker.is_some(),
            avail_line0,
            avail_subseq,
            eff_align,
            allow_shrink,
            unstretched_manual,
            word_spacing,
            consecutive_hyphen_limit,
            hyphenation_zone_pt,
        };
        if !compose_single_segment(seg, tok, cfg, &mut out_lines) {
            return Ok(None);
        }
    }

    Ok(Some(out_lines))
}

pub(super) fn is_paragraph_eligible(ctx: &LineBuildCtx<'_>, atoms: &[LineAtom]) -> bool {
    if atoms.is_empty() || atoms.len() > MAX_COMPOSER_ITEMS {
        return false;
    }
    if ctx.para_style.drop_cap.is_some() {
        return false;
    }
    let eff_align = effective_line_alignment(ctx.para_style);
    if !matches!(
        eff_align,
        ParagraphAlignment::Left
            | ParagraphAlignment::Center
            | ParagraphAlignment::Right
            | ParagraphAlignment::Both
    ) {
        return false;
    }
    if ctx.display_math_align.is_some()
        && atoms
            .iter()
            .any(|a| matches!(a, LineAtom::Math(m) if m.is_display))
    {
        return false;
    }
    !atoms.iter().any(|a| matches!(a, LineAtom::Tab(_)))
}

pub(super) fn split_forced_segments(atoms: &[LineAtom]) -> Vec<ForcedSegment<'_>> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for (idx, atom) in atoms.iter().enumerate() {
        if let LineAtom::Break(brk) = atom {
            out.push(ForcedSegment {
                atoms: &atoms[start..idx],
                trailing_break: Some(brk),
                ended_manual: brk.kind == InlineBreakKind::Line,
                ended_page: brk.kind == InlineBreakKind::Page,
            });
            start = idx + 1;
        }
    }
    if start < atoms.len() {
        out.push(ForcedSegment {
            atoms: &atoms[start..],
            trailing_break: None,
            ended_manual: false,
            ended_page: false,
        });
    }
    out
}

pub(super) fn tokenize_segment(
    ctx: &LineBuildCtx<'_>,
    seg: &ForcedSegment<'_>,
    avail_subseq: f64,
) -> Result<Option<TokenizedSegment>, LayoutError> {
    let mut scan_str = String::new();
    let mut units = Vec::new();
    let mut zw_atoms = Vec::new();

    for (orig_idx, atom) in seg.atoms.iter().enumerate() {
        push_atom_to_scan(orig_idx, atom, &mut scan_str, &mut units, &mut zw_atoms);
    }

    if scan_str.is_empty() {
        return Ok(Some(TokenizedSegment {
            chunks: Vec::new(),
            prefix_full_w: vec![0.0],
            prefix_space_w: vec![0.0],
            trailing_zw: zw_atoms.into_iter().map(|z| z.kind).collect(),
        }));
    }

    let breaks = collect_break_boundaries(ctx, &scan_str, &units, seg.atoms);
    if breaks.len() > MAX_COMPOSER_ITEMS {
        return Ok(None);
    }

    let auto_hyphen_active =
        ctx.hyphenation.auto_hyphenation && !ctx.para_style.suppress_auto_hyphens();
    let mut chunks = Vec::with_capacity(breaks.len());
    let mut prev_b = 0usize;
    for next_b in breaks {
        if next_b <= prev_b {
            continue;
        }
        let slices = collect_span_slices(&units, prev_b, next_b);
        if auto_hyphen_active
            && let Some(sub_chunks) =
                try_hyphenate_chunk_slices(ctx, seg.atoms, &scan_str, (prev_b, next_b), &slices)?
        {
            for sub in sub_chunks {
                append_chunk_with_oversize_split(ctx, seg.atoms, sub, avail_subseq, &mut chunks)?;
            }
        } else {
            let built = build_chunk_from_slices(ctx, seg.atoms, prev_b, next_b, slices)?;
            append_chunk_with_oversize_split(ctx, seg.atoms, built, avail_subseq, &mut chunks)?;
        }
        if chunks.len() > MAX_COMPOSER_ITEMS {
            return Ok(None);
        }
        prev_b = next_b;
    }

    let trailing_zw = attach_zero_width_atoms(&mut chunks, zw_atoms);
    populate_cjk_gaps(ctx, &mut chunks);
    let (prefix_full_w, prefix_space_w) = build_prefix_sums(&chunks);

    Ok(Some(TokenizedSegment {
        chunks,
        prefix_full_w,
        prefix_space_w,
        trailing_zw,
    }))
}

pub(super) fn push_atom_to_scan(
    orig_idx: usize,
    atom: &LineAtom,
    scan_str: &mut String,
    units: &mut Vec<ScanUnit>,
    zw_atoms: &mut Vec<AnchoredZeroWidth>,
) {
    let scan_start = scan_str.len();
    match atom {
        LineAtom::Text(txt) if txt.text.is_empty() => {
            zw_atoms.push(AnchoredZeroWidth {
                scan_pos: scan_start,
                kind: ZeroWidthKind::EmptyText(txt.clone()),
            });
        }
        LineAtom::Text(txt) => {
            scan_str.push_str(&txt.text);
            units.push(ScanUnit {
                scan_start,
                scan_end: scan_str.len(),
                piece: ScanPiece::Text { orig_idx },
            });
        }
        LineAtom::Hidden(h) => {
            zw_atoms.push(AnchoredZeroWidth {
                scan_pos: scan_start,
                kind: ZeroWidthKind::Hidden(h.clone()),
            });
        }
        LineAtom::BidiControl(b) => {
            zw_atoms.push(AnchoredZeroWidth {
                scan_pos: scan_start,
                kind: ZeroWidthKind::BidiControl(b.clone()),
            });
        }
        LineAtom::SoftHyphen(sh) => {
            scan_str.push('\u{00AD}');
            units.push(ScanUnit {
                scan_start,
                scan_end: scan_str.len(),
                piece: ScanPiece::SoftHyphen(sh.clone()),
            });
        }
        LineAtom::Drawing(d) => {
            scan_str.push('\u{FFFC}');
            units.push(ScanUnit {
                scan_start,
                scan_end: scan_str.len(),
                piece: ScanPiece::Drawing(d.clone()),
            });
        }
        LineAtom::AttachmentCard(card) => {
            scan_str.push('\u{FFFC}');
            units.push(ScanUnit {
                scan_start,
                scan_end: scan_str.len(),
                piece: ScanPiece::AttachmentCard(card.clone()),
            });
        }
        LineAtom::Math(m) => {
            scan_str.push('\u{FFFC}');
            units.push(ScanUnit {
                scan_start,
                scan_end: scan_str.len(),
                piece: ScanPiece::Math(m.clone()),
            });
        }
        LineAtom::Ruby(r) => {
            scan_str.push('\u{FFFC}');
            units.push(ScanUnit {
                scan_start,
                scan_end: scan_str.len(),
                piece: ScanPiece::Ruby(r.clone()),
            });
        }
        LineAtom::OrnamentGroup(og) => {
            scan_str.push('\u{FFFC}');
            units.push(ScanUnit {
                scan_start,
                scan_end: scan_str.len(),
                piece: ScanPiece::OrnamentGroup(og.clone()),
            });
        }
        LineAtom::NoteRef(nr) => {
            scan_str.push('\u{FFFC}');
            units.push(ScanUnit {
                scan_start,
                scan_end: scan_str.len(),
                piece: ScanPiece::NoteRef(nr.clone()),
            });
        }
        LineAtom::NoteSeparator(ns) => {
            scan_str.push('\u{FFFC}');
            units.push(ScanUnit {
                scan_start,
                scan_end: scan_str.len(),
                piece: ScanPiece::NoteSeparator(ns.clone()),
            });
        }
        LineAtom::Tab(_) | LineAtom::Break(_) => {}
    }
}

pub(super) fn style_at_scan_byte<'a>(
    ctx: &'a LineBuildCtx<'a>,
    units: &[ScanUnit],
    seg_atoms: &'a [LineAtom],
    byte_idx: usize,
) -> &'a ResolvedRunStyle {
    let idx = units.partition_point(|u| u.scan_end <= byte_idx);
    if let Some(unit) = units.get(idx)
        && unit.scan_start <= byte_idx
        && let ScanPiece::Text { orig_idx } = unit.piece
        && let LineAtom::Text(txt) = &seg_atoms[orig_idx]
    {
        return &txt.style;
    }
    &ctx.para_style.default_run_style
}

pub(super) fn collect_break_boundaries(
    ctx: &LineBuildCtx<'_>,
    scan_str: &str,
    units: &[ScanUnit],
    seg_atoms: &[LineAtom],
) -> Vec<usize> {
    let mut out = collect_text_break_candidates(ctx, scan_str, |byte_idx| {
        style_at_scan_byte(ctx, units, seg_atoms, byte_idx)
    });
    if out.last().copied() != Some(scan_str.len()) {
        out.push(scan_str.len());
    }
    out
}

pub(super) fn collect_span_slices(
    units: &[ScanUnit],
    span_start: usize,
    span_end: usize,
) -> Vec<ChunkSlice> {
    let mut slices = Vec::new();
    for u in units {
        if u.scan_end <= span_start {
            continue;
        }
        if u.scan_start >= span_end {
            break;
        }
        match &u.piece {
            ScanPiece::Text { orig_idx } => {
                let b0 = span_start.saturating_sub(u.scan_start);
                let b1 = span_end.min(u.scan_end) - u.scan_start;
                if b0 < b1 {
                    slices.push(ChunkSlice::Text {
                        orig_idx: *orig_idx,
                        byte_start: b0,
                        byte_end: b1,
                    });
                }
            }
            ScanPiece::SoftHyphen(sh) => slices.push(ChunkSlice::SoftHyphen(sh.clone())),
            ScanPiece::Drawing(d) => slices.push(ChunkSlice::Drawing(d.clone())),
            ScanPiece::AttachmentCard(c) => slices.push(ChunkSlice::AttachmentCard(c.clone())),
            ScanPiece::Math(m) => slices.push(ChunkSlice::Math(m.clone())),
            ScanPiece::Ruby(r) => slices.push(ChunkSlice::Ruby(r.clone())),
            ScanPiece::OrnamentGroup(og) => slices.push(ChunkSlice::OrnamentGroup(og.clone())),
            ScanPiece::NoteRef(nr) => slices.push(ChunkSlice::NoteRef(nr.clone())),
            ScanPiece::NoteSeparator(ns) => slices.push(ChunkSlice::NoteSeparator(ns.clone())),
        }
    }
    slices
}

pub(super) fn try_hyphenate_chunk_slices(
    ctx: &LineBuildCtx<'_>,
    seg_atoms: &[LineAtom],
    scan_str: &str,
    scan_range: (usize, usize),
    slices: &[ChunkSlice],
) -> Result<Option<Vec<ComposerChunk>>, LayoutError> {
    let [
        ChunkSlice::Text {
            orig_idx,
            byte_start,
            byte_end,
        },
    ] = slices
    else {
        return Ok(None);
    };
    let LineAtom::Text(orig_txt) = &seg_atoms[*orig_idx] else {
        return Ok(None);
    };
    if orig_txt.kind != PositionedRunKind::Text {
        return Ok(None);
    }
    let (prev_b, _next_b) = scan_range;
    if *byte_start == 0
        && prev_b > 0
        && scan_str[..prev_b]
            .chars()
            .next_back()
            .is_some_and(char::is_alphabetic)
    {
        return Ok(None);
    }
    let chunk_text = &orig_txt.text[*byte_start..*byte_end];
    let Some((word_rel_start, word)) = extract_hyphenatable_word(chunk_text) else {
        return Ok(None);
    };
    let lang_tag = LanguageTag::from_ooxml(orig_txt.style.lang.as_deref());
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

    let hyphen_w = measure_text_advance(ctx, "-", &orig_txt.style)?;
    let mut split_points: Vec<usize> = splits
        .into_iter()
        .map(|rel| *byte_start + word_rel_start + rel)
        .filter(|&abs_b| abs_b > *byte_start && abs_b < *byte_end)
        .collect();
    split_points.dedup();
    if split_points.is_empty() {
        return Ok(None);
    }

    let mut out = Vec::with_capacity(split_points.len() + 1);
    let mut sub_start = *byte_start;
    let mut scan_cursor = prev_b;
    for sub_end in split_points {
        let span_len = sub_end - sub_start;
        let mut chunk = build_chunk_from_slices(
            ctx,
            seg_atoms,
            scan_cursor,
            scan_cursor + span_len,
            vec![ChunkSlice::Text {
                orig_idx: *orig_idx,
                byte_start: sub_start,
                byte_end: sub_end,
            }],
        )?;
        if !orig_txt.text[..sub_end].ends_with('-') {
            chunk.auto_hyphen_width = hyphen_w;
            chunk.ends_with_hyphen = true;
        }
        out.push(chunk);
        scan_cursor += span_len;
        sub_start = sub_end;
    }
    let tail_len = *byte_end - sub_start;
    let tail_chunk = build_chunk_from_slices(
        ctx,
        seg_atoms,
        scan_cursor,
        scan_cursor + tail_len,
        vec![ChunkSlice::Text {
            orig_idx: *orig_idx,
            byte_start: sub_start,
            byte_end: *byte_end,
        }],
    )?;
    out.push(tail_chunk);
    Ok(Some(out))
}

pub(super) fn append_chunk_with_oversize_split(
    ctx: &LineBuildCtx<'_>,
    seg_atoms: &[LineAtom],
    chunk: ComposerChunk,
    avail_subseq: f64,
    out: &mut Vec<ComposerChunk>,
) -> Result<(), LayoutError> {
    if chunk.trimmed_width <= avail_subseq + FIT_EPS || chunk.slices.len() != 1 {
        out.push(chunk);
        return Ok(());
    }
    let Some(&ChunkSlice::Text {
        orig_idx,
        byte_start,
        byte_end,
    }) = chunk.slices.first()
    else {
        out.push(chunk);
        return Ok(());
    };
    let LineAtom::Text(orig_txt) = &seg_atoms[orig_idx] else {
        out.push(chunk);
        return Ok(());
    };

    let trailing_auto_w = chunk.auto_hyphen_width;
    let mut cur_b = byte_start;
    let mut scan_cursor = chunk.scan_start;
    while cur_b < byte_end {
        if out.len() > MAX_COMPOSER_ITEMS {
            return Ok(());
        }
        let next_b = find_char_prefix_end(ctx, orig_txt, cur_b, byte_end, avail_subseq)?;
        let span_len = next_b - cur_b;
        let sub_slice = vec![ChunkSlice::Text {
            orig_idx,
            byte_start: cur_b,
            byte_end: next_b,
        }];
        let mut sub_chunk = build_chunk_from_slices(
            ctx,
            seg_atoms,
            scan_cursor,
            scan_cursor + span_len,
            sub_slice,
        )?;
        if next_b == byte_end && trailing_auto_w > 0.0 {
            sub_chunk.auto_hyphen_width = trailing_auto_w;
            sub_chunk.ends_with_hyphen = true;
        }
        out.push(sub_chunk);
        scan_cursor += span_len;
        cur_b = next_b;
    }
    Ok(())
}

pub(super) fn find_char_prefix_end(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
    start: usize,
    end: usize,
    max_w: f64,
) -> Result<usize, LayoutError> {
    let seg = &txt.text[start..end];
    let mut best = seg
        .char_indices()
        .nth(1)
        .map_or(end, |(offset, _)| start + offset);
    for (offset, _) in seg.char_indices().skip(1) {
        let candidate_end = start + offset;
        let w = measure_text_advance(ctx, &txt.text[start..candidate_end], &txt.style)?;
        if w > max_w + FIT_EPS {
            break;
        }
        best = candidate_end;
    }
    Ok(best)
}

pub(super) fn build_chunk_from_slices(
    ctx: &LineBuildCtx<'_>,
    seg_atoms: &[LineAtom],
    scan_start: usize,
    scan_end: usize,
    slices: Vec<ChunkSlice>,
) -> Result<ComposerChunk, LayoutError> {
    let mut state = ChunkMeasureState::default();
    let last_slice_idx = slices.len().saturating_sub(1);

    for (idx, slice) in slices.iter().enumerate() {
        let is_last = idx == last_slice_idx;
        measure_chunk_slice(ctx, seg_atoms, slice, is_last, &mut state)?;
    }

    let leading_top_punct_compress_w = if !state.has_leading_non_text
        && ctx.para_style.top_line_punct()
        && !ctx.para_style.bidi()
        && ctx.vertical_mode == VerticalLayoutMode::Horizontal
        && let Some((first_ch, ref st)) = state.first_char_style
        && is_ea_opening_punct(first_ch)
    {
        let mut buf = [0u8; 4];
        (measure_text_advance(ctx, first_ch.encode_utf8(&mut buf), st)? * 0.5).max(0.0)
    } else {
        0.0
    };
    let trailing_overflow_punct_w = if is_overflow_punct_enabled(ctx)
        && !state.has_trailing_space
        && let Some((last_ch, ref st)) = state.last_char_style
        && is_ea_overflow_punct(last_ch)
    {
        let mut buf = [0u8; 4];
        let w = measure_text_advance(ctx, last_ch.encode_utf8(&mut buf), st)?;
        let max_hang = f64::from(effective_run_font_size(st)) * 1.05;
        if w <= max_hang + FIT_EPS {
            w.max(0.0)
        } else {
            0.0
        }
    } else {
        0.0
    };

    Ok(ComposerChunk {
        scan_start,
        scan_end,
        slices,
        zw_prefix: Vec::new(),
        zw_suffix: Vec::new(),
        trimmed_width: state.trimmed_w,
        full_width: state.full_w,
        gap_after: 0.0,
        total_spaces_w: state.total_spaces_w,
        internal_spaces_w: state.internal_spaces_w,
        has_internal_space: state.has_internal_space,
        ends_with_hyphen: state.ends_with_hyphen,
        auto_hyphen_width: 0.0,
        first_char_style: state.first_char_style,
        last_char_style: state.last_char_style,
        has_trailing_space: state.has_trailing_space,
        leading_top_punct_compress_w,
        trailing_overflow_punct_w,
    })
}

pub(super) fn measure_chunk_slice(
    ctx: &LineBuildCtx<'_>,
    seg_atoms: &[LineAtom],
    slice: &ChunkSlice,
    is_last: bool,
    state: &mut ChunkMeasureState,
) -> Result<(), LayoutError> {
    match slice {
        ChunkSlice::Text {
            orig_idx,
            byte_start,
            byte_end,
        } => {
            let LineAtom::Text(txt) = &seg_atoms[*orig_idx] else {
                return Ok(());
            };
            let sub = &txt.text[*byte_start..*byte_end];
            measure_text_slice(ctx, sub, &txt.style, is_last, state)
        }
        ChunkSlice::Drawing(d) => {
            if state.first_char_style.is_none() {
                state.has_leading_non_text = true;
            }
            state.full_w += d.width_pt;
            state.trimmed_w = state.full_w;
            state.prev_text_end = None;
            state.last_char_style = None;
            state.ends_with_hyphen = false;
            state.has_trailing_space = false;
            Ok(())
        }
        ChunkSlice::AttachmentCard(c) => {
            if state.first_char_style.is_none() {
                state.has_leading_non_text = true;
            }
            state.full_w += c.card.rect.width();
            state.trimmed_w = state.full_w;
            state.prev_text_end = None;
            state.last_char_style = None;
            state.ends_with_hyphen = false;
            state.has_trailing_space = false;
            Ok(())
        }
        ChunkSlice::Math(m) => {
            if state.first_char_style.is_none() {
                state.has_leading_non_text = true;
            }
            state.full_w += m.math.rect.width();
            state.trimmed_w = state.full_w;
            state.prev_text_end = None;
            state.last_char_style = None;
            state.ends_with_hyphen = false;
            state.has_trailing_space = false;
            Ok(())
        }
        ChunkSlice::Ruby(r) => {
            if state.first_char_style.is_none() {
                state.has_leading_non_text = true;
            }
            state.full_w += r.ruby.inline_width_pt;
            state.trimmed_w = state.full_w;
            state.prev_text_end = None;
            state.last_char_style = None;
            state.ends_with_hyphen = false;
            state.has_trailing_space = false;
            Ok(())
        }
        ChunkSlice::OrnamentGroup(og) => {
            if state.first_char_style.is_none() {
                state.has_leading_non_text = true;
            }
            state.full_w += og.width_pt;
            state.trimmed_w = state.full_w;
            state.prev_text_end = None;
            state.last_char_style = None;
            state.ends_with_hyphen = false;
            state.has_trailing_space = false;
            Ok(())
        }
        ChunkSlice::NoteRef(nr) => {
            if state.first_char_style.is_none() {
                state.has_leading_non_text = true;
            }
            let label = resolve_note_ref_label(nr, ctx.note_marks, ctx.active_note_id);
            let nr_style = note_ref_run_style(nr);
            if !label.is_empty() {
                state.full_w += measure_text_advance(ctx, &label, &nr_style)?;
            }
            state.trimmed_w = state.full_w;
            state.prev_text_end = None;
            state.last_char_style = None;
            state.ends_with_hyphen = false;
            state.has_trailing_space = false;
            Ok(())
        }
        ChunkSlice::NoteSeparator(ns) => {
            if state.first_char_style.is_none() {
                state.has_leading_non_text = true;
            }
            state.full_w += note_separator_rule_width(ctx.col_width, ns.is_continuation);
            state.trimmed_w = state.full_w;
            state.prev_text_end = None;
            state.last_char_style = None;
            state.ends_with_hyphen = false;
            state.has_trailing_space = false;
            Ok(())
        }
        ChunkSlice::SoftHyphen(_) => {
            if is_last {
                state.ends_with_hyphen = true;
                state.has_trailing_space = false;
            }
            Ok(())
        }
    }
}

pub(super) fn measure_text_slice(
    ctx: &LineBuildCtx<'_>,
    sub: &str,
    style: &ResolvedRunStyle,
    is_last: bool,
    state: &mut ChunkMeasureState,
) -> Result<(), LayoutError> {
    let gap = state
        .prev_text_end
        .as_ref()
        .and_then(|(pc, ps)| {
            sub.chars().next().map(|fc| {
                cjk_boundary_gap(
                    *pc,
                    ps,
                    fc,
                    style,
                    ctx.para_style,
                    ctx.compat,
                    ctx.char_grid.grid_type,
                )
            })
        })
        .unwrap_or(0.0);
    if state.first_char_style.is_none()
        && let Some(first_ch) = sub.chars().next()
    {
        state.first_char_style = Some((first_ch, style.clone()));
    }

    let full_piece_w = measure_text_advance(ctx, sub, style)?;
    let trimmed_sub = if ctx.compat.applies(CompatibilityRule::WrapTrailSpaces) {
        sub
    } else {
        sub.trim_end_matches(' ')
    };
    let trailing_spaces = sub.len() - trimmed_sub.len();
    let trimmed_piece_w = if trailing_spaces == 0 {
        full_piece_w
    } else if trimmed_sub.is_empty() {
        0.0
    } else {
        measure_text_advance(ctx, trimmed_sub, style)?
    };
    let trailing_space_w = (full_piece_w - trimmed_piece_w).max(0.0);

    let int_space_count = trimmed_sub.bytes().filter(|&b| b == b' ').count();
    let int_space_w = if int_space_count > 0 {
        state.has_internal_space = true;
        measure_text_advance(ctx, " ", style)? * int_space_count as f64
    } else {
        0.0
    };

    if is_last && trailing_spaces > 0 {
        state.trimmed_w = if trimmed_sub.is_empty() {
            state.trimmed_w
        } else {
            state.full_w + gap + trimmed_piece_w
        };
        state.internal_spaces_w += int_space_w;
        state.has_trailing_space = true;
        state.ends_with_hyphen = false;
    } else {
        state.trimmed_w = state.full_w + gap + full_piece_w;
        state.internal_spaces_w += int_space_w + trailing_space_w;
        state.has_trailing_space = false;
        if trailing_spaces > 0 {
            state.has_internal_space = true;
        }
        if is_last {
            state.ends_with_hyphen = sub.ends_with(['-', '\u{00AD}', '\u{2010}']);
        }
    }

    state.full_w += gap + full_piece_w;
    state.total_spaces_w += int_space_w + trailing_space_w;
    if let Some(last_ch) = sub.chars().last() {
        state.prev_text_end = Some((last_ch, style.clone()));
        state.last_char_style = Some((last_ch, style.clone()));
    }
    Ok(())
}
