use super::{
    Arc, BTreeSet, CompatibilityProfile, CompatibilityRule, DEFAULT_FONT_FAMILY, FontFallbackSpec,
    FormattingMarkBox, FormattingMarkKind, HyphenationSettings, InlineSpacerBox, InlineSpacerKind,
    LayoutError, LineAtom, LineBuildCtx, LineMarkCollector, ListMarkerAlign, ListMarkerImage,
    MAX_TABS_PER_LINE, NumberingSuffix, PositionedRun, PositionedRunKind, Rect, ResolvedListItem,
    ResolvedParagraphStyle, ResolvedPicBullet, ResolvedRunStyle, ResolvedTabStop, RunGlyphMarkRef,
    Script, SegmentBuffers, SegmentOut, ShapedRun, ShapingOptions, SpacerMarkRef, SubrunEmitSpec,
    TabAtom, TabStopAlignment, TabStopLeader, TabbedSegmentOut, TextAtom, TextMeasurer,
    UnderlineStyle, UnmappedBidiMarkRef, VerticalLayoutMode, VerticalRunOrientation,
    build_tab_leader, contains_rtl_char, effective_run_font_size, emit_shaped_subruns,
    layout_visual_segment, line_start_indent, next_tab_stop_rel, primary_family_for_script,
    resolve_char_run_orientation, shape_slice_with_vertical, shift_run_x, split_by_script,
};

pub(super) fn split_atoms_on_tabs(atoms: &[LineAtom]) -> Vec<(Option<TabAtom>, Vec<LineAtom>)> {
    let mut segments = Vec::new();
    let mut cur_tab: Option<TabAtom> = None;
    let mut cur_atoms = Vec::new();
    let mut tab_count = 0usize;

    for atom in atoms {
        if let LineAtom::Tab(tab) = atom
            && tab_count < MAX_TABS_PER_LINE
        {
            segments.push((cur_tab.take(), std::mem::take(&mut cur_atoms)));
            cur_tab = Some(tab.clone());
            tab_count += 1;
        } else {
            cur_atoms.push(atom.clone());
        }
    }
    segments.push((cur_tab, cur_atoms));
    segments
}

pub(super) fn resolve_tab_stop_for_atom(
    tab: &TabAtom,
    pen_rel: f64,
    ctx: &LineBuildCtx<'_>,
) -> ResolvedTabStop {
    let Some(ptab) = tab.positional else {
        return find_effective_tab_stop(
            pen_rel,
            ctx.para_style,
            ctx.default_tab_stop_pt,
            ctx.compat,
        );
    };
    let (ref_left, ref_right) = if ptab.relative_to_indent {
        let left = ctx.para_style.indent_left_pt;
        let right = (ctx.col_width - ctx.para_style.indent_right_pt).max(left);
        (left, right)
    } else {
        (0.0, ctx.col_width)
    };
    let position_pt = match ptab.alignment {
        TabStopAlignment::Left => ref_left,
        TabStopAlignment::Center => (ref_left + ref_right) * 0.5,
        TabStopAlignment::Right => ref_right,
        _ => ref_left,
    };
    ResolvedTabStop {
        position_pt,
        alignment: ptab.alignment,
        leader: ptab.leader,
    }
}

pub(super) fn find_effective_tab_stop(
    pen_rel: f64,
    para_style: &ResolvedParagraphStyle,
    default_tab_stop_pt: f64,
    compat: &CompatibilityProfile,
) -> ResolvedTabStop {
    let hang_stop = (para_style.indent_hanging_pt > 1e-6
        && !compat.applies(CompatibilityRule::NoTabHangInd)
        && para_style.indent_left_pt > pen_rel + 1e-6)
        .then_some(para_style.indent_left_pt);
    let custom_stop = para_style
        .tab_stops
        .iter()
        .find(|stop| {
            !matches!(
                stop.alignment,
                TabStopAlignment::Clear | TabStopAlignment::Bar
            ) && stop.position_pt > pen_rel + 1e-6
        })
        .copied();
    if let Some(hang_x) = hang_stop
        && custom_stop.is_none_or(|c| c.position_pt > hang_x + 1e-6)
    {
        return ResolvedTabStop {
            position_pt: hang_x,
            alignment: TabStopAlignment::Left,
            leader: TabStopLeader::None,
        };
    }
    if let Some(stop) = custom_stop {
        return stop;
    }
    let step = default_tab_stop_pt.max(6.0);
    let next_pos = ((pen_rel / step + 1e-9).floor() + 1.0) * step;
    ResolvedTabStop {
        position_pt: next_pos,
        alignment: TabStopAlignment::Left,
        leader: TabStopLeader::None,
    }
}

pub(super) fn push_tab_spacer_and_leader(
    ctx: &LineBuildCtx<'_>,
    tab: &TabAtom,
    stop: &ResolvedTabStop,
    gap_span: (f64, f64),
    out: &mut TabbedSegmentOut<'_>,
) -> Result<(), LayoutError> {
    let (gap_x0, gap_w) = gap_span;
    out.spacers.push(InlineSpacerBox {
        part_id: ctx.part_id.clone(),
        paragraph_id: ctx.paragraph_id,
        node_id: tab.node_id,
        utf16_start: tab.utf16_start,
        utf16_len: tab.utf16_len,
        is_rtl: ctx.para_style.bidi(),
        x_pt: gap_x0,
        y_pt: 0.0,
        width_pt: gap_w,
        height_pt: ctx.empty_height_pt,
        kind: InlineSpacerKind::Tab,
    });
    out.marks.spacer_marks.push(SpacerMarkRef {
        spacer_idx: out.spacers.len() - 1,
        kind: FormattingMarkKind::Tab,
        font_size_pt: effective_run_font_size(&tab.style),
    });
    if stop.leader != TabStopLeader::None
        && gap_w > 0.0
        && let Some(tl) = build_tab_leader(
            gap_x0,
            gap_w,
            stop.leader,
            &tab.style,
            ctx.compat,
            ctx.measurer,
        )?
    {
        out.tab_leaders.push(tl);
    }
    Ok(())
}

pub(super) fn merge_shifted_segment(
    mut seg: SegmentBuffers,
    shift: f64,
    out: &mut TabbedSegmentOut<'_>,
) {
    for r in &mut seg.runs {
        shift_run_x(r, shift);
    }
    for sp in &mut seg.spacers {
        sp.x_pt += shift;
    }
    for sh in &mut seg.shadings {
        sh.rect.x0 += shift;
        sh.rect.x1 += shift;
    }
    for ib in &mut seg.borders {
        ib.rect.x0 += shift;
        ib.rect.x1 += shift;
    }
    let run_base = out.runs.len();
    let spacer_base = out.spacers.len();
    for (r_i, g_i) in seg.spaces {
        out.word_space_glyphs.insert((run_base + r_i, g_i));
    }
    out.marks
        .merge_segment(seg.marks, run_base, spacer_base, shift);
    out.runs.extend(seg.runs);
    out.spacers.extend(seg.spacers);
    out.shadings.extend(seg.shadings);
    out.inline_borders.extend(seg.borders);
}

pub(super) fn layout_rtl_tabbed_segments(
    ctx: &LineBuildCtx<'_>,
    segments: &[(Option<TabAtom>, Vec<LineAtom>)],
    bounds: (f64, f64),
    pen_after_marker: f64,
    out: &mut TabbedSegmentOut<'_>,
) -> Result<bool, LayoutError> {
    let (start_rel, end_rel) = bounds;
    let mut logical_pen = (ctx.col_width - end_rel).max(0.0);
    if pen_after_marker > start_rel
        && let Some(marker_max) = out
            .runs
            .iter()
            .map(|r| r.x_pt + r.width_pt)
            .reduce(f64::max)
    {
        let dx = end_rel - marker_max;
        for r in out.runs.iter_mut() {
            shift_run_x(r, dx);
        }
        logical_pen += (pen_after_marker - start_rel).max(0.0);
    }

    let max_logical_end = (ctx.col_width - start_rel).max(0.0);
    let mut has_anchored_tab = false;
    for (tab_opt, seg_atoms) in segments.iter() {
        let mut seg = SegmentBuffers::default();
        let mut seg_decimal_x: Option<f64> = None;
        let seg_w = layout_visual_segment(
            ctx,
            seg_atoms,
            0.0,
            &mut SegmentOut {
                runs: &mut seg.runs,
                spacers: &mut seg.spacers,
                shadings: &mut seg.shadings,
                inline_borders: &mut seg.borders,
                word_space_glyphs: &mut seg.spaces,
                marks: &mut seg.marks,
                max_line_gap_pt: out.max_line_gap_pt,
                first_decimal_x_pt: &mut seg_decimal_x,
            },
        )?;
        if let Some(tab) = tab_opt {
            let stop = resolve_tab_stop_for_atom(tab, logical_pen, ctx);
            if tab.positional.is_some()
                || matches!(
                    stop.alignment,
                    TabStopAlignment::Center | TabStopAlignment::Right | TabStopAlignment::Decimal
                )
            {
                has_anchored_tab = true;
            }
            let stop_pos = if stop.alignment == TabStopAlignment::Right && tab.positional.is_none()
            {
                stop.position_pt.min(max_logical_end)
            } else {
                stop.position_pt
            };
            let seg_logical_start =
                align_tab_segment(logical_pen, stop_pos, stop.alignment, seg_w, seg_decimal_x);
            let gap_w = (seg_logical_start - logical_pen).max(0.0);
            let gap_x0 = ctx.col_width - seg_logical_start;
            push_tab_spacer_and_leader(ctx, tab, &stop, (gap_x0, gap_w), out)?;
            let shift = ctx.col_width - seg_logical_start - seg_w;
            merge_shifted_segment(seg, shift, out);
            logical_pen = seg_logical_start + seg_w;
        } else {
            let shift = ctx.col_width - logical_pen - seg_w;
            merge_shifted_segment(seg, shift, out);
            logical_pen += seg_w;
        }
    }
    Ok(has_anchored_tab)
}

pub(super) fn align_tab_segment(
    pen_rel: f64,
    stop_pos: f64,
    align: TabStopAlignment,
    seg_w: f64,
    seg_decimal_x: Option<f64>,
) -> f64 {
    match align {
        TabStopAlignment::Left
        | TabStopAlignment::Num
        | TabStopAlignment::Clear
        | TabStopAlignment::Bar => stop_pos.max(pen_rel),
        TabStopAlignment::Center => (stop_pos - seg_w * 0.5).max(pen_rel),
        TabStopAlignment::Right => (stop_pos - seg_w).max(pen_rel),
        TabStopAlignment::Decimal => {
            let dec_offset = seg_decimal_x.unwrap_or(seg_w);
            (stop_pos - dec_offset).max(pen_rel)
        }
    }
}

pub(super) fn strip_trailing_space_underline(atoms: &mut Vec<LineAtom>) {
    let mut i = atoms.len();
    while i > 0 {
        i -= 1;
        match &mut atoms[i] {
            LineAtom::Hidden(_)
            | LineAtom::Break(_)
            | LineAtom::SoftHyphen(_)
            | LineAtom::BidiControl(_) => continue,
            LineAtom::Tab(_)
            | LineAtom::Drawing(_)
            | LineAtom::AttachmentCard(_)
            | LineAtom::Math(_)
            | LineAtom::Ruby(_)
            | LineAtom::OrnamentGroup(_)
            | LineAtom::NoteRef(_)
            | LineAtom::NoteSeparator(_) => {
                break;
            }
            LineAtom::Text(txt) => {
                if txt.text.is_empty() {
                    continue;
                }
                let trimmed_len = txt.text.trim_end_matches(' ').len();
                if trimmed_len == txt.text.len() {
                    break;
                }
                if trimmed_len == 0 {
                    txt.style.underline = UnderlineStyle::None;
                    continue;
                }
                if txt.style.underline == UnderlineStyle::None {
                    break;
                }
                let head_str = txt.text[..trimmed_len].to_owned();
                let tail_str = txt.text[trimmed_len..].to_owned();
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
                let mut tail_style = txt.style.clone();
                tail_style.underline = UnderlineStyle::None;
                let tail = LineAtom::Text(TextAtom {
                    node_id: txt.node_id,
                    text: tail_str,
                    utf16_start: tail_start,
                    utf16_len: tail_len,
                    style: tail_style,
                    hyperlink: txt.hyperlink.clone(),
                    kind: txt.kind,
                    revision_decoration: txt.revision_decoration,
                });
                txt.text = head_str;
                txt.utf16_len = head_len;
                atoms.insert(i + 1, tail);
                break;
            }
        }
    }
}

pub(super) fn compute_pic_bullet_size_pt(
    pb: &ResolvedPicBullet,
    style: &ResolvedRunStyle,
) -> (f64, f64) {
    let font_size = f64::from(effective_run_font_size(style)).clamp(4.0, 144.0);
    match (pb.width_pt, pb.height_pt) {
        (Some(aw), Some(ah)) if aw > 0.0 && ah > 0.0 => {
            if ah > font_size * 1.5 || aw > font_size * 1.5 {
                let scale = (font_size / ah.max(aw)).min(1.0);
                ((aw * scale).max(1.0), (ah * scale).max(1.0))
            } else {
                (aw.max(1.0), ah.max(1.0))
            }
        }
        _ => (font_size, font_size),
    }
}

pub(super) fn compute_marker_pen_next(
    ctx: &LineBuildCtx<'_>,
    marker: &ResolvedListItem,
    start_rel: f64,
    w: f64,
) -> (f64, f64) {
    let style = &marker.marker_run_style;
    let x_pt = match marker.marker_align {
        ListMarkerAlign::Left => start_rel,
        ListMarkerAlign::Center => start_rel - w * 0.5,
        ListMarkerAlign::Right => start_rel - w,
    };
    let after_marker = x_pt + w;
    let logical_start = if ctx.para_style.bidi() {
        line_start_indent(ctx.para_style, 0)
    } else {
        start_rel
    };
    let logical_after = match marker.marker_align {
        ListMarkerAlign::Left => logical_start + w,
        ListMarkerAlign::Center => logical_start + w * 0.5,
        ListMarkerAlign::Right => logical_start,
    };
    let pen_next_logical = match marker.suffix {
        NumberingSuffix::Tab => {
            let explicit_tab = marker
                .explicit_numbering_tab_stop_pt
                .filter(|&pos| pos > logical_after + 1e-6);
            let indent_tab = (marker.uses_indent_tab_stop
                && ctx.para_style.indent_left_pt > logical_after + 1e-6)
                .then_some(ctx.para_style.indent_left_pt);
            match (explicit_tab, indent_tab) {
                (Some(a), Some(b)) => a.min(b),
                (Some(a), None) => a,
                (None, Some(b)) => b,
                (None, None) => {
                    next_tab_stop_rel(logical_after, ctx.para_style, ctx.default_tab_stop_pt)
                }
            }
        }
        NumberingSuffix::Space => {
            let fam = style.font_family.as_deref().unwrap_or(DEFAULT_FONT_FAMILY);
            let sw = measurer_space_pt(ctx.measurer, fam, style);
            logical_after + sw
        }
        NumberingSuffix::Nothing => logical_after,
    };
    let pen_next = if ctx.para_style.bidi() {
        start_rel + (pen_next_logical - logical_start).max(w)
    } else {
        pen_next_logical.max(after_marker)
    };
    (pen_next, x_pt)
}

pub(super) fn resolve_marker_vertical_orientation(
    ctx: &LineBuildCtx<'_>,
    marker_text: &str,
    marker_style: &ResolvedRunStyle,
    script: Script,
) -> VerticalRunOrientation {
    if ctx.vertical_mode == VerticalLayoutMode::Horizontal {
        return VerticalRunOrientation::Horizontal;
    }
    let ch = marker_text
        .chars()
        .find(|c| !c.is_whitespace())
        .unwrap_or('•');
    let has_vert = if rocx_fonts::uax50_vertical_orientation(ch)
        == rocx_fonts::VerticalOrientation::TransformedRotated
    {
        let size = effective_run_font_size(marker_style);
        let primary = primary_family_for_script(marker_style, script);
        let spec = FontFallbackSpec {
            ascii: marker_style.font_family.as_deref().or(Some(primary)),
            h_ansi: marker_style.font_family.as_deref().or(Some(primary)),
            east_asia: marker_style.font_family_east_asia.as_deref(),
            cs: marker_style.font_family_cs(),
            hint: None,
        };
        let mut opts = ShapingOptions {
            font_size_pt: f64::from(size),
            char_scale_pct: f64::from(marker_style.horizontal_scale_pct),
            tracking_pt: f64::from(marker_style.letter_spacing_pt),
            bold: marker_style.is_bold(),
            italic: marker_style.is_italic(),
            small_caps: marker_style.is_small_caps(),
            all_caps: marker_style.is_caps(),
            opentype: marker_style.opentype(),
            vertical: false,
            ..ShapingOptions::default()
        };
        if let Some(vars) = marker_style.variations() {
            opts.with_variations(vars.as_ref());
        }
        ctx.measurer.supports_vert_subst(ch, &spec, script, &opts)
    } else {
        false
    };
    resolve_char_run_orientation(ch, ctx.vertical_mode, has_vert)
}

pub(super) fn compute_list_marker_metrics(
    ctx: &LineBuildCtx<'_>,
    marker: &ResolvedListItem,
    start_rel: f64,
) -> Result<(f64, ShapedRun, f64, VerticalRunOrientation), LayoutError> {
    let style = &marker.marker_run_style;
    let is_rtl = ctx.para_style.bidi() && contains_rtl_char(&marker.marker_text);
    let script = split_by_script(&marker.marker_text)
        .first()
        .map_or(Script::Latin, |(_, s)| *s);
    let orient = resolve_marker_vertical_orientation(ctx, &marker.marker_text, style, script);
    let shaped = shape_slice_with_vertical(
        &marker.marker_text,
        style,
        is_rtl,
        script,
        ctx.compat,
        ctx.measurer,
        orient.is_upright_vertical(),
    )?;
    let adv = if shaped.is_vertical {
        shaped.vertical_advance_pt()
    } else {
        shaped.width_pt
    };
    let (pen_next, x_pt) = compute_marker_pen_next(ctx, marker, start_rel, adv);
    Ok((pen_next, shaped, x_pt, orient))
}

pub(super) fn emit_list_marker_on_line(
    ctx: &LineBuildCtx<'_>,
    marker: &ResolvedListItem,
    start_rel: f64,
    out_runs: &mut Vec<PositionedRun>,
    max_line_gap_pt: &mut f64,
) -> Result<(f64, Option<ListMarkerImage>), LayoutError> {
    if let Some(ref pb) = marker.pic_bullet {
        let (w, h) = compute_pic_bullet_size_pt(pb, &marker.marker_run_style);
        let (pen_next, x_pt) = compute_marker_pen_next(ctx, marker, start_rel, w);
        let img = ListMarkerImage {
            numbering_part_id: pb.numbering_part_id.clone(),
            rel_id: Arc::clone(&pb.rel_id),
            rect: Rect::new(x_pt, 0.0, x_pt + w, h),
        };
        return Ok((pen_next, Some(img)));
    }
    if marker.marker_text.is_empty() {
        return Ok((start_rel, None));
    }
    let style = &marker.marker_run_style;
    let is_rtl = ctx.para_style.bidi() && contains_rtl_char(&marker.marker_text);
    let (pen_next, shaped, x_pt, orient) = compute_list_marker_metrics(ctx, marker, start_rel)?;

    let mut dummy_sh = Vec::new();
    let mut dummy_bd = Vec::new();
    let mut dummy_spaces = BTreeSet::new();
    let mut dummy_marks = LineMarkCollector::default();
    let mut dummy_decimal: Option<f64> = None;
    emit_shaped_subruns(
        SubrunEmitSpec {
            part_id: ctx.part_id,
            paragraph_id: ctx.paragraph_id,
            text: &marker.marker_text,
            utf16_start: 0,
            source_utf16_len: 0,
            is_rtl,
            x_pt,
            style,
            hyperlink: None,
            kind: PositionedRunKind::ListMarker,
            revision_decoration: None,
            para_style: ctx.para_style,
            para_has_cjk: ctx.para_has_cjk,
            compat: ctx.compat,
            hyphenation: HyphenationSettings::default(),
            char_grid: ctx.char_grid,
            default_ea_font_size_pt: ctx.default_ea_font_size_pt,
            vertical_orientation: orient,
        },
        &shaped,
        &mut SegmentOut {
            runs: out_runs,
            spacers: &mut Vec::new(),
            shadings: &mut dummy_sh,
            inline_borders: &mut dummy_bd,
            word_space_glyphs: &mut dummy_spaces,
            marks: &mut dummy_marks,
            max_line_gap_pt,
            first_decimal_x_pt: &mut dummy_decimal,
        },
    );

    Ok((pen_next, None))
}

pub(super) fn measurer_space_pt(
    measurer: &dyn TextMeasurer,
    fam: &str,
    style: &ResolvedRunStyle,
) -> f64 {
    measurer.space_width_pt(fam, f64::from(effective_run_font_size(style)))
}

pub(super) fn push_glyph_formatting_marks(
    refs: &[RunGlyphMarkRef],
    runs: &[PositionedRun],
    out: &mut Vec<FormattingMarkBox>,
) {
    for m in refs {
        if let Some(r) = runs.get(m.run_idx)
            && let Some(g) = r.glyphs.get(m.glyph_idx)
        {
            let advance_pt = if m.kind == FormattingMarkKind::BidiControl {
                0.0
            } else {
                f64::from(g.advance_pt)
            };
            out.push(FormattingMarkBox {
                kind: m.kind,
                x_pt: f64::from(g.x_pt),
                baseline_y_pt: r.baseline_y_pt,
                font_size_pt: f64::from(r.font_size_pt),
                advance_pt,
            });
        }
    }
}

pub(super) fn push_unmapped_bidi_marks(
    refs: &[UnmappedBidiMarkRef],
    runs: &[PositionedRun],
    baseline_y_pt: f64,
    out: &mut Vec<FormattingMarkBox>,
) {
    for m in refs {
        if let Some(r) = runs.get(m.run_idx) {
            let x_pt = match m.fallback_glyph_idx.and_then(|gi| r.glyphs.get(gi)) {
                Some(g) if m.is_rtl => f64::from(g.x_pt) + f64::from(g.advance_pt),
                Some(g) => f64::from(g.x_pt),
                None if m.is_rtl => r.x_pt,
                None => r.x_pt + r.width_pt,
            };
            out.push(FormattingMarkBox {
                kind: FormattingMarkKind::BidiControl,
                x_pt,
                baseline_y_pt,
                font_size_pt: f64::from(m.font_size_pt),
                advance_pt: 0.0,
            });
        }
    }
}

pub(super) fn push_spacer_formatting_marks(
    refs: &[SpacerMarkRef],
    spacers: &[InlineSpacerBox],
    baseline_y_pt: f64,
    out: &mut Vec<FormattingMarkBox>,
) {
    for m in refs {
        if let Some(sp) = spacers.get(m.spacer_idx) {
            let advance_pt = if m.kind == FormattingMarkKind::Tab {
                sp.width_pt
            } else {
                0.0
            };
            out.push(FormattingMarkBox {
                kind: m.kind,
                x_pt: sp.x_pt,
                baseline_y_pt,
                font_size_pt: f64::from(m.font_size_pt),
                advance_pt,
            });
        }
    }
}
