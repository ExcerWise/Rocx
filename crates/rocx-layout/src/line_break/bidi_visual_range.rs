use super::{
    Arc, BTreeSet, BidiControlAtom, BidiInfo, BidiVisualRangeInput, BorderBox, BorderEdgeKind,
    BreakAtom, EmphasisMark, FontKey, FormattingMarkKind, GlyphSynthesis, HiddenAtom,
    InlineBreakKind, InlineSpacerBox, InlineSpacerKind, LayoutError, LegacyTextEffects, Level,
    LineAtom, LineBuildCtx, LineMarkCollector, PointMarkRef, PositionedRun, PositionedRunKind,
    Rect, ResolvedRunStyle, RgbColor, Script, SegByteTarget, SegmentOut, SoftHyphenAtom,
    SpacerMarkRef, SpanSlice, SubrunEmitSpec, TopLinePunctTargets, UnderlineStyle, VerticalAlign,
    VerticalLayoutMode, VerticalRunOrientation, VisualEntry, cjk_boundary_gap, emit_shaped_subruns,
    is_ea_opening_punct, next_immediate_text_atom, note_ref_run_style, note_separator_rule_width,
    resolve_char_run_orientation, resolve_note_ref_label, shape_slice, shape_slice_with_vertical,
    shift_drawing_box, shift_run_x, split_by_script, split_vertical_runs_in_slice,
};

pub(super) fn layout_visual_segment(
    ctx: &LineBuildCtx<'_>,
    atoms: &[LineAtom],
    start_x_rel: f64,
    out: &mut SegmentOut<'_>,
) -> Result<f64, LayoutError> {
    let mut seg_text = String::new();
    let mut targets: Vec<SegByteTarget<'_>> = Vec::new();
    let mut hiddens: Vec<&HiddenAtom> = Vec::new();
    let mut non_drawing_breaks: Vec<&BreakAtom> = Vec::new();
    let mut soft_hyphens: Vec<&SoftHyphenAtom> = Vec::new();
    let mut bidi_controls: Vec<&BidiControlAtom> = Vec::new();

    for atom in atoms {
        match atom {
            LineAtom::Text(txt) => {
                let bs = seg_text.len();
                seg_text.push_str(&txt.text);
                let be = seg_text.len();
                targets.push(SegByteTarget {
                    byte_start: bs,
                    byte_end: be,
                    entry: VisualEntry::Span(SpanSlice {
                        byte_start: bs,
                        utf16_start: txt.utf16_start,
                        utf16_len: txt.utf16_len,
                        style: &txt.style,
                        hyperlink: txt.hyperlink.as_ref(),
                        kind: txt.kind,
                        revision_decoration: txt.revision_decoration,
                    }),
                });
            }
            LineAtom::Drawing(d) => {
                let bs = seg_text.len();
                seg_text.push('\u{FFFC}');
                let be = seg_text.len();
                targets.push(SegByteTarget {
                    byte_start: bs,
                    byte_end: be,
                    entry: VisualEntry::Drawing(d),
                });
            }
            LineAtom::AttachmentCard(c) => {
                let bs = seg_text.len();
                seg_text.push('\u{FFFC}');
                let be = seg_text.len();
                targets.push(SegByteTarget {
                    byte_start: bs,
                    byte_end: be,
                    entry: VisualEntry::AttachmentCard(c),
                });
            }
            LineAtom::Math(m) => {
                let bs = seg_text.len();
                seg_text.push('\u{FFFC}');
                let be = seg_text.len();
                targets.push(SegByteTarget {
                    byte_start: bs,
                    byte_end: be,
                    entry: VisualEntry::Math(m),
                });
            }
            LineAtom::Ruby(rb) => {
                let bs = seg_text.len();
                seg_text.push('\u{FFFC}');
                let be = seg_text.len();
                targets.push(SegByteTarget {
                    byte_start: bs,
                    byte_end: be,
                    entry: VisualEntry::Ruby(rb),
                });
            }
            LineAtom::OrnamentGroup(og) => {
                let bs = seg_text.len();
                seg_text.push('\u{FFFC}');
                let be = seg_text.len();
                targets.push(SegByteTarget {
                    byte_start: bs,
                    byte_end: be,
                    entry: VisualEntry::OrnamentGroup(og),
                });
            }
            LineAtom::NoteRef(nr) => {
                let bs = seg_text.len();
                seg_text.push('\u{FFFC}');
                let be = seg_text.len();
                targets.push(SegByteTarget {
                    byte_start: bs,
                    byte_end: be,
                    entry: VisualEntry::NoteRef(nr),
                });
            }
            LineAtom::NoteSeparator(ns) => {
                let bs = seg_text.len();
                seg_text.push('\u{FFFC}');
                let be = seg_text.len();
                targets.push(SegByteTarget {
                    byte_start: bs,
                    byte_end: be,
                    entry: VisualEntry::NoteSeparator(ns),
                });
            }
            LineAtom::Hidden(h) => hiddens.push(h),
            LineAtom::Break(b) => non_drawing_breaks.push(b),
            LineAtom::SoftHyphen(sh) => soft_hyphens.push(sh),
            LineAtom::BidiControl(bc) => bidi_controls.push(bc),
            LineAtom::Tab(_) => {}
        }
    }

    let mut pen_x = start_x_rel;
    let initial_run_idx = out.runs.len();

    if !seg_text.is_empty() {
        let base_level = if ctx.para_style.bidi() {
            Level::rtl()
        } else {
            Level::ltr()
        };
        let bidi = BidiInfo::new(&seg_text, Some(base_level));
        if let Some(para_bidi) = bidi.paragraphs.first() {
            let (levels, visual_runs) = bidi.visual_runs(para_bidi, 0..seg_text.len());
            for vis_range in visual_runs {
                if vis_range.start >= vis_range.end {
                    continue;
                }
                let is_rtl = levels[vis_range.start].is_rtl();
                pen_x = emit_bidi_visual_range(
                    BidiVisualRangeInput {
                        ctx,
                        seg_text: &seg_text,
                        targets: &targets,
                        vis_range,
                        is_rtl,
                        pen_x,
                    },
                    out,
                )?;
            }
        }
    }

    let dummy_font_key = FontKey::from_font_bytes(&[], 0);
    for h in hiddens {
        let hx = resolve_hidden_x(&out.runs[initial_run_idx..], start_x_rel, h.utf16_start);
        out.runs.push(PositionedRun {
            part_id: ctx.part_id.clone(),
            paragraph_id: ctx.paragraph_id,
            utf16_start: h.utf16_start,
            utf16_len: h.utf16_len,
            is_rtl: ctx.para_style.bidi(),
            x_pt: hx,
            baseline_y_pt: 0.0,
            width_pt: 0.0,
            ascent_pt: 0.0,
            descent_pt: 0.0,
            font_key: dummy_font_key,
            font_size_pt: h.style.font_size_pt,
            synthesis: GlyphSynthesis::default(),
            color: h.style.color.unwrap_or(RgbColor::new(0, 0, 0)),
            underline: UnderlineStyle::None,
            underline_color: None,
            strike: false,
            double_strike: false,
            baseline_shift_pt: 0.0,
            vertical_align: VerticalAlign::Baseline,
            kind: PositionedRunKind::Hidden,
            revision_decoration: None,
            hyperlink_target: None,
            glyphs: Arc::from(Vec::new()),
            extras: None,
            vertical_orientation: rocx_fonts::VerticalRunOrientation::Horizontal,
            emphasis_mark: EmphasisMark::None,
            legacy_effects: LegacyTextEffects::default(),
        });
        out.spacers.push(InlineSpacerBox {
            part_id: ctx.part_id.clone(),
            paragraph_id: ctx.paragraph_id,
            node_id: h.node_id,
            utf16_start: h.utf16_start,
            utf16_len: h.utf16_len,
            is_rtl: ctx.para_style.bidi(),
            x_pt: hx,
            y_pt: 0.0,
            width_pt: 0.0,
            height_pt: ctx.empty_height_pt,
            kind: InlineSpacerKind::Hidden,
        });
    }

    for sh in soft_hyphens {
        let sx = resolve_hidden_x(&out.runs[initial_run_idx..], start_x_rel, sh.utf16_start);
        out.spacers.push(InlineSpacerBox {
            part_id: ctx.part_id.clone(),
            paragraph_id: ctx.paragraph_id,
            node_id: sh.node_id,
            utf16_start: sh.utf16_start,
            utf16_len: sh.utf16_len,
            is_rtl: ctx.para_style.bidi(),
            x_pt: sx,
            y_pt: 0.0,
            width_pt: 0.0,
            height_pt: ctx.empty_height_pt,
            kind: InlineSpacerKind::Hidden,
        });
    }

    for b in non_drawing_breaks {
        let sp_kind = match b.kind {
            InlineBreakKind::Line => InlineSpacerKind::LineBreak,
            InlineBreakKind::Page => InlineSpacerKind::PageBreak,
            InlineBreakKind::Column => InlineSpacerKind::ColumnBreak,
        };
        out.spacers.push(InlineSpacerBox {
            part_id: ctx.part_id.clone(),
            paragraph_id: ctx.paragraph_id,
            node_id: b.node_id,
            utf16_start: b.utf16_start,
            utf16_len: b.utf16_len,
            is_rtl: ctx.para_style.bidi(),
            x_pt: pen_x,
            y_pt: 0.0,
            width_pt: 0.0,
            height_pt: ctx.empty_height_pt,
            kind: sp_kind,
        });
        let mark_kind = match b.kind {
            InlineBreakKind::Line => Some(FormattingMarkKind::LineBreak),
            InlineBreakKind::Page => Some(FormattingMarkKind::PageBreak),
            InlineBreakKind::Column => None,
        };
        if let Some(kind) = mark_kind {
            out.marks.spacer_marks.push(SpacerMarkRef {
                spacer_idx: out.spacers.len() - 1,
                kind,
                font_size_pt: b.font_size_pt,
            });
        }
    }

    for bc in bidi_controls {
        let bx = resolve_hidden_x(&out.runs[initial_run_idx..], start_x_rel, bc.utf16_start);
        out.marks.point_marks.push(PointMarkRef {
            kind: FormattingMarkKind::BidiControl,
            x_pt: bx,
            font_size_pt: bc.font_size_pt,
        });
    }

    Ok(pen_x - start_x_rel)
}

pub(super) fn resolve_hidden_x(
    segment_runs: &[PositionedRun],
    start_x: f64,
    hidden_u16: u32,
) -> f64 {
    let mut best: Option<&PositionedRun> = None;
    for r in segment_runs {
        if r.kind == PositionedRunKind::Hidden {
            continue;
        }
        let r_end = r.utf16_start.saturating_add(r.utf16_len);
        if r_end <= hidden_u16 {
            let replace = match best {
                None => true,
                Some(prev) => r_end >= prev.utf16_start.saturating_add(prev.utf16_len),
            };
            if replace {
                best = Some(r);
            }
        }
    }
    match best {
        Some(r) if r.is_rtl => r.x_pt,
        Some(r) => r.x_pt + r.width_pt,
        None => start_x,
    }
}

pub(super) fn emit_bidi_visual_range(
    input: BidiVisualRangeInput<'_>,
    out: &mut SegmentOut<'_>,
) -> Result<f64, LayoutError> {
    let BidiVisualRangeInput {
        ctx,
        seg_text,
        targets,
        vis_range,
        is_rtl,
        mut pen_x,
    } = input;
    let mut overlapping: Vec<(usize, usize, &SegByteTarget<'_>)> = Vec::new();
    for t in targets {
        let ov_s = t.byte_start.max(vis_range.start);
        let ov_e = t.byte_end.min(vis_range.end);
        if ov_s < ov_e {
            overlapping.push((ov_s, ov_e, t));
        }
    }
    if is_rtl {
        overlapping.reverse();
    }

    let mut prev_char_and_style: Option<(char, &ResolvedRunStyle)> = None;
    for (ov_s, ov_e, t) in overlapping {
        match &t.entry {
            VisualEntry::Span(span) => {
                let full_slice = &seg_text[ov_s..ov_e];
                let pieces = split_slice_scripts_for_bidi(full_slice, is_rtl);
                let span_src_end = span.utf16_start.saturating_add(span.utf16_len);
                for (sub_rel, sub_text, script) in pieces {
                    let v_segments = if ctx.vertical_mode == VerticalLayoutMode::Horizontal {
                        vec![(0usize, sub_text, VerticalRunOrientation::Horizontal)]
                    } else {
                        split_vertical_runs_in_slice(
                            sub_text,
                            span.style,
                            script,
                            ctx.vertical_mode,
                            ctx.measurer,
                        )
                    };
                    for (v_rel, v_text, run_orient) in v_segments {
                        if let (Some((prev_ch, prev_style)), Some(first_ch)) =
                            (prev_char_and_style, v_text.chars().next())
                        {
                            pen_x += cjk_boundary_gap(
                                prev_ch,
                                prev_style,
                                first_ch,
                                span.style,
                                ctx.para_style,
                                ctx.compat,
                                ctx.char_grid.grid_type,
                            );
                        }
                        let abs_bs = ov_s + sub_rel + v_rel;
                        let prefix_u16 =
                            seg_text[span.byte_start..abs_bs].encode_utf16().count() as u32;
                        let text_u16 = v_text.encode_utf16().count() as u32;
                        let (sub_u16_start, source_utf16_len) =
                            if span.kind == PositionedRunKind::Text {
                                (span.utf16_start.saturating_add(prefix_u16), text_u16)
                            } else {
                                let start = span
                                    .utf16_start
                                    .saturating_add(prefix_u16)
                                    .min(span_src_end);
                                let rem = span_src_end.saturating_sub(start);
                                (start, text_u16.min(rem))
                            };
                        let shaped = shape_slice_with_vertical(
                            v_text,
                            span.style,
                            is_rtl,
                            script,
                            ctx.compat,
                            ctx.measurer,
                            run_orient.is_upright_vertical(),
                        )?;
                        let run_w = emit_shaped_subruns(
                            SubrunEmitSpec {
                                part_id: ctx.part_id,
                                paragraph_id: ctx.paragraph_id,
                                text: v_text,
                                utf16_start: sub_u16_start,
                                source_utf16_len,
                                is_rtl,
                                x_pt: pen_x,
                                style: span.style,
                                hyperlink: span.hyperlink,
                                kind: span.kind,
                                revision_decoration: span.revision_decoration,
                                para_style: ctx.para_style,
                                para_has_cjk: ctx.para_has_cjk,
                                compat: ctx.compat,
                                hyphenation: ctx.hyphenation,
                                char_grid: ctx.char_grid,
                                default_ea_font_size_pt: ctx.default_ea_font_size_pt,
                                vertical_orientation: run_orient,
                            },
                            &shaped,
                            out,
                        );
                        pen_x += run_w;
                        if let Some(last_ch) = v_text.chars().last() {
                            prev_char_and_style = Some((last_ch, span.style));
                        }
                    }
                }
            }
            VisualEntry::Drawing(d) => {
                prev_char_and_style = None;
                let kind = if let Some(res) = &d.resolved {
                    let mut db = res.drawing.clone();
                    shift_drawing_box(&mut db, res.box_offset_x_pt, res.box_offset_y_pt);
                    InlineSpacerKind::InlineDrawing(Some(Arc::new(db)))
                } else {
                    InlineSpacerKind::InlineDrawing(None)
                };
                out.spacers.push(InlineSpacerBox {
                    part_id: ctx.part_id.clone(),
                    paragraph_id: ctx.paragraph_id,
                    node_id: d.node_id,
                    utf16_start: d.utf16_start,
                    utf16_len: d.utf16_len,
                    is_rtl,
                    x_pt: pen_x,
                    y_pt: 0.0,
                    width_pt: d.width_pt,
                    height_pt: d.height_pt,
                    kind,
                });
                pen_x += d.width_pt;
            }
            VisualEntry::AttachmentCard(c) => {
                prev_char_and_style = None;
                let w = c.card.rect.width();
                let h = c.card.rect.height();
                out.spacers.push(InlineSpacerBox {
                    part_id: ctx.part_id.clone(),
                    paragraph_id: ctx.paragraph_id,
                    node_id: c.node_id,
                    utf16_start: c.utf16_start,
                    utf16_len: c.utf16_len,
                    is_rtl,
                    x_pt: pen_x,
                    y_pt: 0.0,
                    width_pt: w,
                    height_pt: h,
                    kind: InlineSpacerKind::AttachmentCard(Arc::clone(&c.card)),
                });
                pen_x += w;
            }
            VisualEntry::Math(m) => {
                prev_char_and_style = None;
                let w = m.math.rect.width();
                out.spacers.push(InlineSpacerBox {
                    part_id: ctx.part_id.clone(),
                    paragraph_id: ctx.paragraph_id,
                    node_id: m.node_id,
                    utf16_start: m.utf16_start,
                    utf16_len: m.utf16_len,
                    is_rtl,
                    x_pt: pen_x,
                    y_pt: 0.0,
                    width_pt: w,
                    height_pt: m.math.rect.height(),
                    kind: InlineSpacerKind::Equation(Some(Arc::new(m.math.clone()))),
                });
                pen_x += w;
            }
            VisualEntry::Ruby(rb) => {
                prev_char_and_style = None;
                let w = rb.ruby.inline_width_pt;
                out.spacers.push(InlineSpacerBox {
                    part_id: ctx.part_id.clone(),
                    paragraph_id: ctx.paragraph_id,
                    node_id: rb.node_id,
                    utf16_start: rb.utf16_start,
                    utf16_len: rb.utf16_len,
                    is_rtl,
                    x_pt: pen_x,
                    y_pt: 0.0,
                    width_pt: w,
                    height_pt: rb.ruby.ascent_pt + rb.ruby.descent_pt,
                    kind: InlineSpacerKind::Ruby(Some(Arc::new(rb.ruby.clone()))),
                });
                pen_x += w;
            }
            VisualEntry::OrnamentGroup(og) => {
                prev_char_and_style = None;
                for r in og.runs.iter() {
                    let mut r = r.clone();
                    shift_run_x(&mut r, pen_x);
                    out.runs.push(r);
                }
                pen_x += og.width_pt;
            }
            VisualEntry::NoteRef(nr) => {
                prev_char_and_style = None;
                let label = resolve_note_ref_label(nr, ctx.note_marks, ctx.active_note_id);
                let nr_style = note_ref_run_style(nr);
                let w = if label.is_empty() {
                    0.0
                } else {
                    let shaped = shape_slice(
                        &label,
                        &nr_style,
                        is_rtl,
                        Script::Latin,
                        ctx.compat,
                        ctx.measurer,
                    )?;
                    let mut dummy_spaces = BTreeSet::new();
                    let mut dummy_marks = LineMarkCollector::default();
                    let mut dummy_decimal: Option<f64> = None;
                    emit_shaped_subruns(
                        SubrunEmitSpec {
                            part_id: ctx.part_id,
                            paragraph_id: ctx.paragraph_id,
                            text: &label,
                            utf16_start: nr.utf16_start,
                            source_utf16_len: nr.utf16_len,
                            is_rtl,
                            x_pt: pen_x,
                            style: &nr_style,
                            hyperlink: nr.hyperlink.as_ref(),
                            kind: PositionedRunKind::Text,
                            revision_decoration: nr.revision_decoration,
                            para_style: ctx.para_style,
                            para_has_cjk: ctx.para_has_cjk,
                            compat: ctx.compat,
                            hyphenation: ctx.hyphenation,
                            char_grid: ctx.char_grid,
                            default_ea_font_size_pt: ctx.default_ea_font_size_pt,
                            vertical_orientation: if ctx.vertical_mode
                                == VerticalLayoutMode::Horizontal
                            {
                                VerticalRunOrientation::Horizontal
                            } else {
                                resolve_char_run_orientation('1', ctx.vertical_mode, false)
                            },
                        },
                        &shaped,
                        &mut SegmentOut {
                            runs: out.runs,
                            spacers: out.spacers,
                            shadings: out.shadings,
                            inline_borders: out.inline_borders,
                            word_space_glyphs: &mut dummy_spaces,
                            marks: &mut dummy_marks,
                            max_line_gap_pt: out.max_line_gap_pt,
                            first_decimal_x_pt: &mut dummy_decimal,
                        },
                    )
                };
                if !nr.is_note_ref_marker {
                    out.spacers.push(InlineSpacerBox {
                        part_id: ctx.part_id.clone(),
                        paragraph_id: ctx.paragraph_id,
                        node_id: nr.node_id,
                        utf16_start: nr.utf16_start,
                        utf16_len: nr.utf16_len,
                        is_rtl,
                        x_pt: pen_x,
                        y_pt: 0.0,
                        width_pt: w,
                        height_pt: ctx.empty_height_pt,
                        kind: InlineSpacerKind::NoteReference {
                            note_id: nr.note_id,
                            is_footnote: nr.is_footnote,
                        },
                    });
                }
                pen_x += w;
            }
            VisualEntry::NoteSeparator(ns) => {
                prev_char_and_style = None;
                let w = note_separator_rule_width(ctx.col_width, ns.is_continuation);
                out.inline_borders.push(BorderBox {
                    edge: BorderEdgeKind::NoteSeparator,
                    rect: Rect::new(pen_x, 0.0, pen_x + w, 0.5),
                    style_val: Arc::from("single"),
                    width_pt: 0.5,
                    color: ns.style.color.unwrap_or_else(|| RgbColor::new(0, 0, 0)),
                    shadow: false,
                });
                pen_x += w;
            }
        }
    }
    Ok(pen_x)
}

pub(super) fn split_slice_scripts_for_bidi(
    slice: &str,
    is_rtl: bool,
) -> Vec<(usize, &str, Script)> {
    let mut out: Vec<(usize, &str, Script)> = Vec::new();
    let mut offset = 0usize;
    for (sub_text, script) in split_by_script(slice) {
        let len = sub_text.len();
        if is_rtl {
            let trimmed_start = sub_text.trim_start_matches(' ');
            let lead_ws = len - trimmed_start.len();
            if lead_ws > 0 {
                out.push((offset, &sub_text[..lead_ws], Script::Common));
            }
            let core_trimmed = trimmed_start.trim_end_matches(' ');
            if !core_trimmed.is_empty() {
                out.push((offset + lead_ws, core_trimmed, script));
            }
            let trail_ws = trimmed_start.len() - core_trimmed.len();
            if trail_ws > 0 {
                out.push((
                    offset + lead_ws + core_trimmed.len(),
                    &trimmed_start[core_trimmed.len()..],
                    Script::Common,
                ));
            }
        } else {
            out.push((offset, sub_text, script));
        }
        offset += len;
    }
    if is_rtl {
        out.reverse();
    }
    out
}

pub(super) fn apply_top_line_punct_if_needed(
    ctx: &LineBuildCtx<'_>,
    seg_atoms: &[LineAtom],
    has_prefix_item: bool,
    targets: TopLinePunctTargets<'_>,
) -> f64 {
    if has_prefix_item
        || !ctx.para_style.top_line_punct()
        || ctx.para_style.bidi()
        || ctx.vertical_mode != VerticalLayoutMode::Horizontal
    {
        return 0.0;
    }
    let Some(first_txt) = next_immediate_text_atom(seg_atoms) else {
        return 0.0;
    };
    let Some(first_ch) = first_txt.text.chars().next() else {
        return 0.0;
    };
    if !is_ea_opening_punct(first_ch) {
        return 0.0;
    }
    let Some(first_run) = targets.runs.first_mut() else {
        return 0.0;
    };
    if first_run.kind != PositionedRunKind::Text || first_run.glyphs.is_empty() {
        return 0.0;
    }
    let compress = (f64::from(first_run.glyphs[0].advance_pt) * 0.5).max(0.0);
    if compress <= 0.0 {
        return 0.0;
    }
    let first_x0 = first_run.x_pt;
    let first_x1 = first_run.x_pt + first_run.width_pt;
    for g in Arc::make_mut(&mut first_run.glyphs) {
        g.x_pt -= compress as f32;
    }
    first_run.width_pt = (first_run.width_pt - compress).max(0.0);
    for r in targets.runs.iter_mut().skip(1) {
        shift_run_x(r, -compress);
    }
    for sp in targets.spacers.iter_mut() {
        sp.x_pt -= compress;
    }
    for pm in targets.point_marks.iter_mut() {
        pm.x_pt -= compress;
    }
    for sh in targets.shadings.iter_mut() {
        if sh.rect.x0 >= first_x1 - 1e-4 {
            sh.rect = Rect::new(
                sh.rect.x0 - compress,
                sh.rect.y0,
                sh.rect.x1 - compress,
                sh.rect.y1,
            );
        } else if (sh.rect.x0 - first_x0).abs() <= 1e-4 {
            sh.rect = Rect::new(
                sh.rect.x0,
                sh.rect.y0,
                (sh.rect.x1 - compress).max(sh.rect.x0),
                sh.rect.y1,
            );
        }
    }
    for b in targets.inline_borders.iter_mut() {
        if b.rect.x0 >= first_x1 - 1e-4 {
            b.rect = Rect::new(
                b.rect.x0 - compress,
                b.rect.y0,
                b.rect.x1 - compress,
                b.rect.y1,
            );
        } else if (b.rect.x0 - first_x0).abs() <= 1e-4 {
            b.rect = Rect::new(
                b.rect.x0,
                b.rect.y0,
                (b.rect.x1 - compress).max(b.rect.x0),
                b.rect.y1,
            );
        }
    }
    compress
}

pub(super) fn compute_subrun_glyph_advance_and_pos(
    g: &rocx_fonts::ShapedGlyph,
    shaped_vertical: bool,
    cur_origin: f64,
    fixed_em: Option<f64>,
    (is_ascii_space, is_word_space, balanced_space_target, ws_scale): (
        bool,
        bool,
        Option<f64>,
        Option<f64>,
    ),
) -> (f64, f64, f64) {
    if shaped_vertical {
        let adv = (-g.y_advance_pt).max(0.0);
        return (adv, cur_origin - g.y_offset_pt, g.x_offset_pt);
    }
    let mut adv = fixed_em.unwrap_or(g.x_advance_pt);
    if is_ascii_space && let Some(target) = balanced_space_target {
        adv = target;
    }
    if is_word_space && let Some(scale) = ws_scale {
        adv = (adv * scale).max(0.0);
    }
    (adv, cur_origin + g.x_offset_pt, g.y_offset_pt)
}
