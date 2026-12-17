use super::{
    AUTO_HYPHEN_PENALTY, AnchoredZeroWidth, CONSECUTIVE_HYPHEN_PENALTY, ChunkSlice,
    ComposedLogicalLine, ComposerChunk, DpNodeState, DpPassOpt, FIT_EPS, FITNESS_JUMP_PENALTY,
    ForcedSegment, LINE_PENALTY, LineAtom, LineBuildCtx, MAX_COMPOSER_LOOKAHEAD,
    ORPHAN_LAST_LINE_PENALTY, OVERFULL_EMERGENCY_PENALTY, ParagraphAlignment, PositionedRunKind,
    SOFT_HYPHEN_PENALTY, SegmentComposeCfg, TIE_EPS, TextAtom, TokenizedSegment,
    TransitionDemeritsCtx, TransitionIn, ZeroWidthKind, cjk_boundary_gap,
};

pub(super) fn attach_zero_width_atoms(
    chunks: &mut [ComposerChunk],
    zw_atoms: Vec<AnchoredZeroWidth>,
) -> Vec<ZeroWidthKind> {
    if chunks.is_empty() {
        return zw_atoms.into_iter().map(|z| z.kind).collect();
    }
    let mut trailing = Vec::new();
    for zw in zw_atoms {
        let idx = chunks.partition_point(|c| c.scan_end <= zw.scan_pos);
        if idx < chunks.len() {
            chunks[idx].zw_prefix.push(zw.kind);
        } else if let Some(last) = chunks.last_mut() {
            last.zw_suffix.push(zw.kind);
        } else {
            trailing.push(zw.kind);
        }
    }
    trailing
}

pub(super) fn populate_cjk_gaps(ctx: &LineBuildCtx<'_>, chunks: &mut [ComposerChunk]) {
    for i in 0..chunks.len().saturating_sub(1) {
        if chunks[i].has_trailing_space {
            continue;
        }
        if let (Some((lc, ls)), Some((fc, fs))) = (
            chunks[i].last_char_style.as_ref(),
            chunks[i + 1].first_char_style.as_ref(),
        ) {
            chunks[i].gap_after = cjk_boundary_gap(
                *lc,
                ls,
                *fc,
                fs,
                ctx.para_style,
                ctx.compat,
                ctx.char_grid.grid_type,
            );
        }
    }
}

pub(super) fn build_prefix_sums(chunks: &[ComposerChunk]) -> (Vec<f64>, Vec<f64>) {
    let mut full = Vec::with_capacity(chunks.len() + 1);
    let mut space = Vec::with_capacity(chunks.len() + 1);
    full.push(0.0);
    space.push(0.0);
    for c in chunks {
        let prev_f = *full.last().unwrap_or(&0.0);
        let prev_s = *space.last().unwrap_or(&0.0);
        full.push(prev_f + c.full_width + c.gap_after);
        space.push(prev_s + c.total_spaces_w);
    }
    (full, space)
}

pub(super) fn hyphen_bucket_count(limit: u16) -> usize {
    if limit == 0 {
        2
    } else {
        usize::from(limit).min(50) + 1
    }
}

pub(super) fn state_index(fitness_class: u8, consec_hyphen: usize, buckets: usize) -> usize {
    usize::from(fitness_class.min(3)) * buckets + consec_hyphen.min(buckets - 1)
}

pub(super) fn state_parts(idx: usize, buckets: usize) -> (u8, usize) {
    ((idx / buckets) as u8, idx % buckets)
}

pub(super) fn fitness_class_for_ratio(r: f64) -> u8 {
    if r < -0.5 {
        0
    } else if r <= 0.5 {
        1
    } else if r <= 1.0 {
        2
    } else {
        3
    }
}

pub(super) fn compose_single_segment(
    seg: &ForcedSegment<'_>,
    tok: &TokenizedSegment,
    cfg: SegmentComposeCfg,
    out_lines: &mut Vec<ComposedLogicalLine>,
) -> bool {
    if tok.chunks.is_empty() {
        let mut atoms = Vec::with_capacity(tok.trailing_zw.len() + 1);
        for zw in &tok.trailing_zw {
            atoms.push(zw.clone().into_atom());
        }
        if let Some(brk) = seg.trailing_break {
            atoms.push(LineAtom::Break(brk.clone()));
        }
        out_lines.push((atoms, seg.ended_manual, seg.ended_page));
        return true;
    }

    let passes = [
        DpPassOpt {
            max_stretch_ratio: Some(2.5),
            ws_max_stretch_ratio: Some(1.0 + FIT_EPS),
            allow_forced_overfull: false,
        },
        DpPassOpt {
            max_stretch_ratio: Some(8.0),
            ws_max_stretch_ratio: Some(8.0),
            allow_forced_overfull: false,
        },
        DpPassOpt {
            max_stretch_ratio: None,
            ws_max_stretch_ratio: None,
            allow_forced_overfull: true,
        },
    ];

    for pass in passes {
        if let Some(ranges) = run_knuth_plass_dp(tok, cfg, pass) {
            emit_segment_lines(seg, tok, &ranges, out_lines);
            return true;
        }
    }
    false
}

pub(super) fn run_knuth_plass_dp(
    tok: &TokenizedSegment,
    cfg: SegmentComposeCfg,
    pass: DpPassOpt,
) -> Option<Vec<(usize, usize)>> {
    let n = tok.chunks.len();
    let buckets = hyphen_bucket_count(cfg.consecutive_hyphen_limit);
    let row_len = 4 * buckets;
    let mut dp: Vec<Vec<Option<DpNodeState>>> = vec![vec![None; row_len]; n + 1];
    dp[0][state_index(1, 0, buckets)] = Some(DpNodeState {
        cost: 0.0,
        prev_chunk: 0,
        prev_state: 0,
    });

    for i in 0..n {
        let avail = if cfg.is_first_segment && i == 0 {
            cfg.avail_line0
        } else {
            cfg.avail_subseq
        };
        let states_i = dp[i].clone();
        if states_i.iter().all(Option::is_none) {
            continue;
        }
        expand_node_transitions(tok, cfg, pass, avail, i, &states_i, &mut dp);
    }

    reconstruct_dp_ranges(&dp, n)
}

pub(super) fn expand_node_transitions(
    tok: &TokenizedSegment,
    cfg: SegmentComposeCfg,
    pass: DpPassOpt,
    avail: f64,
    i: usize,
    states_i: &[Option<DpNodeState>],
    dp: &mut [Vec<Option<DpNodeState>>],
) {
    let n = tok.chunks.len();
    let max_j = (i + MAX_COMPOSER_LOOKAHEAD).min(n);
    let buckets = hyphen_bucket_count(cfg.consecutive_hyphen_limit);

    let top_compress = if cfg.is_first_segment && i == 0 && cfg.has_list_marker {
        0.0
    } else {
        tok.chunks[i].leading_top_punct_compress_w
    };

    for (j_offset, dp_row) in dp[(i + 1)..=max_j].iter_mut().enumerate() {
        let j = i + 1 + j_offset;
        let base_content_w = (tok.content_width(i, j) - top_compress).max(0.0);
        let hang_punct = tok.chunks[j - 1].trailing_overflow_punct_w;
        let spaces_w = tok.spaces_width(i, j);
        let shrink_allowance = if cfg.word_spacing.enabled {
            let desired = f64::from(cfg.word_spacing.desired_pct.max(1));
            let min_p = f64::from(cfg.word_spacing.min_pct);
            (spaces_w * (1.0 - min_p / desired)).max(0.0)
        } else {
            spaces_w * 0.4
        };
        if j > i + 1 && base_content_w - hang_punct > avail + shrink_allowance + 1.0 {
            break;
        }
        let extra_hyphen_w = if j < n {
            tok.chunks[j - 1].auto_hyphen_width
        } else {
            0.0
        };
        let raw_content_w = base_content_w + extra_hyphen_w;
        let content_w = if hang_punct > 0.0
            && raw_content_w > avail
            && raw_content_w - hang_punct <= avail + FIT_EPS
        {
            avail
        } else {
            raw_content_w
        };

        for (prev_s_idx, prev_opt) in states_i.iter().enumerate() {
            let Some(prev_node) = prev_opt else {
                continue;
            };
            let Some((step_cost, next_fc, next_consec)) = eval_dp_transition(
                tok,
                cfg,
                pass,
                TransitionIn {
                    avail,
                    i,
                    j,
                    content_w,
                    spaces_w,
                    prev_state_idx: prev_s_idx,
                },
            ) else {
                continue;
            };
            let total_cost = prev_node.cost + step_cost;
            let next_s_idx = state_index(next_fc, next_consec, buckets);
            let slot = &mut dp_row[next_s_idx];
            if should_replace_dp_state(*slot, total_cost, i, prev_s_idx) {
                *slot = Some(DpNodeState {
                    cost: total_cost,
                    prev_chunk: i,
                    prev_state: prev_s_idx,
                });
            }
        }
    }
}

pub(super) fn should_replace_dp_state(
    existing: Option<DpNodeState>,
    new_cost: f64,
    new_prev_chunk: usize,
    new_prev_state: usize,
) -> bool {
    let Some(cur) = existing else {
        return true;
    };
    if new_cost < cur.cost - TIE_EPS {
        return true;
    }
    if (new_cost - cur.cost).abs() <= TIE_EPS {
        return (new_prev_chunk, new_prev_state) < (cur.prev_chunk, cur.prev_state);
    }
    false
}

pub(super) fn compute_next_consecutive_hyphens(
    cur_hyphen: bool,
    prev_consec: usize,
    consecutive_hyphen_limit: u16,
    allow_single_forced: bool,
) -> Option<usize> {
    if !cur_hyphen {
        return Some(0);
    }
    if consecutive_hyphen_limit == 0 {
        return Some(1);
    }
    let limit = usize::from(consecutive_hyphen_limit);
    if prev_consec >= limit && !allow_single_forced {
        return None;
    }
    Some((prev_consec + 1).min(limit))
}

pub(super) fn eval_transition_extra_demerits(
    tok: &TokenizedSegment,
    cfg: SegmentComposeCfg,
    tr: TransitionIn,
    dctx: TransitionDemeritsCtx,
) -> f64 {
    let n = tok.chunks.len();
    let mut extra = 0.0_f64;
    if dctx.cur_hyphen {
        let hyph_penalty = if !dctx.is_auto_hyphen {
            SOFT_HYPHEN_PENALTY
        } else if dctx.is_justified {
            AUTO_HYPHEN_PENALTY
        } else {
            AUTO_HYPHEN_PENALTY.max(cfg.hyphenation_zone_pt.powi(2))
        };
        extra += hyph_penalty;
        if dctx.prev_consec > 0 {
            extra += CONSECUTIVE_HYPHEN_PENALTY;
        }
    }
    if tr.i > 0
        && dctx.is_justified
        && (i16::from(dctx.prev_fc) - i16::from(dctx.cur_fc)).abs() >= 2
    {
        extra += FITNESS_JUMP_PENALTY;
    }
    let is_single_chunk = tr.j == tr.i + 1;
    if tr.j == n
        && tr.i > 0
        && is_single_chunk
        && !tok.chunks[tr.i].has_internal_space
        && tr.content_w < tr.avail * 0.25
    {
        extra += ORPHAN_LAST_LINE_PENALTY;
    }
    extra
}

pub(super) fn eval_dp_transition(
    tok: &TokenizedSegment,
    cfg: SegmentComposeCfg,
    pass: DpPassOpt,
    tr: TransitionIn,
) -> Option<(f64, u8, usize)> {
    let n = tok.chunks.len();
    let is_single_chunk = tr.j == tr.i + 1;
    let line_is_para_final = cfg.is_para_final_seg && tr.j == n;
    let line_is_unstretched_manual = !cfg.is_para_final_seg && tr.j == n && cfg.unstretched_manual;
    let is_justified = cfg.eff_align == ParagraphAlignment::Both
        && !line_is_para_final
        && !line_is_unstretched_manual;

    let (base_cost, cur_fc) = if is_justified {
        eval_justified_cost(
            tr.avail,
            tr.content_w,
            tr.spaces_w,
            is_single_chunk,
            cfg,
            pass,
        )?
    } else {
        eval_ragged_cost(
            tr.avail,
            tr.content_w,
            tr.j == n,
            is_single_chunk,
            pass.allow_forced_overfull,
        )?
    };

    let buckets = hyphen_bucket_count(cfg.consecutive_hyphen_limit);
    let (prev_fc, prev_consec) = state_parts(tr.prev_state_idx, buckets);
    let cur_hyphen = tr.j < n && tok.chunks[tr.j - 1].ends_with_hyphen;
    let is_auto_hyphen = tr.j < n && tok.chunks[tr.j - 1].auto_hyphen_width > 0.0;
    let next_consec = compute_next_consecutive_hyphens(
        cur_hyphen,
        prev_consec,
        cfg.consecutive_hyphen_limit,
        pass.allow_forced_overfull && is_single_chunk,
    )?;

    let extra = eval_transition_extra_demerits(
        tok,
        cfg,
        tr,
        TransitionDemeritsCtx {
            cur_hyphen,
            is_auto_hyphen,
            is_justified,
            prev_fc,
            cur_fc,
            prev_consec,
        },
    );
    Some((LINE_PENALTY + base_cost + extra, cur_fc, next_consec))
}

pub(super) fn compute_adjustment_ratio(
    avail: f64,
    content_w: f64,
    spaces_w: f64,
    cfg: SegmentComposeCfg,
) -> Option<(f64, bool)> {
    let slack = avail - content_w;
    if slack >= -FIT_EPS {
        if slack <= FIT_EPS {
            return Some((0.0, false));
        }
        if cfg.word_spacing.enabled {
            let desired_pct = f64::from(cfg.word_spacing.desired_pct.max(1));
            let base_w = spaces_w * (100.0 / desired_pct);
            let max_stretch =
                (base_w * (f64::from(cfg.word_spacing.max_pct) / 100.0) - spaces_w).max(0.0);
            let ratio = if max_stretch > FIT_EPS {
                slack / max_stretch
            } else {
                10.0
            };
            return Some((ratio, false));
        }
        let ratio = if spaces_w > FIT_EPS {
            slack / (spaces_w * 0.5)
        } else {
            10.0
        };
        return Some((ratio, false));
    }
    if cfg.word_spacing.enabled && spaces_w > FIT_EPS {
        let desired_pct = f64::from(cfg.word_spacing.desired_pct.max(1));
        let base_w = spaces_w * (100.0 / desired_pct);
        let max_shrink =
            (spaces_w - base_w * (f64::from(cfg.word_spacing.min_pct) / 100.0)).max(0.0);
        if max_shrink > FIT_EPS
            && (cfg.allow_shrink || cfg.word_spacing.min_pct < cfg.word_spacing.desired_pct)
        {
            let ratio = slack / max_shrink;
            if ratio >= -1.0 - FIT_EPS {
                return Some((ratio, true));
            }
        }
        return None;
    }
    if cfg.allow_shrink && spaces_w > FIT_EPS {
        let max_shrink = spaces_w / 3.0;
        let ratio = slack / max_shrink;
        if ratio >= -1.0 - FIT_EPS {
            return Some((ratio, true));
        }
    }
    None
}

pub(super) fn eval_justified_cost(
    avail: f64,
    content_w: f64,
    spaces_w: f64,
    is_single_chunk: bool,
    cfg: SegmentComposeCfg,
    pass: DpPassOpt,
) -> Option<(f64, u8)> {
    let Some((ratio, is_shrink)) = compute_adjustment_ratio(avail, content_w, spaces_w, cfg) else {
        if pass.allow_forced_overfull && is_single_chunk {
            return Some((
                OVERFULL_EMERGENCY_PENALTY + (content_w - avail).max(0.0).powi(2),
                0,
            ));
        }
        return None;
    };
    if is_shrink {
        let badness = 100.0 * ratio.abs().powi(3);
        return Some((badness, fitness_class_for_ratio(ratio)));
    }
    let effective_max_r = if cfg.word_spacing.enabled {
        pass.ws_max_stretch_ratio
    } else {
        pass.max_stretch_ratio
    };
    if !is_single_chunk && effective_max_r.is_some_and(|max_r| ratio > max_r) {
        return None;
    }
    let badness = 100.0 * ratio.min(20.0).powi(3);
    Some((badness, fitness_class_for_ratio(ratio)))
}

pub(super) fn eval_ragged_cost(
    avail: f64,
    content_w: f64,
    is_seg_last: bool,
    is_single_chunk: bool,
    allow_forced_overfull: bool,
) -> Option<(f64, u8)> {
    let slack = avail - content_w;
    if slack < -FIT_EPS {
        if allow_forced_overfull && is_single_chunk {
            return Some((OVERFULL_EMERGENCY_PENALTY + (-slack).powi(2), 1));
        }
        return None;
    }
    let cost = if is_seg_last {
        0.0
    } else {
        slack.max(0.0).powi(2)
    };
    Some((cost, 1))
}

pub(super) fn reconstruct_dp_ranges(
    dp: &[Vec<Option<DpNodeState>>],
    n: usize,
) -> Option<Vec<(usize, usize)>> {
    let mut best_s: Option<(usize, &DpNodeState)> = None;
    for (s_idx, node_opt) in dp[n].iter().enumerate() {
        let Some(node) = node_opt else {
            continue;
        };
        let replace = match best_s {
            None => true,
            Some((best_idx, best_node)) => {
                if node.cost < best_node.cost - TIE_EPS {
                    true
                } else if (node.cost - best_node.cost).abs() <= TIE_EPS {
                    (node.prev_chunk, s_idx) < (best_node.prev_chunk, best_idx)
                } else {
                    false
                }
            }
        };
        if replace {
            best_s = Some((s_idx, node));
        }
    }

    let (mut cur_s, _) = best_s?;
    let mut cur_j = n;
    let mut ranges = Vec::new();
    while cur_j > 0 {
        let node = dp[cur_j][cur_s]?;
        ranges.push((node.prev_chunk, cur_j));
        cur_j = node.prev_chunk;
        cur_s = node.prev_state;
    }
    ranges.reverse();
    Some(ranges)
}

pub(super) fn build_synthetic_hyphen_atom(line_atoms: &[LineAtom]) -> Option<TextAtom> {
    let last_txt = line_atoms.iter().rev().find_map(|a| match a {
        LineAtom::Text(t) => Some(t),
        _ => None,
    })?;
    Some(TextAtom {
        node_id: last_txt.node_id,
        text: "-".to_owned(),
        utf16_start: last_txt.utf16_start.saturating_add(last_txt.utf16_len),
        utf16_len: 0,
        style: last_txt.style.clone(),
        hyperlink: last_txt.hyperlink.clone(),
        kind: PositionedRunKind::SyntheticHyphen,
        revision_decoration: last_txt.revision_decoration,
    })
}

pub(super) fn emit_segment_lines(
    seg: &ForcedSegment<'_>,
    tok: &TokenizedSegment,
    ranges: &[(usize, usize)],
    out_lines: &mut Vec<ComposedLogicalLine>,
) {
    let last_line_idx = ranges.len().saturating_sub(1);
    for (line_pos, &(c_start, c_end)) in ranges.iter().enumerate() {
        let is_seg_last = line_pos == last_line_idx;
        let mut line_atoms = Vec::new();
        let mut open_text_span: Option<(usize, usize, usize)> = None;
        let line_chunk_count = c_end - c_start;

        for (offset, chunk) in tok.chunks[c_start..c_end].iter().enumerate() {
            for zw in &chunk.zw_prefix {
                flush_open_text_span(seg.atoms, &mut open_text_span, &mut line_atoms);
                line_atoms.push(zw.clone().into_atom());
            }
            for slice in &chunk.slices {
                emit_chunk_slice(seg.atoms, slice, &mut open_text_span, &mut line_atoms);
            }
            if !is_seg_last && offset + 1 == line_chunk_count && chunk.auto_hyphen_width > 0.0 {
                flush_open_text_span(seg.atoms, &mut open_text_span, &mut line_atoms);
                if let Some(syn) = build_synthetic_hyphen_atom(&line_atoms) {
                    line_atoms.push(LineAtom::Text(syn));
                }
            }
            for zw in &chunk.zw_suffix {
                flush_open_text_span(seg.atoms, &mut open_text_span, &mut line_atoms);
                line_atoms.push(zw.clone().into_atom());
            }
        }
        flush_open_text_span(seg.atoms, &mut open_text_span, &mut line_atoms);

        if is_seg_last {
            for zw in &tok.trailing_zw {
                line_atoms.push(zw.clone().into_atom());
            }
            if let Some(brk) = seg.trailing_break {
                line_atoms.push(LineAtom::Break(brk.clone()));
            }
            out_lines.push((line_atoms, seg.ended_manual, seg.ended_page));
        } else {
            out_lines.push((line_atoms, false, false));
        }
    }
}

pub(super) fn emit_chunk_slice(
    seg_atoms: &[LineAtom],
    slice: &ChunkSlice,
    open_text_span: &mut Option<(usize, usize, usize)>,
    out: &mut Vec<LineAtom>,
) {
    match slice {
        ChunkSlice::Text {
            orig_idx,
            byte_start,
            byte_end,
        } => {
            if let Some((prev_idx, prev_s, prev_e)) = *open_text_span
                && prev_idx == *orig_idx
                && prev_e == *byte_start
            {
                *open_text_span = Some((prev_idx, prev_s, *byte_end));
                return;
            }
            flush_open_text_span(seg_atoms, open_text_span, out);
            *open_text_span = Some((*orig_idx, *byte_start, *byte_end));
        }
        ChunkSlice::SoftHyphen(sh) => {
            flush_open_text_span(seg_atoms, open_text_span, out);
            out.push(LineAtom::SoftHyphen(sh.clone()));
        }
        ChunkSlice::Drawing(d) => {
            flush_open_text_span(seg_atoms, open_text_span, out);
            out.push(LineAtom::Drawing(d.clone()));
        }
        ChunkSlice::AttachmentCard(c) => {
            flush_open_text_span(seg_atoms, open_text_span, out);
            out.push(LineAtom::AttachmentCard(c.clone()));
        }
        ChunkSlice::Math(m) => {
            flush_open_text_span(seg_atoms, open_text_span, out);
            out.push(LineAtom::Math(m.clone()));
        }
        ChunkSlice::Ruby(r) => {
            flush_open_text_span(seg_atoms, open_text_span, out);
            out.push(LineAtom::Ruby(r.clone()));
        }
        ChunkSlice::OrnamentGroup(og) => {
            flush_open_text_span(seg_atoms, open_text_span, out);
            out.push(LineAtom::OrnamentGroup(og.clone()));
        }
        ChunkSlice::NoteRef(nr) => {
            flush_open_text_span(seg_atoms, open_text_span, out);
            out.push(LineAtom::NoteRef(nr.clone()));
        }
        ChunkSlice::NoteSeparator(ns) => {
            flush_open_text_span(seg_atoms, open_text_span, out);
            out.push(LineAtom::NoteSeparator(ns.clone()));
        }
    }
}

pub(super) fn flush_open_text_span(
    seg_atoms: &[LineAtom],
    open_text_span: &mut Option<(usize, usize, usize)>,
    out: &mut Vec<LineAtom>,
) {
    let Some((orig_idx, byte_start, byte_end)) = open_text_span.take() else {
        return;
    };
    let LineAtom::Text(orig) = &seg_atoms[orig_idx] else {
        return;
    };
    out.push(LineAtom::Text(slice_text_atom(orig, byte_start, byte_end)));
}

pub(super) fn slice_text_atom(orig: &TextAtom, byte_start: usize, byte_end: usize) -> TextAtom {
    if byte_start == 0 && byte_end == orig.text.len() {
        return orig.clone();
    }
    let sub = &orig.text[byte_start..byte_end];
    let prefix_u16 = orig.text[..byte_start].encode_utf16().count() as u32;
    let slice_u16 = sub.encode_utf16().count() as u32;
    let (utf16_start, utf16_len) = if orig.kind == PositionedRunKind::Text {
        (orig.utf16_start.saturating_add(prefix_u16), slice_u16)
    } else {
        let clamped_prefix = prefix_u16.min(orig.utf16_len);
        let rem = orig.utf16_len.saturating_sub(clamped_prefix);
        (
            orig.utf16_start.saturating_add(clamped_prefix),
            slice_u16.min(rem),
        )
    };
    TextAtom {
        node_id: orig.node_id,
        text: sub.to_owned(),
        utf16_start,
        utf16_len,
        style: orig.style.clone(),
        hyperlink: orig.hyperlink.clone(),
        kind: orig.kind,
        revision_decoration: orig.revision_decoration,
    }
}
