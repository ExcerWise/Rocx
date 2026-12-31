use super::{
    Arc, AtomPushCtx, BTreeSet, BorderBox, BorderEdgeKind, CharGridSpec, CompatibilityProfile,
    CompatibilityRule, EMPTY_KINSOKU_SETTINGS, EaLayoutEnv, EligibleWordSpaces, EmphasisMark,
    HyphenationSettings, InlineSpacerBox, InlineSpacerKind, JustificationSlot, LayoutError,
    LayoutPassContext, LineAlignSpec, LineAlignTargets, LineAtom, LineBuildCtx, ListMarkerImage,
    NodeId, NoteMarkContext, NumberFormat, ParagraphComposerMode, ParagraphPageInfo,
    ParagraphTextAlignment, PartId, PositionedRun, PositionedRunKind, ResolvePageHfArgs,
    ResolvedInlinePiece, ResolvedListItem, ResolvedParagraphStyle, TextAtom, TextMeasurer,
    UnderlineStyle, VerticalLayoutMode, apply_line_spacing_and_grid, bundled_hyphenator_registry,
    char_script, effective_para_style_with_marker, group_ea_ornament_atoms,
    initial_line0_cursor_offset, is_east_asian_script, is_mid_hangul_word_break,
    line_break_offsets, measure_text_advance, note_ref_run_style, note_separator_rule_width,
    push_piece_as_atom, resolve_note_ref_label, resolve_page_header_footer, shift_run_x,
};

pub(super) fn sum_eligible_space_widths(
    eligible_spaces: &BTreeSet<(usize, usize)>,
    runs: &[PositionedRun],
) -> f64 {
    eligible_spaces
        .iter()
        .filter_map(|&(r_idx, g_idx)| runs.get(r_idx).and_then(|r| r.glyphs.get(g_idx)))
        .map(|g| f64::from(g.advance_pt))
        .sum()
}

pub(super) fn compute_justified_space_extra(
    spec: &LineAlignSpec,
    eligible_spaces: &BTreeSet<(usize, usize)>,
    runs: &[PositionedRun],
    trimmed_max: f64,
) -> Option<f64> {
    if eligible_spaces.is_empty() {
        return None;
    }
    let extra = spec.end_rel - trimmed_max;
    if !spec.word_spacing.enabled {
        if extra > 0.1 {
            return Some(extra);
        }
        if spec.allow_justified_shrink && extra < -0.01 {
            let total_space_w = sum_eligible_space_widths(eligible_spaces, runs);
            if extra >= -(total_space_w * 0.4 + 0.5) {
                return Some(extra);
            }
        }
        return None;
    }
    let total_space_w = sum_eligible_space_widths(eligible_spaces, runs);
    if total_space_w <= 1e-6 {
        return None;
    }
    let desired_pct = f64::from(spec.word_spacing.desired_pct.max(1));
    let base_space_w = total_space_w * (100.0 / desired_pct);
    let min_extra = base_space_w * (f64::from(spec.word_spacing.min_pct) / 100.0) - total_space_w;
    let max_extra = base_space_w * (f64::from(spec.word_spacing.max_pct) / 100.0) - total_space_w;
    if extra > 0.1 {
        let capped = extra.min(max_extra);
        return (capped > 0.01).then_some(capped);
    }
    if extra < -0.01
        && (spec.allow_justified_shrink
            || spec.word_spacing.min_pct < spec.word_spacing.desired_pct)
        && extra >= min_extra - 0.5
    {
        return Some(extra.max(min_extra));
    }
    None
}

pub(super) fn shift_line_horizontal_items(dx: f64, targets: &mut LineAlignTargets<'_>) {
    if dx == 0.0 {
        return;
    }
    for r in targets.runs.iter_mut() {
        shift_run_x(r, dx);
    }
    for s in targets.spacers.iter_mut() {
        s.x_pt += dx;
    }
    for sh in targets.shadings.iter_mut() {
        sh.rect.x0 += dx;
        sh.rect.x1 += dx;
    }
    for ib in targets.inline_borders.iter_mut() {
        ib.rect.x0 += dx;
        ib.rect.x1 += dx;
    }
    for pm in targets.point_marks.iter_mut() {
        pm.x_pt += dx;
    }
    for tl in targets.tab_leaders.iter_mut() {
        tl.rect.x0 += dx;
        tl.rect.x1 += dx;
    }
    if let Some(img) = targets.list_bullet_image.as_deref_mut() {
        img.rect.x0 += dx;
        img.rect.x1 += dx;
    }
}

pub(super) fn trimmed_line_content_max_ignoring_trailing_tab(
    runs: &[PositionedRun],
    spacers: &[InlineSpacerBox],
    word_space_glyphs: &BTreeSet<(usize, usize)>,
) -> Option<f64> {
    let mut non_tab_max = trimmed_line_content_max(runs, &[], word_space_glyphs);
    for sp in spacers {
        if matches!(
            sp.kind,
            InlineSpacerKind::InlineDrawing(_)
                | InlineSpacerKind::AttachmentCard(_)
                | InlineSpacerKind::NoteReference { .. }
        ) {
            let end_x = sp.x_pt + sp.width_pt;
            non_tab_max = Some(non_tab_max.map_or(end_x, |m| m.max(end_x)));
        }
    }
    let last_tab = spacers
        .iter()
        .enumerate()
        .rfind(|(_, s)| s.kind == InlineSpacerKind::Tab)
        .map(|(i, _)| i);
    let mut out = non_tab_max;
    for (idx, sp) in spacers.iter().enumerate() {
        if sp.kind != InlineSpacerKind::Tab {
            continue;
        }
        let is_trailing_empty =
            Some(idx) == last_tab && non_tab_max.is_none_or(|m| m <= sp.x_pt + 1e-6);
        if !is_trailing_empty {
            let end_x = sp.x_pt + sp.width_pt;
            out = Some(out.map_or(end_x, |m| m.max(end_x)));
        }
    }
    out
}

pub(super) fn trimmed_line_content_max(
    runs: &[PositionedRun],
    spacers: &[InlineSpacerBox],
    word_space_glyphs: &BTreeSet<(usize, usize)>,
) -> Option<f64> {
    let mut non_space_max: Option<f64> = None;
    for (r_idx, r) in runs.iter().enumerate() {
        if r.kind == PositionedRunKind::Hidden {
            continue;
        }
        if r.glyphs.is_empty() && r.width_pt > 0.0 {
            let end_x = r.x_pt + r.width_pt;
            non_space_max = Some(non_space_max.map_or(end_x, |m| m.max(end_x)));
            continue;
        }
        for (g_idx, g) in r.glyphs.iter().enumerate() {
            if !word_space_glyphs.contains(&(r_idx, g_idx)) {
                let end_x = f64::from(g.x_pt) + f64::from(g.advance_pt);
                non_space_max = Some(non_space_max.map_or(end_x, |m| m.max(end_x)));
            }
        }
    }
    for sp in spacers {
        if matches!(
            sp.kind,
            InlineSpacerKind::InlineDrawing(_)
                | InlineSpacerKind::AttachmentCard(_)
                | InlineSpacerKind::NoteReference { .. }
                | InlineSpacerKind::Tab
        ) {
            let end_x = sp.x_pt + sp.width_pt;
            non_space_max = Some(non_space_max.map_or(end_x, |m| m.max(end_x)));
        }
    }
    non_space_max
}

pub(super) fn trimmed_line_content_min(
    runs: &[PositionedRun],
    spacers: &[InlineSpacerBox],
    word_space_glyphs: &BTreeSet<(usize, usize)>,
) -> Option<f64> {
    let mut non_space_min: Option<f64> = None;
    for (r_idx, r) in runs.iter().enumerate() {
        if r.kind == PositionedRunKind::Hidden {
            continue;
        }
        if r.glyphs.is_empty() && r.width_pt > 0.0 {
            non_space_min = Some(non_space_min.map_or(r.x_pt, |m| m.min(r.x_pt)));
            continue;
        }
        for (g_idx, g) in r.glyphs.iter().enumerate() {
            if !word_space_glyphs.contains(&(r_idx, g_idx)) {
                let start_x = f64::from(g.x_pt);
                non_space_min = Some(non_space_min.map_or(start_x, |m| m.min(start_x)));
            }
        }
    }
    for sp in spacers {
        if matches!(
            sp.kind,
            InlineSpacerKind::InlineDrawing(_)
                | InlineSpacerKind::AttachmentCard(_)
                | InlineSpacerKind::NoteReference { .. }
                | InlineSpacerKind::Tab
        ) {
            non_space_min = Some(non_space_min.map_or(sp.x_pt, |m| m.min(sp.x_pt)));
        }
    }
    non_space_min
}

pub(super) fn collect_eligible_word_spaces(
    spec: &LineAlignSpec,
    runs: &[PositionedRun],
    spacers: &[InlineSpacerBox],
    word_space_glyphs: &BTreeSet<(usize, usize)>,
    content_max: f64,
) -> Option<EligibleWordSpaces> {
    let mut eligible = BTreeSet::new();
    if spec.is_rtl {
        let min_x = trimmed_line_content_min(runs, spacers, word_space_glyphs)?;
        let first_tab_x = spacers
            .iter()
            .filter(|s| matches!(s.kind, InlineSpacerKind::Tab))
            .map(|s| s.x_pt)
            .fold(f64::INFINITY, f64::min);
        for &(r_idx, g_idx) in word_space_glyphs {
            if let Some(g) = runs.get(r_idx).and_then(|r| r.glyphs.get(g_idx))
                && f64::from(g.x_pt) >= min_x - 1e-3
                && f64::from(g.x_pt) + f64::from(g.advance_pt) <= first_tab_x + 1e-3
            {
                eligible.insert((r_idx, g_idx));
            }
        }
        let left_trim = (min_x - spec.start_rel).max(0.0);
        let effective_end = content_max - left_trim;
        Some(EligibleWordSpaces {
            spaces: eligible,
            effective_end,
            left_trim,
        })
    } else {
        let cutoff = trimmed_line_content_max(runs, spacers, word_space_glyphs)?;
        let last_tab_x = spacers
            .iter()
            .filter(|s| matches!(s.kind, InlineSpacerKind::Tab))
            .map(|s| s.x_pt + s.width_pt)
            .fold(f64::NEG_INFINITY, f64::max);
        for &(r_idx, g_idx) in word_space_glyphs {
            if let Some(g) = runs.get(r_idx).and_then(|r| r.glyphs.get(g_idx))
                && f64::from(g.x_pt) >= last_tab_x - 1e-3
                && f64::from(g.x_pt) < cutoff - 1e-3
            {
                eligible.insert((r_idx, g_idx));
            }
        }
        Some(EligibleWordSpaces {
            spaces: eligible,
            effective_end: cutoff,
            left_trim: 0.0,
        })
    }
}

pub(super) fn slot_orig_right_x(run: &PositionedRun, g_idx: usize) -> f64 {
    if g_idx + 1 == run.glyphs.len() {
        run.x_pt + run.width_pt
    } else {
        let g = &run.glyphs[g_idx];
        f64::from(g.x_pt) + f64::from(g.advance_pt)
    }
}

pub(super) fn justify_inter_glyph_runs(extra_w: f64, align_targets: &mut LineAlignTargets<'_>) {
    let mut targets: Vec<(usize, usize)> = Vec::new();
    for (r_idx, r) in align_targets.runs.iter().enumerate() {
        if r.kind == PositionedRunKind::Hidden || r.glyphs.len() <= 1 {
            continue;
        }
        for (g_idx, g) in r.glyphs.iter().enumerate() {
            if g.advance_pt > 0.0 {
                targets.push((r_idx, g_idx));
            }
        }
    }
    if targets.len() <= 1 {
        return;
    }
    targets.pop();
    let per_slot = extra_w / targets.len() as f64;
    let mut slots = Vec::with_capacity(targets.len());
    for (r_idx, g_idx) in targets {
        let orig_right = slot_orig_right_x(&align_targets.runs[r_idx], g_idx);
        slots.push(JustificationSlot {
            run_idx: r_idx,
            glyph_idx: g_idx,
            orig_right_x: orig_right,
            delta_x: per_slot,
        });
    }
    apply_justification_slots(&slots, align_targets);
}

pub(super) fn justification_delta_at(orig_x: f64, slots: &[JustificationSlot]) -> f64 {
    slots
        .iter()
        .filter(|s| s.orig_right_x <= orig_x + 1e-3)
        .map(|s| s.delta_x)
        .sum()
}

pub(super) fn apply_justification_slots(
    slots: &[JustificationSlot],
    targets: &mut LineAlignTargets<'_>,
) {
    if slots.is_empty() {
        return;
    }

    for (r_idx, r) in targets.runs.iter_mut().enumerate() {
        if r.kind == PositionedRunKind::Hidden {
            r.x_pt += justification_delta_at(r.x_pt, slots);
            continue;
        }
        let left_dx: f64 = slots
            .iter()
            .filter(|s| s.run_idx < r_idx)
            .map(|s| s.delta_x)
            .sum();
        let self_dx: f64 = slots
            .iter()
            .filter(|s| s.run_idx == r_idx)
            .map(|s| s.delta_x)
            .sum();
        r.x_pt += left_dx;
        r.width_pt = (r.width_pt + self_dx).max(0.0);

        for (g_idx, g) in Arc::make_mut(&mut r.glyphs).iter_mut().enumerate() {
            let g_shift: f64 = slots
                .iter()
                .filter(|s| (s.run_idx, s.glyph_idx) < (r_idx, g_idx))
                .map(|s| s.delta_x)
                .sum();
            let g_expand: f64 = slots
                .iter()
                .filter(|s| s.run_idx == r_idx && s.glyph_idx == g_idx)
                .map(|s| s.delta_x)
                .sum();
            g.x_pt = (f64::from(g.x_pt) + g_shift) as f32;
            if g_expand != 0.0 {
                g.advance_pt = (f64::from(g.advance_pt) + g_expand) as f32;
            }
        }
    }

    for sp in targets.spacers.iter_mut() {
        sp.x_pt += justification_delta_at(sp.x_pt, slots);
    }
    for pm in targets.point_marks.iter_mut() {
        pm.x_pt += justification_delta_at(pm.x_pt, slots);
    }
    for sh in targets.shadings.iter_mut() {
        let dl = justification_delta_at(sh.rect.x0, slots);
        let dr = justification_delta_at(sh.rect.x1, slots);
        sh.rect.x0 += dl;
        sh.rect.x1 += dr;
    }
    for ib in targets.inline_borders.iter_mut() {
        if ib.edge == BorderEdgeKind::Bar {
            continue;
        }
        let dl = justification_delta_at(ib.rect.x0, slots);
        let dr = justification_delta_at(ib.rect.x1, slots);
        ib.rect.x0 += dl;
        ib.rect.x1 += dr;
    }
}

pub(super) fn run_aligned_baseline_y(
    align: ParagraphTextAlignment,
    line_baseline: f64,
    max_asc: f64,
    max_desc: f64,
    run: &PositionedRun,
) -> f64 {
    match align {
        ParagraphTextAlignment::Auto | ParagraphTextAlignment::Baseline => line_baseline,
        ParagraphTextAlignment::Top => (line_baseline - max_asc) + run.ascent_pt,
        ParagraphTextAlignment::Center => {
            line_baseline + ((max_desc - max_asc) - (run.descent_pt - run.ascent_pt)) * 0.5
        }
        ParagraphTextAlignment::Bottom => (line_baseline + max_desc) - run.descent_pt,
    }
}

pub(super) fn compute_line_vertical_metrics(
    runs: &[PositionedRun],
    spacers: &[InlineSpacerBox],
    list_bullet_image: Option<&ListMarkerImage>,
    max_line_gap_pt: f64,
    ctx: &LineBuildCtx<'_>,
) -> (f64, f64, f64, f64) {
    let space_for_ul = ctx.compat.applies(CompatibilityRule::SpaceForUnderline);
    let mut max_asc = list_bullet_image.map_or(0.0_f64, |img| img.rect.height());
    let mut max_desc = 0.0_f64;
    for r in runs {
        if r.kind == PositionedRunKind::Hidden {
            continue;
        }
        let em_pad = if r.emphasis_mark != EmphasisMark::None {
            f64::from(r.font_size_pt) * 0.24
        } else {
            0.0
        };
        let em_top = match r.emphasis_mark {
            EmphasisMark::Dot | EmphasisMark::Comma | EmphasisMark::Circle => em_pad,
            EmphasisMark::None | EmphasisMark::UnderDot => 0.0,
        };
        let em_bot = match r.emphasis_mark {
            EmphasisMark::UnderDot => em_pad,
            EmphasisMark::None | EmphasisMark::Dot | EmphasisMark::Comma | EmphasisMark::Circle => {
                0.0
            }
        };
        let shift_up = f64::from(r.baseline_shift_pt).max(0.0);
        let shift_dn = (-f64::from(r.baseline_shift_pt)).max(0.0);
        max_asc = max_asc.max(r.ascent_pt + shift_up + em_top);
        let ul_extra = if space_for_ul && r.underline != UnderlineStyle::None {
            (f64::from(r.font_size_pt) * 0.1).max(1.5)
        } else {
            0.0
        };
        max_desc = max_desc.max(r.descent_pt + shift_dn + ul_extra + em_bot);
    }
    for sp in spacers {
        match &sp.kind {
            InlineSpacerKind::InlineDrawing(_) | InlineSpacerKind::AttachmentCard(_) => {
                max_asc = max_asc.max(sp.height_pt);
            }
            InlineSpacerKind::Equation(Some(mb)) => {
                max_asc = max_asc.max(mb.ascent_pt);
                max_desc = max_desc.max(mb.descent_pt);
            }
            InlineSpacerKind::Ruby(Some(rb)) => {
                max_asc = max_asc.max(rb.ascent_pt);
                max_desc = max_desc.max(rb.descent_pt);
            }
            _ => {}
        }
    }
    if max_asc <= 0.0 {
        if ctx.empty_height_pt <= 0.0 {
            return (0.0, 0.0, 0.0, 0.0);
        }
        max_asc = ctx.empty_ascent_pt;
        max_desc = (ctx.empty_height_pt - ctx.empty_ascent_pt).max(2.0);
    }
    let eff_gap = if ctx.compat.applies(CompatibilityRule::NoLeading)
        || ctx.compat.applies(CompatibilityRule::SuppressTopSpacingWP)
    {
        0.0
    } else {
        max_line_gap_pt.max(0.0)
    };
    let mut natural = (max_asc + max_desc + eff_gap).max(1.0);
    if ctx
        .compat
        .applies(CompatibilityRule::TruncateFontHeightsLikeWP6)
    {
        max_asc = max_asc.floor().max(1.0);
        max_desc = max_desc.floor().max(0.0);
        natural = natural.floor().max(1.0);
    }
    let preserve_exact_baseline = ctx
        .compat
        .applies(CompatibilityRule::PreserveExactLineBaseline);
    let (h, baseline) = apply_line_spacing_and_grid(
        &ctx.para_style.line_spacing,
        natural,
        max_asc,
        max_desc,
        preserve_exact_baseline,
        ctx.grid_pitch_pt,
    );
    (max_asc, max_desc, h, baseline)
}

pub(crate) fn measure_pieces_min_max_width(
    pieces: &[ResolvedInlinePiece],
    para_style: &ResolvedParagraphStyle,
    marker: Option<&ResolvedListItem>,
    default_tab_stop_pt: f64,
    compat: &CompatibilityProfile,
    measurer: &dyn TextMeasurer,
    note_ctx: NoteMarkContext<'_>,
) -> Result<(f64, f64), LayoutError> {
    let eff_style = effective_para_style_with_marker(para_style, marker);
    let dummy_part = PartId::new("word/document.xml").expect("valid part id");
    let mut atoms = Vec::new();
    let mut dummy_text = String::new();
    let mut dummy_proof = Vec::new();
    let mut dummy_anchors = Vec::new();
    {
        let ea_env = EaLayoutEnv {
            part_id: &dummy_part,
            paragraph_id: NodeId(0),
            compat,
            measurer,
            vertical_mode: VerticalLayoutMode::Horizontal,
            is_rtl: eff_style.bidi(),
        };
        let mut push_ctx = AtomPushCtx {
            part_id: &dummy_part,
            paragraph_id: NodeId(0),
            measurer,
            read_env: None,
            textbox_depth: 0,
            layout_tbx: None,
            floating_anchors: &mut dummy_anchors,
            atoms: &mut atoms,
            visible_text: &mut dummy_text,
            proof_chunks: &mut dummy_proof,
            web_layout: false,
            ea_env: &ea_env,
            anchor_rel_bounds: None,
        };
        for piece in pieces {
            push_piece_as_atom(piece, &mut push_ctx)?;
        }
        group_ea_ornament_atoms(&mut atoms, &ea_env)?;
    }
    let para_has_cjk = atoms.iter().any(|atom| match atom {
        LineAtom::Text(t) => t.text.chars().any(|c| is_east_asian_script(char_script(c))),
        _ => false,
    });
    let ctx = LineBuildCtx {
        part_id: &dummy_part,
        paragraph_id: NodeId(0),
        para_style: &eff_style,
        marker,
        col_width: 100_000.0,
        default_tab_stop_pt,
        compat,
        measurer,
        empty_ascent_pt: 11.0,
        empty_height_pt: 14.0,
        para_has_cjk,
        grid_pitch_pt: None,
        char_grid: CharGridSpec::default(),
        default_ea_font_size_pt: 10.0,
        kinsoku_settings: EMPTY_KINSOKU_SETTINGS,
        default_ea_lang: None,
        note_marks: note_ctx.note_marks,
        active_note_id: note_ctx.active_note_id,
        display_math_align: None,
        change_markers: &[],
        ppr_change_author: None,
        has_section_break: false,
        no_wrap: false,
        vertical_mode: VerticalLayoutMode::Horizontal,
        paragraph_composer: ParagraphComposerMode::Greedy,
        hyphenation: HyphenationSettings::default(),
        hyphenators: bundled_hyphenator_registry(),
    };
    let indent_extra = (eff_style.indent_left_pt + eff_style.indent_right_pt).max(0.0);
    let mut max_w = 0.0_f64;
    let mut min_w = 0.0_f64;
    let mut cur_line_w = initial_line0_cursor_offset(&ctx)?;
    for atom in &atoms {
        match atom {
            LineAtom::Break(_) => {
                max_w = max_w.max(cur_line_w);
                cur_line_w = 0.0;
            }
            LineAtom::Tab(_) => {
                let next_tab =
                    ((cur_line_w / default_tab_stop_pt).floor() + 1.0) * default_tab_stop_pt;
                cur_line_w = next_tab.max(cur_line_w);
            }
            LineAtom::Drawing(d) => {
                cur_line_w += d.width_pt;
                min_w = min_w.max(d.width_pt);
            }
            LineAtom::AttachmentCard(c) => {
                let w = c.card.rect.width();
                cur_line_w += w;
                min_w = min_w.max(w);
            }
            LineAtom::Math(m) => {
                let w = m.math.rect.width();
                cur_line_w += w;
                min_w = min_w.max(w);
            }
            LineAtom::Ruby(rb) => {
                let w = rb.ruby.inline_width_pt;
                cur_line_w += w;
                min_w = min_w.max(w);
            }
            LineAtom::OrnamentGroup(og) => {
                cur_line_w += og.width_pt;
                min_w = min_w.max(og.width_pt);
            }
            LineAtom::NoteRef(nr) => {
                let label = resolve_note_ref_label(nr, ctx.note_marks, ctx.active_note_id);
                let nr_style = note_ref_run_style(nr);
                let w = if label.is_empty() {
                    0.0
                } else {
                    measure_text_advance(&ctx, &label, &nr_style)?
                };
                cur_line_w += w;
                min_w = min_w.max(w);
            }
            LineAtom::NoteSeparator(ns) => {
                let w = note_separator_rule_width(ctx.col_width, ns.is_continuation);
                cur_line_w += w;
                min_w = min_w.max(w);
            }
            LineAtom::Text(txt) => {
                let w = measure_text_advance(&ctx, &txt.text, &txt.style)?;
                cur_line_w += w;
                min_w = min_w.max(measure_text_atom_min_word_w(&ctx, txt)?);
            }
            LineAtom::Hidden(_) | LineAtom::SoftHyphen(_) | LineAtom::BidiControl(_) => {}
        }
    }
    max_w = max_w.max(cur_line_w) + indent_extra;
    min_w = (min_w + indent_extra).min(max_w);
    Ok((min_w, max_w))
}

pub(super) fn measure_text_atom_min_word_w(
    ctx: &LineBuildCtx<'_>,
    txt: &TextAtom,
) -> Result<f64, LayoutError> {
    let word_wrap = ctx.para_style.word_wrap();
    let mut min_w = 0.0_f64;
    let mut prev_b = 0usize;
    for b_idx in line_break_offsets(&txt.text) {
        if word_wrap && b_idx < txt.text.len() && is_mid_hangul_word_break(&txt.text, b_idx) {
            continue;
        }
        if b_idx > prev_b && b_idx <= txt.text.len() {
            let word = txt.text[prev_b..b_idx].trim();
            if !word.is_empty() {
                min_w = min_w.max(measure_text_advance(ctx, word, &txt.style)?);
            }
        }
        prev_b = b_idx;
    }
    Ok(min_w)
}

pub(super) fn line_horizontal_bounds(
    runs: &[PositionedRun],
    spacers: &[InlineSpacerBox],
    inline_borders: &[BorderBox],
    list_bullet_image: Option<&ListMarkerImage>,
    default_x: f64,
) -> (f64, f64) {
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    if let Some(img) = list_bullet_image {
        min_x = min_x.min(img.rect.x0);
        max_x = max_x.max(img.rect.x1);
    }
    for r in runs {
        if r.kind == PositionedRunKind::Hidden {
            continue;
        }
        min_x = min_x.min(r.x_pt);
        max_x = max_x.max(r.x_pt + r.width_pt);
    }
    for sp in spacers {
        if sp.width_pt > 0.0 && !matches!(sp.kind, InlineSpacerKind::Tab) {
            min_x = min_x.min(sp.x_pt);
            max_x = max_x.max(sp.x_pt + sp.width_pt);
        }
    }
    for ib in inline_borders {
        if ib.edge == BorderEdgeKind::NoteSeparator {
            min_x = min_x.min(ib.rect.x0);
            max_x = max_x.max(ib.rect.x1);
        }
    }
    if min_x.is_finite() && max_x.is_finite() {
        (min_x, max_x)
    } else {
        (default_x, default_x)
    }
}

pub(super) fn prewarm_static_hf_cache(pass: &mut LayoutPassContext<'_>) -> Result<(), LayoutError> {
    let dummy_info = ParagraphPageInfo {
        page_index: 0,
        display_page_number: 1,
        formatted_page_number: "1".to_owned(),
        section_index: 0,
        section_page_count: 1,
        page_number_format: NumberFormat::Decimal,
        chapter_prefix: None,
    };
    let mut cached_pairs: BTreeSet<(PartId, u64)> = BTreeSet::new();
    for (sec_idx, spec) in pass.section_specs.iter().enumerate() {
        let (eff_l, eff_r) = crate::section::effective_page_lr_margins(spec, 1);
        let width = (spec.width_pt - eff_l - eff_r).max(36.0);
        let wkey = (width * 1_000.0).round().max(1.0) as u64;
        let Some(slots) = pass.hf_catalog.section_slots.get(sec_idx) else {
            continue;
        };
        for slot_pid in slots.iter().flatten() {
            if let Some(part) = pass.hf_catalog.parts.get(slot_pid)
                && !part.has_dynamic_fields
                && !part.flow_blocks.is_empty()
                && cached_pairs.insert((part.part_id.clone(), wkey))
            {
                let _ = resolve_page_header_footer(
                    ResolvePageHfArgs {
                        catalog: pass.hf_catalog,
                        cache: crate::header_footer::HfCacheAccess::Mutable(pass.hf_cache),
                        section_index: sec_idx,
                        spec,
                        section_page_index: 0,
                        page_info: &dummy_info,
                        settlement: pass.prev_settlement,
                        is_pass_two: pass.is_pass_two,
                        is_blank_filler: false,
                    },
                    pass.read,
                    None,
                )?;
            }
        }
    }
    Ok(())
}
