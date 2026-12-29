use super::{
    AcrossPageBoundary, AcrossPageOutcome, ActiveColumnPage, AnchorCheckpoint, AnchorResolveCtx,
    Arc, BTreeSet, BlockBox, BuiltParagraphLines, CompatibilityProfile, CompatibilityRule, Cow,
    FieldSettlementState, HyphenationAcrossPageRule, InlineSpacerKind, LayoutError, LineAtom,
    LineBox, LineBuildCtx, LineSpacingRule, MAX_LAYOUT_PAGES, MAX_PARAGRAPH_LINES,
    PageMarginOracle, PaginationCursor, ParagraphBorderSuppression, ParagraphBox,
    ParagraphComposerMode, ParagraphFragEmitParams, PositionedRunKind, Rect,
    ResolvedParagraphStyle, TextAtom, WrapObstacle, active_page_mut,
    advance_column_or_page_with_oracle, at_column_or_drop_cap_pair_top,
    available_segments_for_band, break_atoms_greedy_from,
    build_paragraph_decorations_with_suppression, compute_empty_caret_x_rel,
    compute_inter_paragraph_gap, compute_inter_paragraph_gap_for_page,
    effective_para_style_for_page, frag_suppress_top, next_obstacle_clear_y,
    next_para_continues_border_group, next_para_min_keep_height, para_bottom_border_pad_pt,
    para_top_border_pad_pt, record_settled_para_metadata, resolve_anchor_placement,
    resolve_sdt_controls_for_fragment, shift_line_contents_xy, should_collapse_contextual,
    start_new_page_with_oracle, translate_line_box,
};

pub(super) fn top_line_collapse_delta(
    line: &LineBox,
    para_style: &ResolvedParagraphStyle,
    compat: &CompatibilityProfile,
) -> f64 {
    let suppress_top = compat.applies(CompatibilityRule::SuppressTopSpacing);
    let suppress_wp = compat.applies(CompatibilityRule::SuppressTopSpacingWP);
    if !suppress_top && !suppress_wp {
        return 0.0;
    }
    if para_style.line_spacing.rule == LineSpacingRule::Auto && !suppress_wp {
        return 0.0;
    }
    let lh = line.rect.height();
    let natural_h = (line.ascent_pt + line.descent_pt).max(1.0);
    (lh - natural_h).max(0.0)
}

pub(super) fn build_shifted_frag_lines(
    ap: &ActiveColumnPage,
    slice: &[LineBox],
    frag_y0: f64,
    col_w: f64,
    is_top: bool,
    para_style: &ResolvedParagraphStyle,
    compat: &CompatibilityProfile,
) -> (Vec<LineBox>, Rect, f64) {
    let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[ap.cur_col_idx].x_offset_pt;
    let mut frag_lines = Vec::with_capacity(slice.len());
    let mut cur_y = frag_y0;
    for (idx, src_line) in slice.iter().enumerate() {
        let mut lh = src_line.rect.height();
        let mut shifted = src_line.clone();
        translate_line_box(&mut shifted, col_x0, cur_y);
        if is_top && idx == 0 {
            let delta = top_line_collapse_delta(src_line, para_style, compat);
            if delta > 0.01 {
                lh -= delta;
                let old_base_rel = shifted.baseline_y_pt - shifted.rect.y0;
                let new_base_rel = shifted.ascent_pt.min(lh);
                let dy_contents = new_base_rel - old_base_rel;
                if dy_contents.abs() > 1e-6 {
                    shift_line_contents_xy(&mut shifted, 0.0, dy_contents, false);
                }
                shifted.baseline_y_pt += dy_contents;
                shifted.rect.y1 = shifted.rect.y0 + lh;
            }
        }
        frag_lines.push(shifted);
        cur_y += lh;
    }
    (
        frag_lines,
        Rect::new(col_x0, frag_y0, col_x0 + col_w, cur_y),
        cur_y,
    )
}

pub(super) fn emit_paragraph_fragment_box(
    pages: &mut [ActiveColumnPage],
    params: ParagraphFragEmitParams<'_>,
    recorded_start: &mut bool,
    settlement: &mut FieldSettlementState,
) -> Result<(), LayoutError> {
    let ap = active_page_mut(pages)?;
    let col_idx = ap.cur_col_idx;
    let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[col_idx].x_offset_pt;
    let col_w = ap.spec.columns[col_idx].width_pt;
    let is_even_page = ap.display_page_number.is_multiple_of(2);
    let eff_style = effective_para_style_for_page(&params.p.para_style, is_even_page);
    let eff_caret_x_rel = if params.p.para_style.mirror_indents() && is_even_page {
        let grid_pitch = ap
            .spec
            .char_grid_spec()
            .char_pitch_pt(params.p.reflow.default_ea_font_size_pt);
        compute_empty_caret_x_rel(&eff_style, col_w, grid_pitch)
    } else {
        params.p.empty_caret_x_rel
    };
    let (suppress_top, allow_between) = frag_suppress_top(ap, params.p, params.is_first_frag);
    let suppress_bottom =
        !params.is_final_frag || next_para_continues_border_group(params.p, params.next_para);
    let (borders, shadings, outer_rect) = build_paragraph_decorations_with_suppression(
        if params.is_first_frag {
            ap.last_para_in_col.as_deref()
        } else {
            None
        },
        params.p,
        params.content_rect,
        if params.is_first_frag {
            ap.col_blocks[col_idx].last_mut()
        } else {
            None
        },
        ParagraphBorderSuppression {
            suppress_top,
            suppress_bottom,
            allow_between,
            is_even_page,
            swap_borders_facing_pages: params.swap_borders_facing_pages,
            suppress_contextual_collapse: false,
        },
    );
    let contextual_applied_after = params
        .next_para
        .is_some_and(|np| should_collapse_contextual(params.p, np));
    let space_after_col = if contextual_applied_after {
        0.0
    } else {
        params.p.para_style.space_after_pt
    };
    let lines_arc: Arc<[LineBox]> = Arc::from(params.frag_lines);
    let sdt_controls = resolve_sdt_controls_for_fragment(
        &params.p.sdt_controls,
        &lines_arc,
        params.content_rect,
        col_x0 + eff_caret_x_rel,
        params.content_rect.y0 + params.p.empty_baseline_y_pt,
        params.p.empty_line_height_pt,
    );
    ap.col_blocks[col_idx].push(BlockBox::Paragraph(Arc::new(ParagraphBox {
        part_id: params.p.part_id.clone(),
        paragraph_id: params.p.paragraph_id,
        style_id: params.p.style_id.clone(),
        rect: outer_rect,
        content_rect: params.content_rect,
        utf16_len: params.p.utf16_len,
        is_rtl: params.p.is_rtl,
        empty_line_height_pt: params.p.empty_line_height_pt,
        empty_baseline_y_pt: params.content_rect.y0 + params.p.empty_baseline_y_pt,
        empty_caret_x_pt: col_x0 + eff_caret_x_rel,
        lines: lines_arc,
        borders: Arc::from(borders),
        shadings: Arc::from(shadings),
        proof_spans: Arc::from(Vec::new()),
        proof_squiggles: Arc::from(Vec::new()),
        space_before_collapsed_pt: if params.is_first_frag {
            params.space_before_col
        } else {
            0.0
        },
        space_after_collapsed_pt: if params.is_final_frag {
            space_after_col
        } else {
            0.0
        },
        contextual_spacing_applied: params.ctx_applied
            || (params.is_final_frag && contextual_applied_after),
        keep_next: params.p.para_style.keep_next(),
        keep_lines: params.p.para_style.keep_lines(),
        page_break_before: params.p.para_style.page_break_before(),
        redacted: params.p.para_style.redacted(),
        vertical_mode: params.p.vertical_mode,
        sdt_controls,
    })));
    ap.cursor_y = ap.cursor_y.max(outer_rect.y1);
    ap.last_para_in_col = Some(Arc::clone(params.p));
    ap.continued_border_para = None;
    ap.after_explicit_page_break = false;

    if !*recorded_start {
        *recorded_start = true;
        record_settled_para_metadata(pages.last(), params.p, params.collect_tc, settlement);
    }
    Ok(())
}

pub(super) fn advance_fragment_page_break(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: &mut PaginationCursor<'_>,
    is_explicit_page_break: bool,
) -> Result<(), LayoutError> {
    if is_explicit_page_break {
        *cursor.page_num_counter += 1;
        *cursor.sec_page_idx += 1;
        start_new_page_with_oracle(
            pages,
            cursor.sec_spec,
            cursor.sec_idx,
            *cursor.sec_page_idx,
            *cursor.page_num_counter,
            false,
            cursor.oracle,
        )?;
        if let Some(ap) = pages.last_mut() {
            ap.after_explicit_page_break = true;
        }
        Ok(())
    } else {
        advance_column_or_page_with_oracle(
            pages,
            cursor.sec_spec,
            cursor.sec_idx,
            cursor.sec_page_idx,
            cursor.page_num_counter,
            cursor.oracle,
        )
    }
}

pub(super) fn apply_across_page_hyphen_rule(
    rule: HyphenationAcrossPageRule,
    p: &BuiltParagraphLines,
    cur_lines: &mut Cow<'_, [LineBox]>,
    suppressed_lines: &mut BTreeSet<usize>,
    boundary: AcrossPageBoundary,
    orcl: PageMarginOracle<'_>,
) -> Result<AcrossPageOutcome, LayoutError> {
    match rule {
        HyphenationAcrossPageRule::Allow => Ok(AcrossPageOutcome::Keep),
        HyphenationAcrossPageRule::MoveLine => {
            if boundary.take >= 2 {
                Ok(AcrossPageOutcome::DecrementTake)
            } else if !boundary.is_top {
                Ok(AcrossPageOutcome::AdvanceToNext)
            } else {
                Ok(AcrossPageOutcome::Keep)
            }
        }
        HyphenationAcrossPageRule::MoveWord => {
            if let Some(updated) = try_move_word_rebreak_lines(
                p,
                cur_lines,
                suppressed_lines,
                boundary.boundary_idx,
                boundary.col_w,
                orcl,
            )? {
                let new_total = updated.len();
                *cur_lines = Cow::Owned(updated);
                return Ok(AcrossPageOutcome::UpdatedLines { new_total });
            }
            if boundary.take >= 2 {
                Ok(AcrossPageOutcome::DecrementTake)
            } else if !boundary.is_top {
                Ok(AcrossPageOutcome::AdvanceToNext)
            } else {
                Ok(AcrossPageOutcome::Keep)
            }
        }
    }
}

pub(super) fn try_move_word_rebreak_lines(
    p: &BuiltParagraphLines,
    cur_lines: &[LineBox],
    suppressed_lines: &mut BTreeSet<usize>,
    boundary_idx: usize,
    col_w: f64,
    orcl: PageMarginOracle<'_>,
) -> Result<Option<Vec<LineBox>>, LayoutError> {
    if p.reflow.atoms.is_empty() || boundary_idx >= cur_lines.len() {
        return Ok(None);
    }
    let boundary_line = &cur_lines[boundary_idx];
    let paragraph_composer = orcl
        .read
        .options
        .paragraph_composer
        .unwrap_or_else(|| orcl.read.compat.paragraph_composer());
    let line_ctx = LineBuildCtx {
        part_id: &p.part_id,
        paragraph_id: p.paragraph_id,
        para_style: &p.para_style,
        marker: p.reflow.marker_resolved.as_ref(),
        col_width: col_w,
        default_tab_stop_pt: p.reflow.default_tab_stop_pt,
        compat: orcl.read.compat,
        measurer: orcl.read.measurer,
        empty_ascent_pt: p.empty_baseline_y_pt,
        empty_height_pt: p.empty_line_height_pt,
        para_has_cjk: p.reflow.para_has_cjk,
        grid_pitch_pt: p.reflow.effective_grid_pitch,
        char_grid: p.reflow.char_grid,
        default_ea_font_size_pt: p.reflow.default_ea_font_size_pt,
        kinsoku_settings: orcl.read.cascade.kinsoku_settings(),
        default_ea_lang: orcl.read.cascade.default_east_asia_lang(),
        note_marks: Some(orcl.note_marks),
        active_note_id: None,
        display_math_align: p.reflow.display_math_align,
        change_markers: &p.reflow.change_markers,
        ppr_change_author: p.reflow.ppr_change_author,
        has_section_break: p.reflow.has_section_break,
        no_wrap: false,
        vertical_mode: p.vertical_mode,
        paragraph_composer,
        hyphenation: orcl.read.hyphenation,
        hyphenators: orcl.read.hyphenators,
    };

    let mut next_suppressed = suppressed_lines.clone();
    next_suppressed.insert(boundary_idx);

    let updated = if paragraph_composer == ParagraphComposerMode::Greedy {
        let (lines, emergency) =
            break_atoms_greedy_from(&line_ctx, &p.reflow.atoms, 0, &next_suppressed)?;
        if lines.len() <= boundary_idx + 1
            || emergency.get(boundary_idx).copied().unwrap_or(true)
            || lines[boundary_idx].ended_with_hyphen
            || lines[boundary_idx].utf16_end >= boundary_line.utf16_end
            || !line_has_visible_non_ws(&lines[boundary_idx])
        {
            return Ok(None);
        }
        lines
    } else {
        let Some(tail_atoms) = slice_atoms_for_line_tail(
            &p.reflow.atoms,
            &cur_lines[..boundary_idx],
            boundary_line.utf16_start,
        ) else {
            return Ok(None);
        };
        let mut tail_suppressed = BTreeSet::new();
        tail_suppressed.insert(boundary_idx);
        let (tail_lines, tail_emergency) =
            break_atoms_greedy_from(&line_ctx, &tail_atoms, boundary_idx, &tail_suppressed)?;
        if tail_lines.len() < 2
            || tail_emergency.first().copied().unwrap_or(true)
            || tail_lines[0].ended_with_hyphen
            || tail_lines[0].utf16_end >= boundary_line.utf16_end
            || !line_has_visible_non_ws(&tail_lines[0])
        {
            return Ok(None);
        }
        let mut combined = Vec::with_capacity(boundary_idx + tail_lines.len());
        combined.extend_from_slice(&cur_lines[..boundary_idx]);
        combined.extend(tail_lines);
        combined
    };

    *suppressed_lines = next_suppressed;
    Ok(Some(updated))
}

pub(super) fn line_has_visible_non_ws(line: &LineBox) -> bool {
    let has_text_or_mark = line.runs.iter().any(|r| {
        !matches!(
            r.kind,
            PositionedRunKind::Hidden | PositionedRunKind::SyntheticHyphen
        ) && r.width_pt > 1e-6
    });
    let has_spacer = line
        .spacers
        .iter()
        .any(|s| !matches!(s.kind, InlineSpacerKind::Hidden) && s.width_pt > 1e-6);
    if !has_text_or_mark && !has_spacer {
        return false;
    }
    if has_spacer || line.utf16_end > line.utf16_start {
        return true;
    }
    false
}

pub(super) fn slice_atoms_for_line_tail(
    atoms: &[LineAtom],
    prev_lines: &[LineBox],
    cut_u16: u32,
) -> Option<Vec<LineAtom>> {
    if prev_lines.is_empty() {
        return Some(atoms.to_vec());
    }
    let mut skip_zero_hidden: usize = prev_lines
        .iter()
        .flat_map(|l| l.spacers.iter())
        .filter(|s| {
            matches!(s.kind, InlineSpacerKind::Hidden)
                && s.utf16_start == cut_u16
                && s.utf16_len == 0
        })
        .count();

    let mut out = Vec::new();
    for atom in atoms {
        match atom {
            LineAtom::Text(t) => {
                let t_end = t.utf16_start.saturating_add(t.utf16_len);
                if t.utf16_len == 0 {
                    if t.utf16_start > cut_u16 {
                        out.push(LineAtom::Text(t.clone()));
                    }
                } else if t_end <= cut_u16 {
                    continue;
                } else if t.utf16_start >= cut_u16 {
                    out.push(LineAtom::Text(t.clone()));
                } else {
                    if t.kind != PositionedRunKind::Text {
                        return None;
                    }
                    let rel_u16 = cut_u16 - t.utf16_start;
                    let byte_off = utf16_offset_to_byte_idx(&t.text, rel_u16);
                    if byte_off < t.text.len() {
                        let tail_str = &t.text[byte_off..];
                        out.push(LineAtom::Text(TextAtom {
                            node_id: t.node_id,
                            text: tail_str.to_owned(),
                            utf16_start: cut_u16,
                            utf16_len: t_end - cut_u16,
                            style: t.style.clone(),
                            hyperlink: t.hyperlink.clone(),
                            kind: t.kind,
                            revision_decoration: t.revision_decoration,
                        }));
                    }
                }
            }
            LineAtom::Hidden(h) => {
                let end = h.utf16_start.saturating_add(h.utf16_len);
                if h.utf16_len == 0 && h.utf16_start == cut_u16 {
                    if skip_zero_hidden > 0 {
                        skip_zero_hidden -= 1;
                    } else {
                        out.push(LineAtom::Hidden(h.clone()));
                    }
                } else if end > cut_u16 {
                    out.push(LineAtom::Hidden(h.clone()));
                }
            }
            LineAtom::SoftHyphen(sh) => {
                let end = sh.utf16_start.saturating_add(sh.utf16_len);
                if sh.utf16_len == 0 && sh.utf16_start == cut_u16 {
                    if skip_zero_hidden > 0 {
                        skip_zero_hidden -= 1;
                    } else {
                        out.push(LineAtom::SoftHyphen(sh.clone()));
                    }
                } else if end > cut_u16 {
                    out.push(LineAtom::SoftHyphen(sh.clone()));
                }
            }
            LineAtom::Tab(tb) if tb.utf16_start.saturating_add(tb.utf16_len) > cut_u16 => {
                out.push(LineAtom::Tab(tb.clone()));
            }
            LineAtom::Break(b) if b.utf16_start.saturating_add(b.utf16_len) > cut_u16 => {
                out.push(LineAtom::Break(b.clone()));
            }
            LineAtom::Drawing(d) if d.utf16_start.saturating_add(d.utf16_len) > cut_u16 => {
                out.push(LineAtom::Drawing(d.clone()));
            }
            LineAtom::AttachmentCard(c) if c.utf16_start.saturating_add(c.utf16_len) > cut_u16 => {
                out.push(LineAtom::AttachmentCard(c.clone()));
            }
            LineAtom::Math(m) if m.utf16_start.saturating_add(m.utf16_len) > cut_u16 => {
                out.push(LineAtom::Math(m.clone()));
            }
            LineAtom::Ruby(rb) if rb.utf16_start.saturating_add(rb.utf16_len) > cut_u16 => {
                out.push(LineAtom::Ruby(rb.clone()));
            }
            LineAtom::OrnamentGroup(og)
                if og.utf16_start.saturating_add(og.utf16_len) > cut_u16 =>
            {
                out.push(LineAtom::OrnamentGroup(og.clone()));
            }
            LineAtom::NoteRef(n) if n.utf16_start.saturating_add(n.utf16_len) > cut_u16 => {
                out.push(LineAtom::NoteRef(n.clone()));
            }
            LineAtom::NoteSeparator(ns)
                if ns.utf16_start.saturating_add(ns.utf16_len) > cut_u16 =>
            {
                out.push(LineAtom::NoteSeparator(ns.clone()));
            }
            LineAtom::BidiControl(bc) if bc.utf16_start >= cut_u16 => {
                out.push(LineAtom::BidiControl(bc.clone()));
            }
            _ => {}
        }
    }
    Some(out)
}

pub(super) fn utf16_offset_to_byte_idx(s: &str, target_u16: u32) -> usize {
    let mut cur_u16 = 0u32;
    for (byte_idx, ch) in s.char_indices() {
        if cur_u16 >= target_u16 {
            return byte_idx;
        }
        cur_u16 += ch.len_utf16() as u32;
    }
    s.len()
}

pub(super) fn place_empty_paragraph_across_pages(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: PaginationCursor<'_>,
    p: &Arc<BuiltParagraphLines>,
    next_para: Option<&BuiltParagraphLines>,
    absorb_empty_sec_term_overflow: bool,
    settlement: &mut FieldSettlementState,
    compat: &CompatibilityProfile,
) -> Result<(), LayoutError> {
    if let Some(ap) = pages.last_mut() {
        ap.sync_for_horizontal_flow();
    }
    for _ in 0..MAX_LAYOUT_PAGES {
        let (
            is_top,
            suppress_top,
            allow_between,
            suppress_bottom,
            pad_b,
            col_idx,
            col_x0,
            col_w,
            col_bottom,
            sb_col,
            ctx_applied,
            mut y0,
            ck,
        ) = {
            let ap = pages.last_mut().expect("active page");
            let is_top = at_column_or_drop_cap_pair_top(Some(ap));
            let (gap, sb_col, ctx_applied) =
                compute_inter_paragraph_gap_for_page(ap, p, is_top, cursor.fixed_spacing, compat);
            let (suppress_top, allow_between) = frag_suppress_top(ap, p, true);
            let suppress_bottom = next_para_continues_border_group(p, next_para);
            let pad_t = para_top_border_pad_pt(p, suppress_top);
            let pad_b = para_bottom_border_pad_pt(p, suppress_bottom);
            let ck = if !cursor.virtual_unbounded && !p.floating_anchors.is_empty() {
                Some(resolve_p_anchors_with_checkpoint(
                    ap,
                    p,
                    gap + pad_t,
                    compat,
                ))
            } else {
                None
            };
            let col_idx = ap.cur_col_idx;
            let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[col_idx].x_offset_pt;
            let col_w = ap.spec.columns[col_idx].width_pt;
            let col_bottom = ap.col_bottom_pt();
            let raw_y0 = ap.cursor_y + gap + pad_t;
            let y0 = if cursor.virtual_unbounded {
                raw_y0
            } else {
                advance_y_past_full_width_obstacles(
                    col_x0,
                    col_w,
                    raw_y0,
                    p.empty_line_height_pt,
                    &ap.wrap_obstacles,
                    compat,
                )
            };
            (
                is_top,
                suppress_top,
                allow_between,
                suppress_bottom,
                pad_b,
                col_idx,
                col_x0,
                col_w,
                col_bottom,
                sb_col,
                ctx_applied,
                y0,
                ck,
            )
        };
        let h = p.empty_line_height_pt;
        let keep_next_overflow = !cursor.virtual_unbounded
            && p.para_style.keep_next()
            && next_para.is_some_and(|np| {
                let np_h = next_para_min_keep_height(np);
                let ng =
                    compute_inter_paragraph_gap(Some(p.as_ref()), np, false, cursor.fixed_spacing)
                        .0;
                let obstacles = &pages.last().expect("active page").wrap_obstacles;
                let ny = advance_y_past_full_width_obstacles(
                    col_x0,
                    col_w,
                    y0 + h + pad_b + ng,
                    np_h,
                    obstacles,
                    compat,
                );
                ny + np_h > col_bottom + 0.5
            });
        if !cursor.virtual_unbounded
            && !is_top
            && (y0 + h + pad_b > col_bottom + 0.5 || keep_next_overflow)
        {
            if absorb_empty_sec_term_overflow && !keep_next_overflow {
                let band_top = pages.last().map_or(0.0, |ap| ap.band_top_pt);
                y0 = y0.min((col_bottom - h - pad_b).max(band_top));
            } else {
                if let Some(ck) = ck {
                    rollback_page_anchors(pages.last_mut().expect("active page"), ck);
                }
                advance_column_or_page_with_oracle(
                    pages,
                    cursor.sec_spec,
                    cursor.sec_idx,
                    cursor.sec_page_idx,
                    cursor.page_num_counter,
                    cursor.oracle,
                )?;
                continue;
            }
        }
        let ap = pages.last_mut().expect("active page");
        let is_even_page = ap.display_page_number.is_multiple_of(2);
        let eff_style = effective_para_style_for_page(&p.para_style, is_even_page);
        let eff_caret_x_rel = if p.para_style.mirror_indents() && is_even_page {
            let grid_pitch = ap
                .spec
                .char_grid_spec()
                .char_pitch_pt(p.reflow.default_ea_font_size_pt);
            compute_empty_caret_x_rel(&eff_style, col_w, grid_pitch)
        } else {
            p.empty_caret_x_rel
        };
        let content_rect = Rect::new(col_x0, y0, col_x0 + col_w, y0 + h);
        let (borders, shadings, outer_rect) = build_paragraph_decorations_with_suppression(
            ap.last_para_in_col.as_deref(),
            p,
            content_rect,
            ap.col_blocks[col_idx].last_mut(),
            ParagraphBorderSuppression {
                suppress_top,
                suppress_bottom,
                allow_between,
                is_even_page,
                swap_borders_facing_pages: compat
                    .applies(CompatibilityRule::SwapBordersFacingPages),
                suppress_contextual_collapse: false,
            },
        );
        let sdt_controls = resolve_sdt_controls_for_fragment(
            &p.sdt_controls,
            &[],
            content_rect,
            col_x0 + eff_caret_x_rel,
            y0 + p.empty_baseline_y_pt,
            h,
        );
        ap.col_blocks[col_idx].push(BlockBox::Paragraph(Arc::new(ParagraphBox {
            part_id: p.part_id.clone(),
            paragraph_id: p.paragraph_id,
            style_id: p.style_id.clone(),
            rect: outer_rect,
            content_rect,
            utf16_len: p.utf16_len,
            is_rtl: p.is_rtl,
            empty_line_height_pt: h,
            empty_baseline_y_pt: y0 + p.empty_baseline_y_pt,
            empty_caret_x_pt: col_x0 + eff_caret_x_rel,
            lines: Arc::from(Vec::new()),
            borders: Arc::from(borders),
            shadings: Arc::from(shadings),
            proof_spans: Arc::from(Vec::new()),
            proof_squiggles: Arc::from(Vec::new()),
            space_before_collapsed_pt: sb_col,
            space_after_collapsed_pt: p.para_style.space_after_pt,
            contextual_spacing_applied: ctx_applied,
            keep_next: p.para_style.keep_next(),
            keep_lines: p.para_style.keep_lines(),
            page_break_before: p.para_style.page_break_before(),
            redacted: p.para_style.redacted(),
            vertical_mode: p.vertical_mode,
            sdt_controls,
        })));
        ap.cursor_y = outer_rect.y1;
        ap.last_para_in_col = Some(Arc::clone(p));
        ap.continued_border_para = None;
        ap.after_explicit_page_break = false;
        record_settled_para_metadata(pages.last(), p, cursor.collect_tc, settlement);
        return Ok(());
    }
    Ok(())
}

pub(super) fn resolve_p_anchors_with_checkpoint(
    ap: &mut ActiveColumnPage,
    p: &BuiltParagraphLines,
    gap: f64,
    compat: &CompatibilityProfile,
) -> AnchorCheckpoint {
    let ck = AnchorCheckpoint {
        anchors_len: ap.floating_anchors.len(),
        obstacles_len: ap.wrap_obstacles.len(),
    };
    if !p.floating_anchors.is_empty() {
        resolve_paragraph_floating_anchors(ap, p, gap, compat);
    }
    ck
}

pub(super) fn rollback_page_anchors(ap: &mut ActiveColumnPage, ck: AnchorCheckpoint) {
    ap.floating_anchors.truncate(ck.anchors_len);
    ap.wrap_obstacles.truncate(ck.obstacles_len);
}

pub(super) fn advance_y_past_full_width_obstacles(
    col_x0: f64,
    col_w: f64,
    mut y: f64,
    h: f64,
    obstacles: &[WrapObstacle],
    compat: &CompatibilityProfile,
) -> f64 {
    if obstacles.is_empty() {
        return y;
    }
    for _ in 0..MAX_PARAGRAPH_LINES {
        let segs = available_segments_for_band(col_x0, col_x0 + col_w, y, y + h, obstacles, compat);
        if !segs.is_empty() {
            break;
        }
        let Some(next_y) = next_obstacle_clear_y(y, y + h, obstacles) else {
            break;
        };
        if next_y <= y + 1e-4 {
            break;
        }
        y = next_y;
    }
    y
}

pub(super) fn resolve_paragraph_floating_anchors(
    ap: &mut ActiveColumnPage,
    p: &BuiltParagraphLines,
    gap: f64,
    compat: &CompatibilityProfile,
) {
    let col_idx = ap.cur_col_idx;
    let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[col_idx].x_offset_pt;
    let col_w = ap.spec.columns[col_idx].width_pt;
    let col_bottom = ap.col_bottom_pt();
    let anchor_y = ap.cursor_y + gap;
    let eff_style =
        effective_para_style_for_page(&p.para_style, ap.display_page_number.is_multiple_of(2));
    let ctx = AnchorResolveCtx {
        page_rect: Rect::new(0.0, 0.0, ap.spec.width_pt, ap.spec.height_pt),
        margin_rect: Rect::new(
            ap.spec.margin_left_pt,
            ap.raw_eff_top_pt,
            ap.spec.width_pt - ap.spec.margin_right_pt,
            ap.raw_eff_bottom_pt,
        ),
        col_rect: Rect::new(col_x0, ap.col_top_pt(), col_x0 + col_w, col_bottom),
        anchor_para_y_pt: anchor_y,
        anchor_line_y_pt: anchor_y,
        anchor_char_x_pt: col_x0 + eff_style.indent_left_pt,
        page_index: ap.page_index,
        mirror_margins: ap.spec.mirror_margins,
        in_header_footer: false,
    };
    for parsed in &p.floating_anchors {
        let (placement, obs_opt) = resolve_anchor_placement(parsed, ctx, compat);
        ap.floating_anchors.push(placement);
        if let Some(obs) = obs_opt {
            ap.wrap_obstacles.push(obs);
        }
    }
}
