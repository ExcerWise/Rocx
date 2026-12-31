use super::{
    Arc, AuthorColorIndex, BTreeSet, BorderBox, BorderEdgeKind, CompatibilityProfile,
    CompatibilityRule, DEFAULT_FONT_FAMILY, DocGridType, InlineSpacerBox, InlineSpacerKind,
    LayoutError, LineAlignTargets, LineAtom, LineBox, LineBuildCtx, LineMarkCollector,
    ListMarkerImage, ParagraphAlignment, PositionedLanguageSpan, PositionedRun, PositionedRunKind,
    Rect, ResolvedParagraphStyle, ResolvedRunStyle, RgbColor, Script, SegmentBuffers, SegmentOut,
    ShadingBox, ShapedRun, SingleLineBounds, TabLeaderBox, TabStopAlignment, TabbedSegmentOut,
    TopLinePunctTargets, VerticalLayoutMode, VerticalRunOrientation, align_tab_segment,
    apply_post_segments_horizontal_alignment, apply_top_line_punct_if_needed,
    authored_average_width_styled, balanced_ascii_space_target_pt, char_grid_slot_advance,
    char_script, cjk_extra_width_only, collect_cjk_grid_utf16_offsets,
    collect_hangul_utf16_offsets, collect_space_utf16_offsets, compute_line_vertical_metrics,
    desired_word_spacing_scale, desired_ws_text_delta, effective_line_alignment,
    effective_run_font_size, emit_list_marker_on_line, hangul_fixed_width_pt, is_east_asian_script,
    layout_rtl_tabbed_segments, layout_visual_segment, line_horizontal_bounds,
    line_visual_horizontal_bounds, measurer_space_pt, merge_shifted_segment,
    orient_ruby_box_vertical, push_tab_spacer_and_leader, resolve_tab_stop_for_atom,
    run_aligned_baseline_y, shift_attachment_card, shift_drawing_box, shift_math_layout_box,
    split_atoms_on_tabs, strip_trailing_space_underline,
};

pub(super) fn apply_cjk_and_space_adjustments(
    ctx: &LineBuildCtx<'_>,
    text: &str,
    shaped: &ShapedRun,
    style: &ResolvedRunStyle,
) -> f64 {
    let base_w = shaped.width_pt;
    let mut delta = 0.0_f64;

    let char_grid_slot = if ctx.is_char_grid_active(style) {
        let offs = collect_cjk_grid_utf16_offsets(text, style, ctx.para_has_cjk);
        let slot = char_grid_slot_advance(ctx.char_grid, ctx.default_ea_font_size_pt, style);
        slot.filter(|_| !offs.is_empty()).map(|s| (offs, s))
    } else {
        None
    };
    if let Some((ref grid_u16, slot_w)) = char_grid_slot {
        if !shaped.glyphs.is_empty() {
            for g in &shaped.glyphs {
                if grid_u16.binary_search(&g.cluster_utf16).is_ok() {
                    delta += slot_w - g.x_advance_pt;
                }
            }
        } else {
            delta += grid_u16.len() as f64 * slot_w - base_w;
        }
    } else if ctx
        .compat
        .applies(CompatibilityRule::DisplayHangulFixedWidth)
    {
        let hangul_u16 = collect_hangul_utf16_offsets(text);
        if !hangul_u16.is_empty() {
            let em_w = hangul_fixed_width_pt(style);
            if !shaped.glyphs.is_empty() {
                for g in &shaped.glyphs {
                    if hangul_u16.binary_search(&g.cluster_utf16).is_ok() {
                        delta += em_w - g.x_advance_pt;
                    }
                }
            } else {
                delta += hangul_u16.len() as f64 * em_w - base_w;
            }
        }
    }

    let balanced_target = balanced_ascii_space_target_pt(style, ctx.para_has_cjk, ctx.compat);
    if let Some(target) = balanced_target {
        if !shaped.glyphs.is_empty() {
            let ascii_space_u16 = collect_space_utf16_offsets(text, false);
            for g in &shaped.glyphs {
                if ascii_space_u16.binary_search(&g.cluster_utf16).is_ok() {
                    delta += target - g.x_advance_pt;
                }
            }
        } else {
            let space_count = text.bytes().filter(|&b| b == b' ').count() as f64;
            if space_count > 0.0 {
                let fam = style.font_family.as_deref().unwrap_or(DEFAULT_FONT_FAMILY);
                let raw_space = measurer_space_pt(ctx.measurer, fam, style);
                delta += space_count * (target - raw_space);
            }
        }
    }

    if let Some(ws_scale) = desired_word_spacing_scale(ctx.para_style, ctx.hyphenation) {
        delta += desired_ws_text_delta(ctx, text, shaped, style, balanced_target, ws_scale);
    }

    delta += cjk_extra_width_only(
        text,
        style,
        ctx.para_style,
        ctx.compat,
        ctx.char_grid.grid_type,
    );

    (base_w + delta).max(0.0)
}

pub(crate) fn cjk_boundary_gap(
    left_char: char,
    left_style: &ResolvedRunStyle,
    right_char: char,
    right_style: &ResolvedRunStyle,
    para_style: &ResolvedParagraphStyle,
    compat: &CompatibilityProfile,
    doc_grid_type: DocGridType,
) -> f64 {
    if doc_grid_type == DocGridType::SnapToChars && para_style.snap_to_grid() {
        return 0.0;
    }
    let a_ea = is_east_asian_script(char_script(left_char));
    let b_ea = is_east_asian_script(char_script(right_char));
    let a_lat_dig = left_char.is_ascii_alphanumeric();
    let b_lat_dig = right_char.is_ascii_alphanumeric();
    let active = (a_ea && b_lat_dig && should_autospace(para_style, right_char))
        || (a_lat_dig && b_ea && should_autospace(para_style, left_char));
    if !active {
        return 0.0;
    }
    let ea_style = if a_ea { left_style } else { right_style };
    if !ea_style.east_asian_font_authored() {
        return 0.0;
    }
    let left_size = f64::from(effective_run_font_size(left_style));
    if a_ea {
        left_size * 0.25
    } else if compat.applies(CompatibilityRule::BalanceSingleByteDoubleByteWidth) {
        balanced_space_width_pt(left_style) * 0.5
    } else {
        left_size * 0.25
    }
}

pub(super) fn balanced_space_width_pt(style: &ResolvedRunStyle) -> f64 {
    let size = f64::from(effective_run_font_size(style));
    if style.east_asian_font_authored() {
        size * 0.5
    } else {
        let fam = style.font_family.as_deref().unwrap_or(DEFAULT_FONT_FAMILY);
        let avg = authored_average_width_styled(fam, style.is_bold(), style.is_italic())
            .map_or(1024.0, f64::from);
        (size * avg) / 2048.0
    }
}

pub(super) fn should_autospace(para_style: &ResolvedParagraphStyle, ascii_ch: char) -> bool {
    if ascii_ch.is_ascii_digit() {
        para_style.auto_space_dn()
    } else {
        para_style.auto_space_de()
    }
}

pub(super) fn contains_rtl_char(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            char_script(c),
            Script::Hebrew | Script::Arabic | Script::Syriac | Script::Thaana
        )
    })
}

pub(super) fn materialize_line_boxes(
    ctx: &LineBuildCtx<'_>,
    logical_lines: &[(Vec<LineAtom>, bool, bool)],
) -> Result<Vec<LineBox>, LayoutError> {
    materialize_line_boxes_from(ctx, logical_lines, 0)
}

pub(super) fn materialize_line_boxes_from(
    ctx: &LineBuildCtx<'_>,
    logical_lines: &[(Vec<LineAtom>, bool, bool)],
    line_idx_base: usize,
) -> Result<Vec<LineBox>, LayoutError> {
    materialize_line_boxes_with_start(ctx, logical_lines, line_idx_base, None)
}

pub(super) fn materialize_line_boxes_with_start(
    ctx: &LineBuildCtx<'_>,
    logical_lines: &[(Vec<LineAtom>, bool, bool)],
    line_idx_base: usize,
    first_line_start_override: Option<f64>,
) -> Result<Vec<LineBox>, LayoutError> {
    let total = logical_lines.len();
    let mut out = Vec::with_capacity(total);
    for (idx, (atoms, ended_manual, ended_page)) in logical_lines.iter().enumerate() {
        let is_last = idx + 1 == total;
        let line_index = line_idx_base + idx;
        let (mut start_rel, end_rel) = line_visual_horizontal_bounds(
            ctx.para_style,
            ctx.col_width,
            line_index,
            ctx.char_grid_pitch_pt(),
        );
        if line_index == 0
            && let Some(over_x) = first_line_start_override
        {
            start_rel = start_rel.max(over_x);
        }
        let lb = build_single_line_box_in_bounds(
            ctx,
            SingleLineBounds {
                line_index,
                is_last_line: is_last,
                ended_by_manual_break: *ended_manual,
                ended_by_page_break: *ended_page,
                start_rel,
                end_rel,
            },
            atoms,
        )?;
        out.push(lb);
    }
    Ok(out)
}

pub(super) fn build_single_line_box_in_bounds(
    ctx: &LineBuildCtx<'_>,
    bounds: SingleLineBounds,
    atoms: &[LineAtom],
) -> Result<LineBox, LayoutError> {
    let SingleLineBounds {
        line_index,
        is_last_line,
        ended_by_manual_break,
        ended_by_page_break,
        start_rel,
        end_rel,
    } = bounds;
    let mut adjusted_atoms: Vec<LineAtom> = atoms.to_vec();
    if !ctx
        .compat
        .applies(CompatibilityRule::UnderlineTrailingSpaces)
    {
        strip_trailing_space_underline(&mut adjusted_atoms);
    }
    let atoms = adjusted_atoms.as_slice();

    let (utf16_start, utf16_end) = line_utf16_bounds(atoms);

    let segments = split_atoms_on_tabs(atoms);
    let has_tabs = segments.len() > 1;
    let mut all_runs: Vec<PositionedRun> = Vec::new();
    let mut all_spacers: Vec<InlineSpacerBox> = Vec::new();
    let mut tab_leaders: Vec<TabLeaderBox> = Vec::new();
    let mut inline_borders: Vec<BorderBox> = Vec::new();
    let mut shadings: Vec<ShadingBox> = Vec::new();
    let mut word_space_glyphs: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut line_marks = LineMarkCollector::default();
    let mut max_line_gap_pt = 0.0_f64;

    let mut pen_rel = start_rel;
    let mut list_bullet_image: Option<ListMarkerImage> = None;
    if line_index == 0
        && let Some(marker) = ctx.marker
    {
        let (next_pen, bullet_img) =
            emit_list_marker_on_line(ctx, marker, start_rel, &mut all_runs, &mut max_line_gap_pt)?;
        pen_rel = next_pen;
        list_bullet_image = bullet_img;
    }

    let mut has_anchored_tab = false;
    let forget_last_tab = ctx
        .compat
        .applies(CompatibilityRule::ForgetLastTabAlignment)
        && effective_line_alignment(ctx.para_style) != ParagraphAlignment::Left;
    if ctx.para_style.bidi() && has_tabs {
        let pre_rtl_runs_empty = all_runs.is_empty();
        has_anchored_tab = layout_rtl_tabbed_segments(
            ctx,
            &segments,
            (start_rel, end_rel),
            pen_rel,
            &mut TabbedSegmentOut {
                runs: &mut all_runs,
                spacers: &mut all_spacers,
                tab_leaders: &mut tab_leaders,
                shadings: &mut shadings,
                inline_borders: &mut inline_borders,
                word_space_glyphs: &mut word_space_glyphs,
                marks: &mut line_marks,
                max_line_gap_pt: &mut max_line_gap_pt,
            },
        )?;
        if pre_rtl_runs_empty
            && pen_rel > start_rel
            && let Some(ref mut img) = list_bullet_image
        {
            let dx = end_rel - img.rect.x1;
            img.rect.x0 += dx;
            img.rect.x1 += dx;
        }
    } else {
        let seg_count = segments.len();
        for (seg_idx, (tab_opt, seg_atoms)) in segments.iter().enumerate() {
            if let Some(tab) = tab_opt {
                let stop = resolve_tab_stop_for_atom(tab, pen_rel, ctx);
                let ignore_this_anchor = forget_last_tab && seg_idx + 1 == seg_count;
                if !ignore_this_anchor
                    && (tab.positional.is_some()
                        || matches!(
                            stop.alignment,
                            TabStopAlignment::Center
                                | TabStopAlignment::Right
                                | TabStopAlignment::Decimal
                        ))
                {
                    has_anchored_tab = true;
                }
                let stop_pos =
                    if stop.alignment == TabStopAlignment::Right && tab.positional.is_none() {
                        stop.position_pt.min(end_rel)
                    } else {
                        stop.position_pt
                    };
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
                        max_line_gap_pt: &mut max_line_gap_pt,
                        first_decimal_x_pt: &mut seg_decimal_x,
                    },
                )?;
                let seg_start_rel =
                    align_tab_segment(pen_rel, stop_pos, stop.alignment, seg_w, seg_decimal_x);
                let gap_w = (seg_start_rel - pen_rel).max(0.0);
                let mut tabbed_out = TabbedSegmentOut {
                    runs: &mut all_runs,
                    spacers: &mut all_spacers,
                    tab_leaders: &mut tab_leaders,
                    shadings: &mut shadings,
                    inline_borders: &mut inline_borders,
                    word_space_glyphs: &mut word_space_glyphs,
                    marks: &mut line_marks,
                    max_line_gap_pt: &mut max_line_gap_pt,
                };
                push_tab_spacer_and_leader(ctx, tab, &stop, (pen_rel, gap_w), &mut tabbed_out)?;
                merge_shifted_segment(seg, seg_start_rel, &mut tabbed_out);
                pen_rel = seg_start_rel + seg_w;
            } else {
                let run_start = all_runs.len();
                let spacer_start = all_spacers.len();
                let sh_start = shadings.len();
                let bd_start = inline_borders.len();
                let mark_start = line_marks.point_marks.len();
                let mut unused_decimal_x: Option<f64> = None;
                let seg_w = layout_visual_segment(
                    ctx,
                    seg_atoms,
                    pen_rel,
                    &mut SegmentOut {
                        runs: &mut all_runs,
                        spacers: &mut all_spacers,
                        shadings: &mut shadings,
                        inline_borders: &mut inline_borders,
                        word_space_glyphs: &mut word_space_glyphs,
                        marks: &mut line_marks,
                        max_line_gap_pt: &mut max_line_gap_pt,
                        first_decimal_x_pt: &mut unused_decimal_x,
                    },
                )?;
                let has_prefix_item =
                    seg_idx > 0 || list_bullet_image.is_some() || spacer_start > 0 || run_start > 0;
                let compressed_w = apply_top_line_punct_if_needed(
                    ctx,
                    seg_atoms,
                    has_prefix_item,
                    TopLinePunctTargets {
                        runs: &mut all_runs[run_start..],
                        spacers: &mut all_spacers[spacer_start..],
                        shadings: &mut shadings[sh_start..],
                        inline_borders: &mut inline_borders[bd_start..],
                        point_marks: &mut line_marks.point_marks[mark_start..],
                    },
                );
                pen_rel += (seg_w - compressed_w).max(0.0);
            }
        }
    }

    apply_post_segments_horizontal_alignment(
        ctx,
        atoms,
        (
            has_tabs,
            has_anchored_tab,
            is_last_line,
            ended_by_manual_break,
            ended_by_page_break,
        ),
        (start_rel, end_rel),
        &word_space_glyphs,
        LineAlignTargets {
            runs: &mut all_runs,
            spacers: &mut all_spacers,
            shadings: &mut shadings,
            inline_borders: &mut inline_borders,
            point_marks: &mut line_marks.point_marks,
            tab_leaders: &mut tab_leaders,
            list_bullet_image: list_bullet_image.as_mut(),
        },
    );

    for stop in ctx.para_style.tab_stops.iter() {
        if stop.alignment == TabStopAlignment::Bar {
            let bar_x = if ctx.para_style.bidi() {
                ctx.col_width - stop.position_pt
            } else {
                stop.position_pt
            };
            inline_borders.push(BorderBox {
                edge: BorderEdgeKind::Bar,
                rect: Rect::new(bar_x, 0.0, bar_x + 0.75, ctx.empty_height_pt),
                style_val: Arc::from("single"),
                width_pt: 0.75,
                color: RgbColor::new(0, 0, 0),
                shadow: false,
            });
        }
    }

    let (max_asc, max_desc, line_h, baseline_rel) = compute_line_vertical_metrics(
        &all_runs,
        &all_spacers,
        list_bullet_image.as_ref(),
        max_line_gap_pt,
        ctx,
    );
    if let Some(ref mut img) = list_bullet_image {
        let h = img.rect.height();
        let y0 = (baseline_rel - h).max(0.0);
        img.rect = Rect::new(img.rect.x0, y0, img.rect.x1, y0 + h);
    }
    for r in &mut all_runs {
        let r_base = run_aligned_baseline_y(
            ctx.para_style.text_alignment,
            baseline_rel,
            max_asc,
            max_desc,
            r,
        );
        r.baseline_y_pt = r_base;
        if !r.vertical_orientation.is_upright_vertical() {
            for g in Arc::make_mut(&mut r.glyphs) {
                g.y_pt = r_base as f32;
            }
        }
    }
    for sp in &mut all_spacers {
        match &mut sp.kind {
            InlineSpacerKind::InlineDrawing(Some(db)) => {
                sp.y_pt = (baseline_rel - sp.height_pt).max(0.0);
                shift_drawing_box(Arc::make_mut(db), sp.x_pt, sp.y_pt);
            }
            InlineSpacerKind::AttachmentCard(card) => {
                sp.y_pt = (baseline_rel - sp.height_pt).max(0.0);
                shift_attachment_card(Arc::make_mut(card), sp.x_pt, sp.y_pt);
            }
            InlineSpacerKind::Equation(Some(mb)) => {
                sp.y_pt = baseline_rel - mb.ascent_pt;
                shift_math_layout_box(Arc::make_mut(mb), sp.x_pt, sp.y_pt);
            }
            InlineSpacerKind::Ruby(Some(rb)) => {
                sp.y_pt = baseline_rel - rb.ascent_pt;
                crate::model::shift_ruby_layout_box(Arc::make_mut(rb), sp.x_pt, sp.y_pt);
            }
            _ => {
                sp.y_pt = (baseline_rel - sp.height_pt).max(0.0);
            }
        }
    }
    for tl in &mut tab_leaders {
        tl.rect.y0 = 0.0;
        tl.rect.y1 = line_h;
        tl.baseline_y_pt = baseline_rel;
    }
    for ib in &mut inline_borders {
        if ib.edge == BorderEdgeKind::NoteSeparator {
            let y0 = (baseline_rel - 3.5).max(0.0);
            ib.rect.y0 = y0;
            ib.rect.y1 = y0 + ib.width_pt;
        } else {
            ib.rect.y0 = 0.0;
            ib.rect.y1 = line_h;
        }
    }
    for sh in &mut shadings {
        sh.rect.y0 = 0.0;
        sh.rect.y1 = line_h;
    }

    let (x0, x1) = line_horizontal_bounds(
        &all_runs,
        &all_spacers,
        &inline_borders,
        list_bullet_image.as_ref(),
        start_rel,
    );
    let formatting_marks = line_marks.finalize(
        ctx,
        &all_runs,
        &all_spacers,
        (x0, x1),
        baseline_rel,
        is_last_line,
    );
    all_runs.sort_by(|a, b| a.x_pt.total_cmp(&b.x_pt));
    let (has_change_bar, change_bar_author_color) =
        compute_line_change_bar(ctx, &all_runs, utf16_start, utf16_end, is_last_line);

    let ended_with_hyphen = atoms
        .iter()
        .any(|a| matches!(a, LineAtom::Text(t) if t.kind == PositionedRunKind::SyntheticHyphen));
    let language_spans = collect_line_language_spans(atoms);
    let mut line_box = LineBox {
        line_index,
        rect: Rect::new(x0, 0.0, x1, line_h),
        baseline_y_pt: baseline_rel,
        ascent_pt: max_asc,
        descent_pt: max_desc,
        is_rtl: ctx.para_style.bidi(),
        is_last_line_of_paragraph: is_last_line,
        ended_by_manual_break,
        ended_by_page_break,
        ended_with_hyphen,
        utf16_start,
        utf16_end,
        runs: Arc::from(all_runs),
        spacers: Arc::from(all_spacers),
        list_bullet_image: list_bullet_image.map(Arc::new),
        tab_leaders: Arc::from(tab_leaders),
        shadings: Arc::from(shadings),
        inline_borders: Arc::from(inline_borders),
        formatting_marks,
        proof_squiggles: Arc::from(Vec::new()),
        language_spans,
        has_change_bar,
        change_bar_author_color,
        vertical_mode: ctx.vertical_mode,
    };
    if ctx.vertical_mode.is_vertical_flow() {
        orient_line_box_vertical(
            &mut line_box,
            ctx.vertical_mode,
            ctx.col_width,
            baseline_rel,
        );
    }
    Ok(line_box)
}

pub(super) fn map_vertical_inline_rect(
    r: Rect,
    line_h: f64,
    col_len: f64,
    bottom_to_top: bool,
) -> Rect {
    let (y0, y1) = if bottom_to_top {
        (col_len - r.x1, col_len - r.x0)
    } else {
        (r.x0, r.x1)
    };
    let (x0, x1) = if bottom_to_top {
        (r.y0, r.y1)
    } else {
        (line_h - r.y1, line_h - r.y0)
    };
    Rect::new(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1))
}

pub(super) fn orient_line_box_vertical(
    line: &mut LineBox,
    mode: VerticalLayoutMode,
    col_len: f64,
    baseline_rel: f64,
) {
    let line_h = line.rect.height().max(1.0);
    let x0 = line.rect.x0;
    let x1 = line.rect.x1;
    let btt = mode.flows_bottom_to_top();
    let (y0, y1) = if btt {
        (col_len - x1, col_len - x0)
    } else {
        (x0, x1)
    };
    line.rect = Rect::new(0.0, y0, line_h, y1.max(y0));
    line.baseline_y_pt = if btt {
        baseline_rel.clamp(0.0, line_h)
    } else if mode.all_glyphs_rotated_cw() {
        (line_h - baseline_rel).clamp(0.0, line_h)
    } else {
        0.5 * line_h
    };
    for r in Arc::make_mut(&mut line.runs) {
        let old_run_x = r.x_pt;
        let old_base_rel = r.baseline_y_pt;
        match r.vertical_orientation {
            VerticalRunOrientation::RotatedCw90 => {
                let bx = line_h - old_base_rel;
                r.x_pt = bx;
                r.baseline_y_pt = old_run_x;
                for g in Arc::make_mut(&mut r.glyphs) {
                    let gy = f64::from(g.x_pt);
                    g.x_pt = bx as f32;
                    g.y_pt = gy as f32;
                }
            }
            VerticalRunOrientation::RotatedCcw90 => {
                let bx = old_base_rel;
                r.x_pt = bx;
                r.baseline_y_pt = col_len - old_run_x;
                for g in Arc::make_mut(&mut r.glyphs) {
                    let gy = col_len - f64::from(g.x_pt);
                    g.x_pt = bx as f32;
                    g.y_pt = gy as f32;
                }
            }
            VerticalRunOrientation::UprightVertical => {
                let cx = 0.5 * line_h;
                r.vertical_orientation = VerticalRunOrientation::UprightVertical;
                r.x_pt = cx;
                r.baseline_y_pt = old_run_x;
                for g in Arc::make_mut(&mut r.glyphs) {
                    let inline_y = f64::from(g.x_pt);
                    let cross_x = f64::from(g.y_pt);
                    g.x_pt = (cx + cross_x) as f32;
                    g.y_pt = inline_y as f32;
                }
            }
            VerticalRunOrientation::Horizontal => {
                if r.kind == PositionedRunKind::Hidden || r.glyphs.is_empty() {
                    let cx = 0.5 * line_h;
                    r.vertical_orientation = VerticalRunOrientation::UprightVertical;
                    r.x_pt = cx;
                    r.baseline_y_pt = old_run_x;
                } else {
                    // Tate-chu-yoko horizontal-in-vertical run: center horizontally in the column
                    // and place vertically inside the 1em slot.
                    let cx = 0.5 * line_h;
                    let new_x = cx - 0.5 * r.width_pt;
                    let slot_h = f64::from(r.font_size_pt).max(r.ascent_pt + r.descent_pt);
                    let slot_top = if btt {
                        col_len - old_run_x - slot_h
                    } else {
                        old_run_x
                    };
                    let new_base_y = slot_top + 0.5 * (slot_h + r.ascent_pt - r.descent_pt);
                    let dx = new_x - old_run_x;
                    r.x_pt = new_x;
                    r.baseline_y_pt = new_base_y;
                    for g in Arc::make_mut(&mut r.glyphs) {
                        g.x_pt = (f64::from(g.x_pt) + dx) as f32;
                        g.y_pt = new_base_y as f32;
                    }
                }
            }
        }
    }
    for sh in Arc::make_mut(&mut line.shadings) {
        sh.rect = map_vertical_inline_rect(sh.rect, line_h, col_len, btt);
    }
    for ib in Arc::make_mut(&mut line.inline_borders) {
        ib.rect = map_vertical_inline_rect(ib.rect, line_h, col_len, btt);
    }
    for tl in Arc::make_mut(&mut line.tab_leaders) {
        tl.rect = map_vertical_inline_rect(tl.rect, line_h, col_len, btt);
        tl.baseline_y_pt = line.baseline_y_pt;
    }
    for sp in Arc::make_mut(&mut line.spacers) {
        let old_x = sp.x_pt;
        let old_y = sp.y_pt;
        sp.x_pt = if btt {
            old_y
        } else {
            line_h - (old_y + sp.height_pt)
        };
        sp.y_pt = if btt {
            col_len - (old_x + sp.width_pt)
        } else {
            old_x
        };
        let sdx = sp.x_pt - old_x;
        let sdy = sp.y_pt - old_y;
        match &mut sp.kind {
            InlineSpacerKind::InlineDrawing(Some(db)) => {
                shift_drawing_box(Arc::make_mut(db), sdx, sdy);
            }
            InlineSpacerKind::AttachmentCard(card) => {
                crate::drawing::shift_attachment_card(Arc::make_mut(card), sdx, sdy);
            }
            InlineSpacerKind::Equation(Some(mb)) => {
                crate::omml::shift_math_layout_box(Arc::make_mut(mb), sdx, sdy);
            }
            InlineSpacerKind::Ruby(Some(rb)) => {
                orient_ruby_box_vertical(Arc::make_mut(rb), line_h, col_len, old_x, sp.y_pt, btt);
            }
            _ => {}
        }
    }
    for fm in Arc::make_mut(&mut line.formatting_marks) {
        let old_x = fm.x_pt;
        let old_y = fm.baseline_y_pt;
        fm.x_pt = if btt {
            old_y
        } else if mode.all_glyphs_rotated_cw() {
            (line_h - old_y).clamp(0.0, line_h)
        } else {
            0.5 * line_h
        };
        fm.baseline_y_pt = if btt { col_len - old_x } else { old_x };
    }
    if let Some(ref mut img) = line.list_bullet_image {
        let img_mut = Arc::make_mut(img);
        img_mut.rect = map_vertical_inline_rect(img_mut.rect, line_h, col_len, btt);
    }
}

pub(super) fn collect_line_language_spans(atoms: &[LineAtom]) -> Arc<[PositionedLanguageSpan]> {
    let mut spans: Vec<PositionedLanguageSpan> = Vec::new();
    for atom in atoms {
        let LineAtom::Text(t) = atom else {
            continue;
        };
        if t.kind != PositionedRunKind::Text || t.utf16_len == 0 {
            continue;
        }
        let Some(lang) = t.style.lang.as_ref() else {
            continue;
        };
        if let Some(last) = spans.last_mut()
            && last.lang.as_ref() == lang.as_ref()
            && last.utf16_start.saturating_add(last.utf16_len) == t.utf16_start
        {
            last.utf16_len = last.utf16_len.saturating_add(t.utf16_len);
        } else {
            spans.push(PositionedLanguageSpan {
                utf16_start: t.utf16_start,
                utf16_len: t.utf16_len,
                lang: Arc::clone(lang),
            });
        }
    }
    Arc::from(spans)
}

pub(super) fn compute_line_change_bar(
    ctx: &LineBuildCtx<'_>,
    runs: &[PositionedRun],
    utf16_start: u32,
    utf16_end: u32,
    is_last_line: bool,
) -> (bool, Option<AuthorColorIndex>) {
    if ctx.ppr_change_author.is_none()
        && ctx.change_markers.is_empty()
        && runs.iter().all(|r| r.revision_decoration.is_none())
    {
        return (false, None);
    }
    if let Some(color) = runs
        .iter()
        .find_map(|r| r.revision_decoration.map(|d| d.author_color))
    {
        return (true, Some(color));
    }
    for m in ctx.change_markers {
        let touches = if m.utf16_start < m.utf16_end {
            m.utf16_start < utf16_end && m.utf16_end > utf16_start
        } else {
            m.utf16_start >= utf16_start
                && (m.utf16_start < utf16_end
                    || (is_last_line && m.utf16_start <= utf16_end)
                    || utf16_start == utf16_end)
        };
        if touches {
            return (true, Some(m.author_color));
        }
    }
    if let Some(color) = ctx.ppr_change_author {
        return (true, Some(color));
    }
    (false, None)
}

pub(super) fn line_utf16_bounds(atoms: &[LineAtom]) -> (u32, u32) {
    let mut min_u = u32::MAX;
    let mut max_u = 0u32;
    for atom in atoms {
        let (s, l) = match atom {
            LineAtom::Text(t) => (t.utf16_start, t.utf16_len),
            LineAtom::Hidden(h) => (h.utf16_start, h.utf16_len),
            LineAtom::Tab(t) => (t.utf16_start, t.utf16_len),
            LineAtom::SoftHyphen(sh) => (sh.utf16_start, sh.utf16_len),
            LineAtom::Break(b) => (b.utf16_start, b.utf16_len),
            LineAtom::Drawing(d) => (d.utf16_start, d.utf16_len),
            LineAtom::AttachmentCard(c) => (c.utf16_start, c.utf16_len),
            LineAtom::Math(m) => (m.utf16_start, m.utf16_len),
            LineAtom::Ruby(rb) => (rb.utf16_start, rb.utf16_len),
            LineAtom::OrnamentGroup(og) => (og.utf16_start, og.utf16_len),
            LineAtom::NoteRef(n) => (n.utf16_start, n.utf16_len),
            LineAtom::NoteSeparator(ns) => (ns.utf16_start, ns.utf16_len),
            LineAtom::BidiControl(b) => (b.utf16_start, 0),
        };
        min_u = min_u.min(s);
        max_u = max_u.max(s.saturating_add(l));
    }
    if min_u == u32::MAX {
        (0, 0)
    } else {
        (min_u, max_u)
    }
}
