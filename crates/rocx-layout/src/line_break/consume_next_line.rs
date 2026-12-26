use super::{
    BTreeSet, BreakOpportunity, CompatibilityRule, ConsumeLineOpts, ConsumedLineStep,
    InlineBreakKind, LayoutError, LineAtom, LineBox, LineBuildCtx, LineSplitInputs,
    LogicalLineSpec, MAX_PARAGRAPH_LINES, ParagraphComposerMode, ResolvedRunStyle, Script, TabAtom,
    TabStopAlignment, TextAtom, UnicodeScript, VerticalLayoutMode, apply_split_outcome,
    atom_fits_with_overflow_punct, cjk_boundary_gap, compute_list_marker_metrics,
    compute_marker_pen_next, compute_pic_bullet_size_pt, contains_rtl_char,
    effective_run_font_size, line_available_width, line_start_rel, line_visual_horizontal_bounds,
    linebreaks, materialize_line_boxes, materialize_line_boxes_with_start, measure_text_advance,
    note_ref_run_style, note_separator_rule_width, peek_cross_atom_kinsoku_split,
    resolve_line_top_punct_bonus, resolve_note_ref_label, resolve_tab_stop_for_atom,
    split_text_atom_at_width,
};

pub(super) fn break_atoms_into_lines(
    ctx: &LineBuildCtx<'_>,
    atoms: &[LineAtom],
) -> Result<Vec<LineBox>, LayoutError> {
    if atoms.is_empty() {
        return if ctx.marker.is_some() {
            materialize_line_boxes(ctx, &[(Vec::new(), false, false)])
        } else {
            Ok(Vec::new())
        };
    }

    if ctx.paragraph_composer == ParagraphComposerMode::MultiLine
        && let Some(composed_lines) = crate::composer::compose_atoms_multi_line(ctx, atoms)?
    {
        if composed_lines.len() >= MAX_PARAGRAPH_LINES {
            return Err(LayoutError::ResourceLimitExceeded(format!(
                "paragraph exceeded {MAX_PARAGRAPH_LINES} lines"
            )));
        }
        return materialize_line_boxes(ctx, &composed_lines);
    }

    let suppressed = BTreeSet::new();
    let (lines, _) = break_atoms_greedy_from(ctx, atoms, 0, &suppressed)?;
    Ok(lines)
}

pub(super) fn break_atoms_greedy_from(
    ctx: &LineBuildCtx<'_>,
    atoms: &[LineAtom],
    line_idx_base: usize,
    suppressed_lines: &BTreeSet<usize>,
) -> Result<(Vec<LineBox>, Vec<bool>), LayoutError> {
    break_atoms_greedy_from_with_start(ctx, atoms, line_idx_base, suppressed_lines, None)
}

pub(super) fn break_atoms_greedy_from_with_start(
    ctx: &LineBuildCtx<'_>,
    atoms: &[LineAtom],
    line_idx_base: usize,
    suppressed_lines: &BTreeSet<usize>,
    first_line_start_override: Option<f64>,
) -> Result<(Vec<LineBox>, Vec<bool>), LayoutError> {
    if atoms.is_empty() {
        return if line_idx_base == 0 && ctx.marker.is_some() {
            let lines = materialize_line_boxes_with_start(
                ctx,
                &[(Vec::new(), false, false)],
                0,
                first_line_start_override,
            )?;
            Ok((lines, vec![false]))
        } else {
            Ok((Vec::new(), Vec::new()))
        };
    }

    let mut work: Vec<LineAtom> = atoms.to_vec();
    let mut logical_lines: Vec<LogicalLineSpec> = Vec::new();
    let mut line_idx = line_idx_base;
    let mut atom_idx = 0usize;
    let mut consecutive_hyphens: u16 = 0;

    while atom_idx < work.len() {
        let mut avail = line_available_width(ctx, line_idx);
        let line_start_override = if line_idx == 0 {
            if let Some(over_x) = first_line_start_override {
                let (base_start, _) = line_visual_horizontal_bounds(
                    ctx.para_style,
                    ctx.col_width,
                    0,
                    ctx.char_grid_pitch_pt(),
                );
                avail = (avail - (over_x - base_start).max(0.0)).max(1.0);
                Some(over_x.max(base_start))
            } else {
                None
            }
        } else {
            None
        };
        let limit = ctx.hyphenation.consecutive_hyphen_limit;
        let allow_auto_hyphen = ctx.hyphenation.auto_hyphenation
            && !ctx.para_style.suppress_auto_hyphens()
            && !suppressed_lines.contains(&line_idx)
            && (limit == 0 || consecutive_hyphens < limit);
        let step = consume_next_line_atoms(
            ctx,
            &mut work,
            &mut atom_idx,
            ConsumeLineOpts {
                line_idx,
                avail,
                line_start_override,
                allow_auto_hyphen,
            },
        )?;
        if step.ended_with_hyphen {
            consecutive_hyphens = consecutive_hyphens.saturating_add(1);
        } else {
            consecutive_hyphens = 0;
        }
        logical_lines.push(LogicalLineSpec {
            atoms: step.atoms,
            ended_manual: step.ended_manual,
            ended_page: step.ended_page,
            had_emergency_break: step.had_emergency_break,
        });
        line_idx += 1;
        if line_idx >= MAX_PARAGRAPH_LINES {
            return Err(LayoutError::ResourceLimitExceeded(format!(
                "paragraph exceeded {MAX_PARAGRAPH_LINES} lines"
            )));
        }
    }

    let tuples: Vec<(Vec<LineAtom>, bool, bool)> = logical_lines
        .iter()
        .map(|l| (l.atoms.clone(), l.ended_manual, l.ended_page))
        .collect();
    let emergency_flags: Vec<bool> = logical_lines
        .iter()
        .map(|l| l.had_emergency_break)
        .collect();
    let boxes =
        materialize_line_boxes_with_start(ctx, &tuples, line_idx_base, first_line_start_override)?;
    Ok((boxes, emergency_flags))
}

pub(super) fn consume_next_line_atoms(
    ctx: &LineBuildCtx<'_>,
    work: &mut [LineAtom],
    atom_idx: &mut usize,
    opts: ConsumeLineOpts,
) -> Result<ConsumedLineStep, LayoutError> {
    let ConsumeLineOpts {
        line_idx,
        avail,
        line_start_override,
        allow_auto_hyphen,
    } = opts;
    let mut cur: Vec<LineAtom> = Vec::new();
    let mut cur_w = if line_idx == 0 {
        initial_line0_cursor_offset(ctx)?
    } else {
        0.0
    };
    let mut prev_text_end: Option<(char, ResolvedRunStyle)> = None;
    let mut top_punct_checked = false;

    while *atom_idx < work.len() {
        match work[*atom_idx].clone() {
            LineAtom::Break(brk) => {
                cur.push(LineAtom::Break(brk.clone()));
                *atom_idx += 1;
                return Ok(ConsumedLineStep::plain(
                    cur,
                    brk.kind == InlineBreakKind::Line,
                    brk.kind == InlineBreakKind::Page,
                ));
            }
            LineAtom::Hidden(h) => {
                cur.push(LineAtom::Hidden(h));
                *atom_idx += 1;
            }
            LineAtom::SoftHyphen(sh) => {
                cur.push(LineAtom::SoftHyphen(sh));
                *atom_idx += 1;
            }
            LineAtom::BidiControl(bc) => {
                cur.push(LineAtom::BidiControl(bc));
                *atom_idx += 1;
            }
            LineAtom::Tab(tab) => {
                let next_w = advance_cur_w_for_tab(
                    ctx,
                    &tab,
                    line_idx,
                    cur_w,
                    avail,
                    &work[*atom_idx + 1..],
                    line_start_override,
                )?;
                if should_wrap_overflowing_tab(
                    ctx,
                    &cur,
                    cur_w,
                    next_w,
                    avail,
                    &work[*atom_idx + 1..],
                )? {
                    return Ok(ConsumedLineStep::plain(cur, false, false));
                }
                cur_w = next_w;
                cur.push(LineAtom::Tab(tab));
                prev_text_end = None;
                *atom_idx += 1;
            }
            LineAtom::Drawing(d) => {
                if !cur.is_empty() && cur_w + d.width_pt > avail + 1e-6 {
                    return Ok(ConsumedLineStep::plain(cur, false, false));
                }
                cur_w += d.width_pt;
                prev_text_end = None;
                cur.push(LineAtom::Drawing(d));
                *atom_idx += 1;
            }
            LineAtom::AttachmentCard(c) => {
                let w = c.card.rect.width();
                if !cur.is_empty() && cur_w + w > avail + 1e-6 {
                    return Ok(ConsumedLineStep::plain(cur, false, false));
                }
                cur_w += w;
                prev_text_end = None;
                cur.push(LineAtom::AttachmentCard(c));
                *atom_idx += 1;
            }
            LineAtom::Math(m) => {
                let w = m.math.rect.width();
                if !cur.is_empty() && cur_w + w > avail + 1e-6 {
                    return Ok(ConsumedLineStep::plain(cur, false, false));
                }
                cur_w += w;
                prev_text_end = None;
                cur.push(LineAtom::Math(m));
                *atom_idx += 1;
            }
            LineAtom::Ruby(rb) => {
                let w = rb.ruby.inline_width_pt;
                if !cur.is_empty() && cur_w + w > avail + 1e-6 {
                    return Ok(ConsumedLineStep::plain(cur, false, false));
                }
                cur_w += w;
                prev_text_end = None;
                cur.push(LineAtom::Ruby(rb));
                *atom_idx += 1;
            }
            LineAtom::OrnamentGroup(og) => {
                let w = og.width_pt;
                if !cur.is_empty() && cur_w + w > avail + 1e-6 {
                    return Ok(ConsumedLineStep::plain(cur, false, false));
                }
                cur_w += w;
                prev_text_end = None;
                cur.push(LineAtom::OrnamentGroup(og));
                *atom_idx += 1;
            }
            LineAtom::NoteRef(nr) => {
                let label = resolve_note_ref_label(&nr, ctx.note_marks, ctx.active_note_id);
                let nr_style = note_ref_run_style(&nr);
                let w = if label.is_empty() {
                    0.0
                } else {
                    measure_text_advance(ctx, &label, &nr_style)?
                };
                if !cur.is_empty() && cur_w + w > avail + 1e-6 {
                    return Ok(ConsumedLineStep::plain(cur, false, false));
                }
                cur_w += w;
                prev_text_end = None;
                cur.push(LineAtom::NoteRef(nr));
                *atom_idx += 1;
            }
            LineAtom::NoteSeparator(ns) => {
                let w = note_separator_rule_width(ctx.col_width, ns.is_continuation);
                if !cur.is_empty() && cur_w + w > avail + 1e-6 {
                    return Ok(ConsumedLineStep::plain(cur, false, false));
                }
                cur_w += w;
                prev_text_end = None;
                cur.push(LineAtom::NoteSeparator(ns));
                *atom_idx += 1;
            }
            LineAtom::Text(txt) => {
                let boundary_gap = prev_text_end
                    .as_ref()
                    .and_then(|(pc, ps)| {
                        txt.text.chars().next().map(|fc| {
                            cjk_boundary_gap(
                                *pc,
                                ps,
                                fc,
                                &txt.style,
                                ctx.para_style,
                                ctx.compat,
                                ctx.char_grid.grid_type,
                            )
                        })
                    })
                    .unwrap_or(0.0);
                if !top_punct_checked {
                    top_punct_checked = true;
                    cur_w -= resolve_line_top_punct_bonus(ctx, line_idx, &cur, &txt)?;
                }
                let rem = (avail - cur_w - boundary_gap).max(0.0);
                let (full_w, fit_w, fits_line) =
                    if !txt.text.is_empty() && fast_prefix_definitely_overflows(ctx, &txt, rem)? {
                        (0.0, 0.0, false)
                    } else {
                        let full_w = measure_text_advance(ctx, &txt.text, &txt.style)?;
                        let trimmed = txt.text.trim_end_matches(' ');
                        let fit_w = if ctx.compat.applies(CompatibilityRule::WrapTrailSpaces)
                            || trimmed.len() == txt.text.len()
                        {
                            full_w
                        } else {
                            measure_text_advance(ctx, trimmed, &txt.style)?
                        };
                        let fits_line = cur_w + boundary_gap + fit_w <= avail + 1e-6
                            || txt.text.is_empty()
                            || atom_fits_with_overflow_punct(
                                ctx,
                                &txt,
                                cur_w + boundary_gap,
                                fit_w,
                                avail,
                            )?;
                        (full_w, fit_w, fits_line)
                    };
                if fits_line {
                    if let Some(split) = peek_cross_atom_kinsoku_split(
                        ctx,
                        work,
                        *atom_idx,
                        &txt,
                        (cur_w + boundary_gap, fit_w, avail),
                        has_visible_content_before_break(&cur),
                        prev_text_end.as_ref(),
                    )? {
                        return apply_split_outcome(work, atom_idx, cur, split);
                    }
                    cur_w += boundary_gap + full_w;
                    if let Some(last_ch) = txt.text.chars().last() {
                        prev_text_end = Some((last_ch, txt.style.clone()));
                    }
                    cur.push(LineAtom::Text(txt));
                    *atom_idx += 1;
                } else {
                    let split = split_text_atom_at_width(
                        ctx,
                        &txt,
                        LineSplitInputs {
                            cur_w,
                            boundary_gap,
                            avail,
                            rem,
                            line_idx,
                            allow_auto_hyphen,
                            prev_char: prev_text_end.as_ref().map(|(c, _)| *c),
                            cur_atoms: &cur,
                        },
                    )?;
                    return apply_split_outcome(work, atom_idx, cur, split);
                }
            }
        }
    }

    Ok(ConsumedLineStep::plain(cur, false, false))
}

#[cfg_attr(test, allow(dead_code))]
pub(super) fn fast_prefix_definitely_overflows(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
    rem: f64,
) -> Result<bool, LayoutError> {
    if ctx.vertical_mode != VerticalLayoutMode::Horizontal
        || ctx.para_style.bidi()
        || txt.style.letter_spacing_pt < 0.0
        || txt.text.len() <= 256
        || contains_rtl_char(&txt.text)
    {
        return Ok(false);
    }
    let font_sz = f64::from(effective_run_font_size(&txt.style)).max(1.0);
    let char_scale = f64::from(txt.style.horizontal_scale_pct.max(100)) / 100.0;
    let est_bytes = ((rem / (font_sz * 0.25)).ceil() as usize).clamp(128, 768);
    if txt.text.len() <= est_bytes + 64 {
        return Ok(false);
    }
    let mut probe_end = txt.text.ceil_char_boundary(est_bytes);
    let scan_end = txt.text.len().min(probe_end.saturating_add(64));
    if let Some(rel_sp) = txt.text.as_bytes()[probe_end..scan_end]
        .iter()
        .position(|&b| b == b' ')
    {
        probe_end += rel_sp + 1;
    }
    if probe_end >= txt.text.len() {
        return Ok(false);
    }
    let probe_slice = txt.text[..probe_end].trim_end_matches(' ');
    if probe_slice.is_empty() {
        return Ok(false);
    }
    let probe_w = measure_text_advance(ctx, probe_slice, &txt.style)?;
    // Generous safety margin covers hanging punctuation (1.05em) and any cross-boundary kerning.
    let margin = font_sz * 2.5 * char_scale;
    Ok(probe_w > rem + margin + 1e-6)
}

pub(crate) fn initial_line0_cursor_offset(ctx: &LineBuildCtx<'_>) -> Result<f64, LayoutError> {
    let Some(marker) = ctx.marker else {
        return Ok(0.0);
    };
    if marker.marker_text.is_empty() && marker.pic_bullet.is_none() {
        return Ok(0.0);
    }
    let start_rel = line_start_rel(ctx, 0);
    let pen_next = if let Some(ref pb) = marker.pic_bullet {
        let (w, _) = compute_pic_bullet_size_pt(pb, &marker.marker_run_style);
        compute_marker_pen_next(ctx, marker, start_rel, w).0
    } else {
        compute_list_marker_metrics(ctx, marker, start_rel)?.0
    };
    Ok((pen_next - start_rel).max(0.0))
}

pub(super) fn has_visible_content_before_break(atoms: &[LineAtom]) -> bool {
    for atom in atoms {
        match atom {
            LineAtom::Break(_) => return false,
            LineAtom::Drawing(_)
            | LineAtom::AttachmentCard(_)
            | LineAtom::Math(_)
            | LineAtom::Ruby(_)
            | LineAtom::OrnamentGroup(_)
            | LineAtom::NoteRef(_)
            | LineAtom::NoteSeparator(_) => return true,
            LineAtom::Text(t) if !t.text.trim().is_empty() => return true,
            _ => {}
        }
    }
    false
}

pub(super) fn should_wrap_overflowing_tab(
    ctx: &LineBuildCtx<'_>,
    cur: &[LineAtom],
    cur_w: f64,
    next_w: f64,
    avail: f64,
    following_atoms: &[LineAtom],
) -> Result<bool, LayoutError> {
    if cur.is_empty() || cur_w <= 1e-6 {
        return Ok(false);
    }
    if next_w > avail + 1e-6 && has_visible_content_before_break(following_atoms) {
        return Ok(true);
    }
    Ok(measure_first_unbreakable_after_tab(ctx, following_atoms)?
        .is_some_and(|w| next_w + w > avail + 1e-6))
}

pub(super) fn first_linebreak_after_non_space(
    text: &str,
    prior_has_non_space: bool,
    word_wrap: bool,
) -> Option<usize> {
    for (byte_idx, kind) in linebreaks(text) {
        if byte_idx == 0 || byte_idx >= text.len() {
            continue;
        }
        if kind == BreakOpportunity::Mandatory && text[..byte_idx].ends_with('\n') {
            continue;
        }
        if word_wrap && is_mid_hangul_word_break(text, byte_idx) {
            continue;
        }
        if prior_has_non_space || text[..byte_idx].chars().any(|c| c != ' ') {
            return Some(byte_idx);
        }
    }
    None
}

pub(super) fn measure_first_unbreakable_after_tab(
    ctx: &LineBuildCtx<'_>,
    following_atoms: &[LineAtom],
) -> Result<Option<f64>, LayoutError> {
    let mut total_w = 0.0_f64;
    let mut seen_non_space = false;
    let mut prev_text: Option<(char, ResolvedRunStyle)> = None;
    let word_wrap = ctx.para_style.word_wrap()
        && !ctx
            .compat
            .applies(CompatibilityRule::UseWord97LineBreakRules);

    for atom in following_atoms {
        match atom {
            LineAtom::Hidden(_) | LineAtom::SoftHyphen(_) | LineAtom::BidiControl(_) => {}
            LineAtom::Tab(_) | LineAtom::Break(_) => break,
            LineAtom::Drawing(d) => {
                if !seen_non_space {
                    total_w += d.width_pt;
                    seen_non_space = true;
                }
                break;
            }
            LineAtom::AttachmentCard(c) => {
                if !seen_non_space {
                    total_w += c.card.rect.width();
                    seen_non_space = true;
                }
                break;
            }
            LineAtom::Math(m) => {
                if !seen_non_space {
                    total_w += m.math.rect.width();
                    seen_non_space = true;
                }
                break;
            }
            LineAtom::Ruby(rb) => {
                if !seen_non_space {
                    total_w += rb.ruby.inline_width_pt;
                    seen_non_space = true;
                }
                break;
            }
            LineAtom::OrnamentGroup(og) => {
                if !seen_non_space {
                    total_w += og.width_pt;
                    seen_non_space = true;
                }
                break;
            }
            LineAtom::NoteRef(nr) => {
                if !seen_non_space {
                    let label = resolve_note_ref_label(nr, ctx.note_marks, ctx.active_note_id);
                    if !label.is_empty() {
                        total_w += measure_text_advance(ctx, &label, &note_ref_run_style(nr))?;
                        seen_non_space = true;
                    }
                }
                if seen_non_space {
                    break;
                }
            }
            LineAtom::NoteSeparator(ns) => {
                if !seen_non_space {
                    total_w += note_separator_rule_width(ctx.col_width, ns.is_continuation);
                    seen_non_space = true;
                }
                break;
            }
            LineAtom::Text(txt) => {
                if txt.text.is_empty() {
                    continue;
                }
                if !seen_non_space && txt.text.starts_with(' ') {
                    return Ok(None);
                }
                let gap = prev_text
                    .as_ref()
                    .and_then(|(pc, ps)| {
                        txt.text.chars().next().map(|fc| {
                            cjk_boundary_gap(
                                *pc,
                                ps,
                                fc,
                                &txt.style,
                                ctx.para_style,
                                ctx.compat,
                                ctx.char_grid.grid_type,
                            )
                        })
                    })
                    .unwrap_or(0.0);
                if let Some(split_b) =
                    first_linebreak_after_non_space(&txt.text, seen_non_space, word_wrap)
                {
                    let slice = txt.text[..split_b].trim_end_matches(' ');
                    if !slice.is_empty() {
                        total_w += gap + measure_text_advance(ctx, slice, &txt.style)?;
                        seen_non_space = true;
                    }
                    break;
                }
                let has_non_space_atom = txt.text.chars().any(|c| c != ' ');
                if has_non_space_atom && txt.text.ends_with(' ') {
                    let trimmed = txt.text.trim_end_matches(' ');
                    total_w += gap + measure_text_advance(ctx, trimmed, &txt.style)?;
                    seen_non_space = true;
                    break;
                }
                if has_non_space_atom {
                    seen_non_space = true;
                }
                total_w += gap + measure_text_advance(ctx, &txt.text, &txt.style)?;
                if let Some(last_ch) = txt.text.chars().last() {
                    prev_text = Some((last_ch, txt.style.clone()));
                }
            }
        }
    }

    Ok(seen_non_space.then_some(total_w))
}

pub(super) fn advance_cur_w_for_tab(
    ctx: &LineBuildCtx<'_>,
    tab: &TabAtom,
    line_idx: usize,
    cur_w: f64,
    avail: f64,
    following_atoms: &[LineAtom],
    line_start_override: Option<f64>,
) -> Result<f64, LayoutError> {
    let line_start = line_start_override.unwrap_or_else(|| line_start_rel(ctx, line_idx));
    let line_end = line_start + avail;
    let pen_abs = cur_w + line_start;
    let stop = resolve_tab_stop_for_atom(tab, pen_abs, ctx);
    let stop_pos = if stop.alignment == TabStopAlignment::Right && tab.positional.is_none() {
        stop.position_pt.min(line_end)
    } else {
        stop.position_pt
    };
    let seg_start_abs = match stop.alignment {
        TabStopAlignment::Left
        | TabStopAlignment::Num
        | TabStopAlignment::Clear
        | TabStopAlignment::Bar => stop_pos.max(pen_abs),
        TabStopAlignment::Center => {
            let (seg_w, _) = measure_following_tab_segment(ctx, following_atoms, false)?;
            (stop_pos - seg_w * 0.5).max(pen_abs)
        }
        TabStopAlignment::Right => {
            let (seg_w, _) = measure_following_tab_segment(ctx, following_atoms, false)?;
            (stop_pos - seg_w).max(pen_abs)
        }
        TabStopAlignment::Decimal => {
            let (seg_w, dec_off) = measure_following_tab_segment(ctx, following_atoms, true)?;
            let offset = dec_off.unwrap_or(seg_w);
            (stop_pos - offset).max(pen_abs)
        }
    };
    Ok((seg_start_abs - line_start).max(cur_w))
}

pub(super) fn measure_following_tab_segment(
    ctx: &LineBuildCtx<'_>,
    following_atoms: &[LineAtom],
    find_decimal: bool,
) -> Result<(f64, Option<f64>), LayoutError> {
    let mut seg_w = 0.0_f64;
    let mut dec_off: Option<f64> = None;
    let mut prev_text: Option<(char, ResolvedRunStyle)> = None;

    for atom in following_atoms {
        match atom {
            LineAtom::Tab(_) | LineAtom::Break(_) => break,
            LineAtom::Hidden(_) | LineAtom::SoftHyphen(_) | LineAtom::BidiControl(_) => {}
            LineAtom::Drawing(d) => {
                seg_w += d.width_pt;
                prev_text = None;
            }
            LineAtom::AttachmentCard(c) => {
                seg_w += c.card.rect.width();
                prev_text = None;
            }
            LineAtom::Math(m) => {
                seg_w += m.math.rect.width();
                prev_text = None;
            }
            LineAtom::Ruby(rb) => {
                seg_w += rb.ruby.inline_width_pt;
                prev_text = None;
            }
            LineAtom::OrnamentGroup(og) => {
                seg_w += og.width_pt;
                prev_text = None;
            }
            LineAtom::NoteRef(nr) => {
                let label = nr.note_id.to_string();
                seg_w += measure_text_advance(ctx, &label, &nr.style)?;
                prev_text = None;
            }
            LineAtom::NoteSeparator(ns) => {
                seg_w += note_separator_rule_width(ctx.col_width, ns.is_continuation);
                prev_text = None;
            }
            LineAtom::Text(txt) => {
                let gap = prev_text
                    .as_ref()
                    .and_then(|(pc, ps)| {
                        txt.text.chars().next().map(|fc| {
                            cjk_boundary_gap(
                                *pc,
                                ps,
                                fc,
                                &txt.style,
                                ctx.para_style,
                                ctx.compat,
                                ctx.char_grid.grid_type,
                            )
                        })
                    })
                    .unwrap_or(0.0);
                if find_decimal
                    && dec_off.is_none()
                    && let Some(dot_byte) = memchr::memchr(b'.', txt.text.as_bytes())
                {
                    let before_dot = &txt.text[..dot_byte];
                    let before_w = measure_text_advance(ctx, before_dot, &txt.style)?;
                    dec_off = Some(seg_w + gap + before_w);
                }
                let w = measure_text_advance(ctx, &txt.text, &txt.style)?;
                seg_w += gap + w;
                if let Some(last_ch) = txt.text.chars().last() {
                    prev_text = Some((last_ch, txt.style.clone()));
                }
            }
        }
    }

    Ok((seg_w, dec_off))
}

/// Extracts the maximal alphabetic/hyphenated word span inside `slice`, trimming outer punctuation and spaces.
pub(crate) fn extract_hyphenatable_word(slice: &str) -> Option<(usize, &str)> {
    let trimmed_end = slice.trim_end_matches(' ');
    if trimmed_end.is_empty() {
        return None;
    }
    let start = trimmed_end
        .char_indices()
        .find(|&(_, ch)| ch.is_alphabetic())
        .map(|(i, _)| i)?;
    let end = trimmed_end
        .char_indices()
        .rfind(|&(_, ch)| ch.is_alphabetic())
        .map(|(i, ch)| i + ch.len_utf8())?;
    if start >= end {
        return None;
    }
    let core = &trimmed_end[start..end];
    if !core
        .chars()
        .all(|ch| ch.is_alphabetic() || matches!(ch, '-' | '\'' | '’' | '\u{00AD}'))
    {
        return None;
    }
    Some((start, core))
}

pub(crate) fn is_mid_hangul_word_break(text: &str, byte_idx: usize) -> bool {
    let Some(prev) = text[..byte_idx].chars().next_back() else {
        return false;
    };
    let Some(next) = text[byte_idx..].chars().next() else {
        return false;
    };
    prev.script() == Script::Hangul && next.script() == Script::Hangul
}

pub(crate) fn is_ea_opening_punct(ch: char) -> bool {
    matches!(
        ch,
        '「' | '『'
            | '（'
            | '【'
            | '〈'
            | '《'
            | '〔'
            | '｛'
            | '［'
            | '〘'
            | '〖'
            | '〝'
            | '‘'
            | '“'
    )
}

pub(crate) fn is_ea_overflow_punct(ch: char) -> bool {
    matches!(
        ch,
        '、' | '。'
            | '，'
            | '．'
            | '！'
            | '？'
            | '：'
            | '；'
            | '」'
            | '』'
            | '）'
            | '】'
            | '〉'
            | '》'
            | '〕'
            | '｝'
            | '］'
            | '・'
            | '…'
            | '‥'
            | '〜'
            | '～'
    )
}
