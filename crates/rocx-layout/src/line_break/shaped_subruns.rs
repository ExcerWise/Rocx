use super::{
    Arc, BTreeSet, BorderBox, BorderEdgeKind, CompatibilityProfile, CompatibilityRule, DocGridType,
    FormattingMarkKind, GlyphPositionSlot, JustificationSlot, LEADER_GLYPH_CAP, LayoutError,
    LineAlignSpec, LineAlignTargets, LineAtom, LineBuildCtx, LineMarkCollector, OmmlParaAlign,
    ParagraphAlignment, ParagraphComposerMode, PointMarkRef, PositionedRun, PositionedRunExtras,
    PositionedRunKind, Rect, ResolvedParagraphStyle, ResolvedRunStyle, RgbColor, RunGlyphMarkRef,
    Script, SegmentOut, ShadingBox, ShadingKind, ShapedRun, SubrunEmitSpec, TabLeaderBox,
    TabStopLeader, TextMarkOffsets, TextMeasurer, UnderlineStyle, UnmappedBidiMarkRef,
    VerticalAlign, apply_justification_slots, balanced_space_width_pt, char_grid_slot_advance,
    cjk_boundary_gap, collect_cjk_grid_utf16_offsets, collect_eligible_word_spaces,
    collect_hangul_utf16_offsets, collect_space_utf16_offsets, compute_justified_space_extra,
    compute_subrun_glyph_advance_and_pos, desired_word_spacing_scale, effective_run_font_size,
    hangul_fixed_width_pt, is_bidi_control_char, justify_inter_glyph_runs, shape_slice,
    shift_line_horizontal_items, slot_orig_right_x, trimmed_line_content_max,
    trimmed_line_content_max_ignoring_trailing_tab, trimmed_line_content_min,
};

pub(super) fn emit_shaped_subruns(
    spec: SubrunEmitSpec<'_>,
    shaped: &ShapedRun,
    out: &mut SegmentOut<'_>,
) -> f64 {
    *out.max_line_gap_pt = out.max_line_gap_pt.max(shaped.line_gap_pt.max(0.0));
    let total_u16 = spec.text.encode_utf16().count() as u32;
    let size = effective_run_font_size(spec.style);
    let color = spec.style.color.unwrap_or(RgbColor::new(0, 0, 0));

    let spans = if shaped.font_spans.is_empty() {
        vec![rocx_fonts::ShapedFontSpan {
            glyph_start: 0,
            glyph_end: shaped.glyphs.len(),
            font_key: shaped.font_key,
            synthesis: shaped.synthesis,
        }]
    } else {
        shaped.font_spans.clone()
    };

    let mut sorted_clusters: Vec<u32> = shaped
        .glyphs
        .iter()
        .map(|g| spec.utf16_start.saturating_add(g.cluster_utf16))
        .collect();
    sorted_clusters.sort_unstable();
    sorted_clusters.dedup();
    let end_u16 = spec.utf16_start.saturating_add(total_u16);

    let ascii_space_u16 = collect_space_utf16_offsets(spec.text, false);
    let word_space_u16 = collect_space_utf16_offsets(spec.text, true);
    let char_grid_slot = if !shaped.is_vertical
        && spec.char_grid.grid_type.uses_char_grid()
        && spec.para_style.snap_to_grid()
        && spec.style.snap_to_grid()
    {
        let offs = collect_cjk_grid_utf16_offsets(spec.text, spec.style, spec.para_has_cjk);
        char_grid_slot_advance(spec.char_grid, spec.default_ea_font_size_pt, spec.style)
            .filter(|_| !offs.is_empty())
            .map(|s| (offs, s))
    } else {
        None
    };
    let hangul_fixed = if char_grid_slot.is_none()
        && spec
            .compat
            .applies(CompatibilityRule::DisplayHangulFixedWidth)
    {
        let offs = collect_hangul_utf16_offsets(spec.text);
        (!offs.is_empty()).then_some((offs, hangul_fixed_width_pt(spec.style)))
    } else {
        None
    };
    let mark_offsets = collect_text_mark_offsets(spec.text, spec.kind);
    let mut matched_bidis: BTreeSet<u32> = BTreeSet::new();
    let balanced_space_target =
        balanced_ascii_space_target_pt(spec.style, spec.para_has_cjk, spec.compat);
    let ws_scale = desired_word_spacing_scale(spec.para_style, spec.hyphenation);
    let internal_gaps = collect_internal_cjk_gaps(
        spec.text,
        spec.style,
        spec.para_style,
        spec.compat,
        spec.char_grid.grid_type,
    );
    let mut gap_cursor = 0usize;

    let dot_rel_u16 = memchr::memchr(b'.', spec.text.as_bytes())
        .map(|dot_byte| spec.text[..dot_byte].encode_utf16().count() as u32);
    let clamp_to_source = spec.kind != PositionedRunKind::Text;
    let src_start = spec.utf16_start;
    let src_end = spec.utf16_start.saturating_add(spec.source_utf16_len);

    let base_run_idx = out.runs.len();
    let mut cur_x = spec.x_pt;
    let span_count = spans.len();
    for (span_idx, span) in spans.into_iter().enumerate() {
        let gs = span.glyph_start.min(shaped.glyphs.len());
        let ge = span.glyph_end.min(shaped.glyphs.len());
        let mut span_glyphs = Vec::with_capacity(ge.saturating_sub(gs));
        let mut span_w = 0.0_f64;
        let mut min_u16 = u32::MAX;
        let mut max_u16_end = 0u32;
        let out_run_idx = out.runs.len();

        for g in &shaped.glyphs[gs..ge] {
            let rel_u16 = g.cluster_utf16;
            while gap_cursor < internal_gaps.len() && internal_gaps[gap_cursor].0 <= rel_u16 {
                let gap = internal_gaps[gap_cursor].1;
                if span_glyphs.is_empty() {
                    cur_x += gap;
                } else {
                    span_w += gap;
                }
                gap_cursor += 1;
            }
            let raw_c_u16 = spec.utf16_start.saturating_add(rel_u16);
            let raw_c_len = cluster_utf16_len(&sorted_clusters, raw_c_u16, end_u16);
            let (c_u16, c_len) = if clamp_to_source {
                let clamped_s = raw_c_u16.clamp(src_start, src_end);
                let max_len = src_end.saturating_sub(clamped_s).min(u32::from(u16::MAX)) as u16;
                (clamped_s, raw_c_len.min(max_len))
            } else {
                (raw_c_u16, raw_c_len)
            };
            min_u16 = min_u16.min(c_u16);
            max_u16_end = max_u16_end.max(c_u16.saturating_add(u32::from(c_len)));

            let is_ascii_space = ascii_space_u16.binary_search(&rel_u16).is_ok();
            let is_word_space = word_space_u16.binary_search(&rel_u16).is_ok();
            let fixed_em = char_grid_slot
                .as_ref()
                .and_then(|(offs, slot)| offs.binary_search(&rel_u16).ok().map(|_| *slot))
                .or_else(|| {
                    hangul_fixed
                        .as_ref()
                        .and_then(|(offs, em)| offs.binary_search(&rel_u16).ok().map(|_| *em))
                });
            let (adv, gx, gy) = compute_subrun_glyph_advance_and_pos(
                g,
                shaped.is_vertical,
                cur_x + span_w,
                fixed_em,
                (
                    is_ascii_space,
                    is_word_space,
                    balanced_space_target,
                    ws_scale,
                ),
            );
            if out.first_decimal_x_pt.is_none()
                && let Some(dot_u16) = dot_rel_u16
                && rel_u16 == dot_u16
            {
                *out.first_decimal_x_pt = Some(gx);
            }
            if is_word_space {
                out.word_space_glyphs
                    .insert((out_run_idx, span_glyphs.len()));
            }
            record_glyph_mark_if_any(
                &mark_offsets,
                rel_u16,
                out_run_idx,
                span_glyphs.len(),
                out.marks,
                &mut matched_bidis,
            );
            span_glyphs.push(GlyphPositionSlot {
                glyph_id: g.glyph_id,
                cluster_utf16: c_u16,
                x_pt: gx as f32,
                y_pt: gy as f32,
                advance_pt: adv as f32,
                utf16_len: c_len,
            });
            span_w += adv;
        }

        let (run_u16_s, run_u16_l) = if clamp_to_source {
            if min_u16 == u32::MAX {
                (src_start, spec.source_utf16_len)
            } else {
                let s = min_u16.clamp(src_start, src_end);
                let e = max_u16_end.clamp(s, src_end);
                (s, e.saturating_sub(s))
            }
        } else if min_u16 == u32::MAX {
            (spec.utf16_start, total_u16)
        } else {
            (min_u16, max_u16_end.saturating_sub(min_u16))
        };

        if span_glyphs.is_empty() && shaped.width_pt > 0.0 {
            span_w = shaped.width_pt;
        }
        if span_idx + 1 == span_count {
            while gap_cursor < internal_gaps.len() {
                span_w += internal_gaps[gap_cursor].1;
                gap_cursor += 1;
            }
        }

        if let Some(bg) = spec.style.shading_color {
            out.shadings.push(ShadingBox {
                rect: Rect::new(cur_x, 0.0, cur_x + span_w, 0.0),
                color: bg,
                kind: ShadingKind::Run,
                pattern: spec.style.shading_pattern,
            });
        }
        if let Some(hl) = spec.style.highlight.to_rgb() {
            out.shadings.push(ShadingBox {
                rect: Rect::new(cur_x, 0.0, cur_x + span_w, 0.0),
                color: hl,
                kind: ShadingKind::Highlight,
                pattern: None,
            });
        }
        if let Some(bdr) = spec.style.border() {
            out.inline_borders.push(BorderBox {
                edge: BorderEdgeKind::InlineRun,
                rect: Rect::new(cur_x, 0.0, cur_x + span_w, 0.0),
                style_val: Arc::clone(&bdr.val),
                width_pt: bdr.width_pt,
                color: bdr.color.unwrap_or(RgbColor::new(0, 0, 0)),
                shadow: bdr.shadow,
            });
        }

        let synthetic_text = if matches!(
            spec.kind,
            PositionedRunKind::ListMarker
                | PositionedRunKind::FieldResult
                | PositionedRunKind::SdtControl
        ) && !spec.text.is_empty()
        {
            Some(Arc::new(slice_text_for_glyphs(
                spec.text,
                &shaped.glyphs[gs..ge],
                span_idx,
                span_count,
            )))
        } else {
            None
        };

        out.runs.push(PositionedRun {
            part_id: spec.part_id.clone(),
            paragraph_id: spec.paragraph_id,
            utf16_start: run_u16_s,
            utf16_len: run_u16_l,
            is_rtl: spec.is_rtl,
            x_pt: cur_x,
            baseline_y_pt: 0.0,
            width_pt: span_w,
            ascent_pt: shaped.ascent_pt.max(f64::from(size) * 0.75),
            descent_pt: shaped.descent_pt.max(f64::from(size) * 0.2),
            font_key: span.font_key,
            font_size_pt: size,
            synthesis: span.synthesis,
            color,
            underline: spec.style.underline,
            underline_color: if spec.style.underline == UnderlineStyle::None {
                None
            } else {
                spec.style.underline_color()
            },
            strike: spec.style.is_strike(),
            double_strike: spec.style.is_double_strike(),
            baseline_shift_pt: compute_baseline_shift_pt(spec.style),
            vertical_align: spec.style.vertical_align,
            kind: spec.kind,
            revision_decoration: spec.revision_decoration,
            hyperlink_target: spec.hyperlink.map(|s| Arc::new(s.as_ref().to_owned())),
            glyphs: Arc::from(span_glyphs),
            extras: PositionedRunExtras::pack(
                spec.style.variations().map(|v| Arc::new(v.to_vec())),
                synthetic_text,
                spec.style.text_effects_arc(),
            ),
            vertical_orientation: spec.vertical_orientation,
            emphasis_mark: spec.style.emphasis_mark(),
            legacy_effects: spec.style.legacy_effects(),
        });
        cur_x += span_w;
    }

    record_unmapped_bidi_marks(
        &mark_offsets,
        &matched_bidis,
        out.runs,
        base_run_idx,
        &spec,
        out.marks,
    );

    cur_x - spec.x_pt
}

pub(super) fn slice_text_for_glyphs(
    text: &str,
    glyphs: &[rocx_fonts::ShapedGlyph],
    span_idx: usize,
    span_count: usize,
) -> String {
    if span_count <= 1 || glyphs.is_empty() {
        return text.to_owned();
    }
    let min_u16 = glyphs.iter().map(|g| g.cluster_utf16).min().unwrap_or(0);
    let max_u16 = glyphs.iter().map(|g| g.cluster_utf16).max().unwrap_or(0);
    let mut byte_start = text.len();
    let mut byte_end = 0usize;
    let mut u16_pos = 0u32;
    for (b_idx, ch) in text.char_indices() {
        let ch_end = b_idx + ch.len_utf8();
        if u16_pos >= min_u16 && u16_pos <= max_u16 {
            byte_start = byte_start.min(b_idx);
            byte_end = byte_end.max(ch_end);
        }
        u16_pos += ch.len_utf16() as u32;
    }
    if byte_start < byte_end {
        text[byte_start..byte_end].to_owned()
    } else if span_idx == 0 {
        text.to_owned()
    } else {
        String::new()
    }
}

pub(super) fn collect_text_mark_offsets(text: &str, kind: PositionedRunKind) -> TextMarkOffsets {
    if matches!(
        kind,
        PositionedRunKind::ListMarker
            | PositionedRunKind::Hidden
            | PositionedRunKind::SyntheticHyphen
    ) {
        return TextMarkOffsets::default();
    }
    let mut out = TextMarkOffsets::default();
    let mut u16 = 0u32;
    for ch in text.chars() {
        if ch == ' ' {
            out.spaces.push(u16);
        } else if ch == '\u{00A0}' {
            out.nbsps.push(u16);
        } else if is_bidi_control_char(ch) {
            out.bidis.push(u16);
        }
        u16 += ch.len_utf16() as u32;
    }
    out
}

pub(super) fn record_glyph_mark_if_any(
    offsets: &TextMarkOffsets,
    rel_u16: u32,
    run_idx: usize,
    glyph_idx: usize,
    marks: &mut LineMarkCollector,
    matched_bidis: &mut BTreeSet<u32>,
) {
    if offsets.spaces.binary_search(&rel_u16).is_ok() {
        marks.run_glyph_marks.push(RunGlyphMarkRef {
            run_idx,
            glyph_idx,
            kind: FormattingMarkKind::Space,
        });
    } else if offsets.nbsps.binary_search(&rel_u16).is_ok() {
        marks.run_glyph_marks.push(RunGlyphMarkRef {
            run_idx,
            glyph_idx,
            kind: FormattingMarkKind::NonBreakingSpace,
        });
    } else if offsets.bidis.binary_search(&rel_u16).is_ok() {
        matched_bidis.insert(rel_u16);
        marks.run_glyph_marks.push(RunGlyphMarkRef {
            run_idx,
            glyph_idx,
            kind: FormattingMarkKind::BidiControl,
        });
    }
}

pub(super) fn record_unmapped_bidi_marks(
    offsets: &TextMarkOffsets,
    matched_bidis: &BTreeSet<u32>,
    runs: &[PositionedRun],
    base_run_idx: usize,
    spec: &SubrunEmitSpec<'_>,
    marks: &mut LineMarkCollector,
) {
    let size = effective_run_font_size(spec.style);
    for &b_u16 in &offsets.bidis {
        if matched_bidis.contains(&b_u16) {
            continue;
        }
        let target_u16 = spec.utf16_start.saturating_add(b_u16);
        let mut anchor: Option<(usize, usize, u32)> = None;
        for (offset_idx, run) in runs[base_run_idx..].iter().enumerate() {
            for (g_idx, g) in run.glyphs.iter().enumerate() {
                if g.cluster_utf16 > target_u16
                    && anchor.is_none_or(|(_, _, best_c)| g.cluster_utf16 < best_c)
                {
                    anchor = Some((base_run_idx + offset_idx, g_idx, g.cluster_utf16));
                }
            }
        }
        if let Some((run_idx, glyph_idx, _)) = anchor {
            marks.unmapped_bidi_marks.push(UnmappedBidiMarkRef {
                run_idx,
                fallback_glyph_idx: Some(glyph_idx),
                is_rtl: spec.is_rtl,
                font_size_pt: size,
            });
        } else if runs.len() > base_run_idx {
            marks.unmapped_bidi_marks.push(UnmappedBidiMarkRef {
                run_idx: runs.len() - 1,
                fallback_glyph_idx: None,
                is_rtl: spec.is_rtl,
                font_size_pt: size,
            });
        } else {
            marks.point_marks.push(PointMarkRef {
                kind: FormattingMarkKind::BidiControl,
                x_pt: spec.x_pt,
                font_size_pt: size,
            });
        }
    }
}

pub(super) fn collect_internal_cjk_gaps(
    text: &str,
    style: &ResolvedRunStyle,
    para_style: &ResolvedParagraphStyle,
    compat: &CompatibilityProfile,
    doc_grid_type: DocGridType,
) -> Vec<(u32, f64)> {
    let mut gaps = Vec::new();
    let mut prev: Option<char> = None;
    let mut u16 = 0u32;
    for ch in text.chars() {
        if let Some(p) = prev {
            let g = cjk_boundary_gap(p, style, ch, style, para_style, compat, doc_grid_type);
            if g > 0.0 {
                gaps.push((u16, g));
            }
        }
        prev = Some(ch);
        u16 += ch.len_utf16() as u32;
    }
    gaps
}

pub(super) fn compute_baseline_shift_pt(style: &ResolvedRunStyle) -> f32 {
    let mut shift = style.baseline_shift_pt;
    let base = style.font_size_pt.max(1.0);
    match style.vertical_align {
        VerticalAlign::Superscript => shift += base * 0.35,
        VerticalAlign::Subscript => shift -= base * 0.2,
        VerticalAlign::Baseline => {}
    }
    shift
}

pub(super) fn balanced_ascii_space_target_pt(
    style: &ResolvedRunStyle,
    para_has_cjk: bool,
    compat: &CompatibilityProfile,
) -> Option<f64> {
    if !para_has_cjk || !compat.applies(CompatibilityRule::BalanceSingleByteDoubleByteWidth) {
        return None;
    }
    Some(balanced_space_width_pt(style).max(0.0))
}

pub(super) fn cjk_extra_width_only(
    text: &str,
    style: &ResolvedRunStyle,
    para_style: &ResolvedParagraphStyle,
    compat: &CompatibilityProfile,
    doc_grid_type: DocGridType,
) -> f64 {
    collect_internal_cjk_gaps(text, style, para_style, compat, doc_grid_type)
        .into_iter()
        .map(|(_, g)| g)
        .sum()
}

pub(super) fn cluster_utf16_len(sorted_clusters: &[u32], cluster: u32, end_u16: u32) -> u16 {
    let pos = sorted_clusters.partition_point(|&c| c <= cluster);
    let next = sorted_clusters.get(pos).copied().unwrap_or(end_u16);
    next.saturating_sub(cluster).max(1).min(u32::from(u16::MAX)) as u16
}

pub(super) fn shift_run_x(run: &mut PositionedRun, dx: f64) {
    run.x_pt += dx;
    for g in Arc::make_mut(&mut run.glyphs) {
        g.x_pt += dx as f32;
    }
}

pub(super) fn build_tab_leader(
    gap_start_pt: f64,
    gap_width_pt: f64,
    leader: TabStopLeader,
    style: &ResolvedRunStyle,
    compat: &CompatibilityProfile,
    measurer: &dyn TextMeasurer,
) -> Result<Option<TabLeaderBox>, LayoutError> {
    let leader_char = match leader {
        TabStopLeader::None => return Ok(None),
        TabStopLeader::Dot => '.',
        TabStopLeader::Hyphen => '-',
        TabStopLeader::Underscore | TabStopLeader::Heavy => '_',
        TabStopLeader::MiddleDot => '\u{00B7}',
    };
    let mut ch_buf = [0u8; 4];
    let ch_str = leader_char.encode_utf8(&mut ch_buf);
    let shaped = shape_slice(ch_str, style, false, Script::Latin, compat, measurer)?;
    let advance_pt = shaped.width_pt.max(1.5);
    let glyph_id = shaped.glyphs.first().map_or(0, |g| g.glyph_id);

    let first_x = ((gap_start_pt / advance_pt - 1e-9).ceil()) * advance_pt;
    let offset_pt = (first_x - gap_start_pt).max(0.0);
    let count = (((gap_width_pt - offset_pt) / advance_pt + 1e-9)
        .floor()
        .max(0.0) as usize)
        .min(LEADER_GLYPH_CAP);

    Ok(Some(TabLeaderBox {
        rect: Rect::new(gap_start_pt, 0.0, gap_start_pt + gap_width_pt, 0.0),
        baseline_y_pt: 0.0,
        leader,
        leader_char,
        offset_pt,
        advance_pt,
        glyph_count: count,
        font_key: shaped.font_key,
        font_size_pt: effective_run_font_size(style),
        synthesis: shaped.synthesis,
        glyph_id,
        color: style.color.unwrap_or(RgbColor::new(0, 0, 0)),
    }))
}

pub(crate) fn effective_line_alignment(para_style: &ResolvedParagraphStyle) -> ParagraphAlignment {
    if para_style.bidi() {
        match para_style.alignment {
            ParagraphAlignment::Left => ParagraphAlignment::Right,
            ParagraphAlignment::Right => ParagraphAlignment::Left,
            other => other,
        }
    } else {
        para_style.alignment
    }
}

pub(super) fn apply_post_segments_horizontal_alignment(
    ctx: &LineBuildCtx<'_>,
    atoms: &[LineAtom],
    flags: (bool, bool, bool, bool, bool),
    bounds: (f64, f64),
    word_space_glyphs: &BTreeSet<(usize, usize)>,
    targets: LineAlignTargets<'_>,
) {
    let (has_tabs, has_anchored_tab, is_last_line, ended_by_manual_break, ended_by_page_break) =
        flags;
    let (start_rel, end_rel) = bounds;
    let mut effective_align = effective_line_alignment(ctx.para_style);
    if let Some(d_align) = ctx.display_math_align
        && atoms
            .iter()
            .any(|a| matches!(a, LineAtom::Math(m) if m.is_display))
    {
        effective_align = match d_align {
            OmmlParaAlign::Left => ParagraphAlignment::Left,
            OmmlParaAlign::Center => ParagraphAlignment::Center,
            OmmlParaAlign::Right => ParagraphAlignment::Right,
        };
    }
    let align_tabbed_line = !has_anchored_tab
        && (is_word_justified(effective_align)
            || if ctx.para_style.bidi() {
                matches!(
                    effective_align,
                    ParagraphAlignment::Center | ParagraphAlignment::Left
                )
            } else {
                matches!(
                    effective_align,
                    ParagraphAlignment::Center | ParagraphAlignment::Right
                )
            });
    if !has_tabs || align_tabbed_line {
        apply_line_horizontal_alignment(
            LineAlignSpec {
                align: effective_align,
                is_rtl: ctx.para_style.bidi(),
                start_rel,
                end_rel,
                is_last_line,
                ended_by_manual_break,
                ended_by_page_break,
                unstretched_manual_breaks: ctx
                    .compat
                    .applies(CompatibilityRule::UnstretchedManualBreakLines),
                page_break_lines_stretch: ctx
                    .compat
                    .applies(CompatibilityRule::PageBreakLinesStretch),
                forget_last_tab_alignment: ctx
                    .compat
                    .applies(CompatibilityRule::ForgetLastTabAlignment),
                allow_justified_shrink: ctx.paragraph_composer == ParagraphComposerMode::MultiLine
                    && ctx.compat.applies(CompatibilityRule::JustifiedSpaceShrink),
                word_spacing: ctx.hyphenation.word_spacing,
            },
            word_space_glyphs,
            targets,
        );
    }
}

pub(super) const fn is_word_justified(align: ParagraphAlignment) -> bool {
    matches!(
        align,
        ParagraphAlignment::Both
            | ParagraphAlignment::LowKashida
            | ParagraphAlignment::MediumKashida
            | ParagraphAlignment::HighKashida
    )
}

pub(super) fn apply_line_horizontal_alignment(
    spec: LineAlignSpec,
    word_space_glyphs: &BTreeSet<(usize, usize)>,
    mut targets: LineAlignTargets<'_>,
) {
    let Some(content_max) = targets
        .runs
        .iter()
        .filter(|r| r.kind != PositionedRunKind::Hidden)
        .map(|r| r.x_pt + r.width_pt)
        .chain(targets.spacers.iter().map(|s| s.x_pt + s.width_pt))
        .chain(
            targets
                .inline_borders
                .iter()
                .filter(|b| b.edge == BorderEdgeKind::NoteSeparator)
                .map(|b| b.rect.x1),
        )
        .reduce(f64::max)
    else {
        return;
    };
    let content_w = (content_max - spec.start_rel).max(0.0);
    let avail_w = (spec.end_rel - spec.start_rel).max(0.0);
    let (align_min, align_max) = if spec.is_rtl {
        let trimmed_min =
            trimmed_line_content_min(targets.runs, targets.spacers, word_space_glyphs);
        (trimmed_min.unwrap_or(spec.start_rel), content_max)
    } else {
        let ignore_trailing_tab =
            spec.forget_last_tab_alignment && spec.align != ParagraphAlignment::Left;
        let trimmed_max = if ignore_trailing_tab {
            trimmed_line_content_max_ignoring_trailing_tab(
                targets.runs,
                targets.spacers,
                word_space_glyphs,
            )
        } else {
            trimmed_line_content_max(targets.runs, targets.spacers, word_space_glyphs)
        };
        (spec.start_rel, trimmed_max.unwrap_or(content_max))
    };
    let align_w = (align_max - align_min).max(0.0);
    let min_right_dx = (spec.start_rel - align_min).min(0.0);

    match spec.align {
        ParagraphAlignment::Left => {
            if spec.is_rtl {
                let left_trim = (align_min - spec.start_rel).max(0.0);
                if left_trim > 0.0 {
                    shift_line_horizontal_items(-left_trim, &mut targets);
                }
            }
        }
        ParagraphAlignment::Center => {
            let target_left = spec.start_rel + ((avail_w - align_w) * 0.5).max(0.0);
            let dx = target_left - align_min;
            shift_line_horizontal_items(dx, &mut targets);
        }
        ParagraphAlignment::Right => {
            let dx = (spec.end_rel - align_max).max(min_right_dx);
            shift_line_horizontal_items(dx, &mut targets);
        }
        ParagraphAlignment::Both
        | ParagraphAlignment::Distribute
        | ParagraphAlignment::LowKashida
        | ParagraphAlignment::MediumKashida
        | ParagraphAlignment::HighKashida
        | ParagraphAlignment::ThaiDistribute => {
            let align_unjustified_rtl = |targets: &mut LineAlignTargets<'_>| {
                if spec.is_rtl {
                    let dx = (spec.end_rel - align_max).max(min_right_dx);
                    shift_line_horizontal_items(dx, targets);
                }
            };
            if spec.is_last_line && is_word_justified(spec.align) {
                align_unjustified_rtl(&mut targets);
                return;
            }
            if spec.ended_by_page_break && !spec.page_break_lines_stretch {
                align_unjustified_rtl(&mut targets);
                return;
            }
            if spec.ended_by_manual_break && spec.unstretched_manual_breaks {
                align_unjustified_rtl(&mut targets);
                return;
            }
            if is_word_justified(spec.align) {
                let Some(collected) = collect_eligible_word_spaces(
                    &spec,
                    targets.runs,
                    targets.spacers,
                    word_space_glyphs,
                    content_max,
                ) else {
                    align_unjustified_rtl(&mut targets);
                    return;
                };
                let Some(extra) = compute_justified_space_extra(
                    &spec,
                    &collected.spaces,
                    targets.runs,
                    collected.effective_end,
                ) else {
                    align_unjustified_rtl(&mut targets);
                    return;
                };
                if collected.left_trim > 0.0 {
                    shift_line_horizontal_items(-collected.left_trim, &mut targets);
                }
                let per_space = extra / collected.spaces.len() as f64;
                let mut slots = Vec::with_capacity(collected.spaces.len());
                for (r_idx, g_idx) in collected.spaces {
                    let orig_right = slot_orig_right_x(&targets.runs[r_idx], g_idx);
                    slots.push(JustificationSlot {
                        run_idx: r_idx,
                        glyph_idx: g_idx,
                        orig_right_x: orig_right,
                        delta_x: per_space,
                    });
                }
                apply_justification_slots(&slots, &mut targets);
            } else {
                let extra = (avail_w - content_w).max(0.0);
                if extra <= 0.1 {
                    align_unjustified_rtl(&mut targets);
                    return;
                }
                justify_inter_glyph_runs(extra, &mut targets);
            }
        }
    }
}
