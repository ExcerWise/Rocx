use super::{
    Arc, AtomPushCtx, BTreeMap, BTreeSet, BlockBox, BuildParagraphInput, BuiltParagraphLines, Cow,
    DEFAULT_FONT_FAMILY, DocumentViewMode, DropCapLayoutSpec, EaLayoutEnv, FlowBuildContext,
    HyphenationSettings, LayoutError, LineAtom, LineBuildCtx, LineSpacing, LineSpacingRule,
    MarkupViewMode, NodeId, NoteMarkContext, NumberFormat, OoxmlElement, ParaCommentSpan,
    ParagraphAlignment, ParagraphPageInfo, ParagraphReflowData, PartId, PrewalkedBlock,
    ProofChunkSpec, ResolvedInlinePiece, ResolvedListItem, ResolvedParagraphStyle, ResolvedTabStop,
    SdtControlBox, StoryFragmentOpts, TabStopAlignment, TextMeasurer, UnicodeScript,
    apply_line_spacing_and_grid, break_atoms_greedy_from_with_start, break_atoms_into_lines,
    bundled_hyphenator_registry, compute_empty_line_metrics, effective_doc_grid_pitch,
    effective_line_alignment, effective_p_pr_for_mode, find_wml_child, group_ea_ornament_atoms,
    is_east_asian_script, is_only_page_break, layout_story_blocks_unbounded_with_depth,
    line_visual_horizontal_bounds, push_piece_as_atom, resolve_heading_level,
    walk_story_blocks_for_mode,
};

pub(super) fn has_right_tab_stop(stops: &[ResolvedTabStop]) -> bool {
    stops.iter().any(|s| s.alignment == TabStopAlignment::Right)
}

pub(super) fn drop_cap_ref_body_line_h(
    drop_style: &ResolvedParagraphStyle,
    next_blk: Option<&PrewalkedBlock>,
    measurer: &dyn TextMeasurer,
    grid_pitch_pt: Option<f64>,
) -> Option<f64> {
    drop_style.drop_cap.as_ref()?;
    let ref_style = match next_blk {
        Some(PrewalkedBlock::Paragraph(np)) if np.para_style.drop_cap.is_none() => &np.para_style,
        _ => drop_style,
    };
    let rs = &ref_style.default_run_style;
    let fam = rs.font_family.as_deref().unwrap_or(DEFAULT_FONT_FAMILY);
    let size = f64::from(rs.font_size_pt.max(1.0));
    let (asc_raw, desc_raw, gap_raw) = measurer.font_line_metrics(fam, size, rs.is_bold());
    let asc = if asc_raw > 0.0 { asc_raw } else { size * 0.8 };
    let desc = if desc_raw > 0.0 { desc_raw } else { size * 0.2 };
    let natural = (asc + desc + gap_raw.max(0.0)).max(1.0);
    let gp = if ref_style.line_spacing.rule == LineSpacingRule::Exact || !ref_style.snap_to_grid() {
        None
    } else {
        grid_pitch_pt
    };
    let (h, _) =
        apply_line_spacing_and_grid(&ref_style.line_spacing, natural, asc, desc, false, gp);
    Some(h)
}

pub(super) fn normalize_drop_cap_style(
    base: &ResolvedParagraphStyle,
    dc: &DropCapLayoutSpec,
    target_total_h: f64,
    measurer: &dyn TextMeasurer,
) -> ResolvedParagraphStyle {
    let _ = dc;
    let mut out = base.clone();
    out.alignment = ParagraphAlignment::Left;
    out.indent_left_pt = 0.0;
    out.indent_right_pt = 0.0;
    out.indent_first_line_pt = 0.0;
    out.indent_hanging_pt = 0.0;
    out.space_before_pt = 0.0;
    out.space_after_pt = 0.0;
    out.line_spacing = LineSpacing::default();
    out.num_id = None;
    out.ilvl = None;
    out.borders = None;
    out.shading_color = None;
    out.shading_pattern = None;
    let fam = out
        .default_run_style
        .font_family
        .as_deref()
        .unwrap_or(DEFAULT_FONT_FAMILY);
    let scaled = scaled_drop_cap_pt(
        fam,
        out.default_run_style.is_bold(),
        target_total_h,
        measurer,
    );
    out.default_run_style.font_size_pt = scaled;
    out.default_run_style.extras_mut().font_size_cs_pt = Some(scaled);
    out
}

pub(super) fn scaled_drop_cap_pt(
    family: &str,
    bold: bool,
    target_total_h: f64,
    measurer: &dyn TextMeasurer,
) -> f32 {
    let (u_asc, u_desc, u_lead) = measurer.font_line_metrics(family, 100.0, bold);
    let unit_h_per_pt = ((u_asc + u_desc + u_lead) / 100.0).max(0.05);
    ((target_total_h / unit_h_per_pt) as f32).clamp(1.0, 1000.0)
}

pub(super) fn scale_drop_cap_pieces<'a>(
    pieces: &'a [ResolvedInlinePiece],
    target_total_h: Option<f64>,
    measurer: &dyn TextMeasurer,
) -> Cow<'a, [ResolvedInlinePiece]> {
    let Some(target_h) = target_total_h else {
        return Cow::Borrowed(pieces);
    };
    let mut cloned = pieces.to_vec();
    for piece in &mut cloned {
        match piece {
            ResolvedInlinePiece::Text { style, .. } | ResolvedInlinePiece::Hidden { style, .. } => {
                let fam = style.font_family.as_deref().unwrap_or(DEFAULT_FONT_FAMILY);
                let scaled = scaled_drop_cap_pt(fam, style.is_bold(), target_h, measurer);
                style.font_size_pt = scaled;
                style.extras_mut().font_size_cs_pt = Some(scaled);
            }
            _ => {}
        }
    }
    Cow::Owned(cloned)
}

pub(super) fn merge_inline_and_tbx_citations(
    inline_positions: &[(usize, String)],
    tbx_positions: &[(usize, String)],
) -> Vec<String> {
    let mut merged = Vec::with_capacity(inline_positions.len() + tbx_positions.len());
    let mut i = 0usize;
    let mut t = 0usize;
    while i < inline_positions.len() || t < tbx_positions.len() {
        let take_inline = match (inline_positions.get(i), tbx_positions.get(t)) {
            (Some((ip, _)), Some((tp, _))) => *ip <= *tp,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => break,
        };
        let tag = if take_inline {
            let tag = &inline_positions[i].1;
            i += 1;
            tag
        } else {
            let tag = &tbx_positions[t].1;
            t += 1;
            tag
        };
        if !merged.iter().any(|existing| existing == tag) {
            merged.push(tag.clone());
        }
    }
    merged
}

pub(crate) fn build_paragraph_lines(
    input: BuildParagraphInput<'_>,
) -> Result<BuiltParagraphLines, LayoutError> {
    let BuildParagraphInput {
        pre,
        pieces,
        marker,
        tc_entries,
        xe_entries,
        seq_entries,
        ta_entries,
        self_stat_words,
        self_stat_chars,
        citation_positions,
        col_width,
        cascade,
        compat,
        measurer,
        style_meta,
        in_table_cell,
        grid_pitch_pt,
        char_grid,
        note_marks,
        active_note_id,
        read_env,
        textbox_depth,
        drop_cap_body_line_h_pt,
        page_info,
        settlement,
        is_pass_two,
        no_wrap,
        vertical_mode: input_vertical_mode,
        first_line_start_override,
        anchor_rel_bounds,
    } = input;
    let base_para_style = effective_para_style_with_marker(&pre.para_style, marker);
    let vertical_mode = if base_para_style.has_explicit_text_direction() {
        base_para_style.text_direction().to_layout_mode()
    } else {
        input_vertical_mode
    };
    let drop_cap_target_h = base_para_style.drop_cap.as_ref().map(|dc| {
        let ref_h = drop_cap_body_line_h_pt.unwrap_or_else(|| {
            compute_empty_line_metrics(&base_para_style, compat, measurer, grid_pitch_pt).0
        });
        f64::from(dc.lines) * ref_h
    });
    let mut para_style = match (base_para_style.drop_cap.as_ref(), drop_cap_target_h) {
        (Some(dc), Some(target_h)) => {
            normalize_drop_cap_style(&base_para_style, dc, target_h, measurer)
        }
        _ => base_para_style,
    };
    let char_indent_unit = char_grid.char_indent_unit_pt(
        f64::from(para_style.default_run_style.font_size_pt),
        cascade.default_ea_font_size_pt(),
    );
    para_style.apply_char_unit_indents(char_indent_unit);
    let is_rtl = para_style.bidi();
    let part_id = pre.story.part_id.clone();
    let paragraph_id = pre.story.element.id;

    let mut atoms = Vec::new();
    let mut floating_anchors = Vec::new();
    let mut visible_text = String::new();
    let mut proof_chunks = Vec::new();
    let mut tbx_proof_chunks: Vec<(NodeId, Vec<ProofChunkSpec>)> = Vec::new();
    let mut tbx_comment_map: BTreeMap<(PartId, NodeId), Vec<ParaCommentSpan>> = BTreeMap::new();
    let default_page_info = ParagraphPageInfo {
        page_index: 0,
        display_page_number: 1,
        formatted_page_number: "1".to_owned(),
        section_index: 0,
        section_page_count: 1,
        page_number_format: NumberFormat::Decimal,
        chapter_prefix: None,
    };
    let effective_page_info = page_info.unwrap_or(&default_page_info);
    let active_piece_idx = std::cell::Cell::new(0usize);
    let mut tbx_citation_tags: Vec<(usize, String)> = Vec::new();
    let mut layout_tbx = |txbx_content: &OoxmlElement,
                          params: crate::drawing::TextboxLayoutParams|
     -> Vec<BlockBox> {
        let Some(env_read) = read_env else {
            return Vec::new();
        };
        let (story_blocks, _) = walk_story_blocks_for_mode(
            &part_id,
            txbx_content,
            env_read.options.markup_mode,
            &env_read.options.markup_filter,
        );
        let collect_comments = env_read.collect_comments_active();
        let mut flow_ctx = FlowBuildContext {
            read: env_read,
            proof_chunks: &mut tbx_proof_chunks,
            comment_spans: collect_comments.then_some(&mut tbx_comment_map),
        };
        match layout_story_blocks_unbounded_with_depth(
            &story_blocks,
            StoryFragmentOpts {
                part_id: &part_id,
                col_width: params.inner_w,
                page_info: effective_page_info,
                settlement,
                is_pass_two,
                note_ctx: NoteMarkContext::default(),
                vertical_mode: params.vert_mode,
                font_scale: params.font_scale,
                ln_spc_reduction: params.ln_spc_reduction,
            },
            &mut flow_ctx,
            params.next_depth,
            None,
        ) {
            Ok(out) => {
                let piece_idx = active_piece_idx.get();
                for tag in out.cited_tags {
                    tbx_citation_tags.push((piece_idx, tag));
                }
                out.blocks
            }
            Err(_) => Vec::new(),
        }
    };

    {
        let ea_env = EaLayoutEnv {
            part_id: &part_id,
            paragraph_id,
            compat,
            measurer,
            vertical_mode,
            is_rtl,
        };
        let web_layout =
            read_env.is_some_and(|r| r.options.view_mode == DocumentViewMode::WebLayout);
        let mut push_ctx = AtomPushCtx {
            part_id: &part_id,
            paragraph_id,
            measurer,
            read_env,
            textbox_depth,
            layout_tbx: Some(&mut layout_tbx),
            floating_anchors: &mut floating_anchors,
            atoms: &mut atoms,
            visible_text: &mut visible_text,
            proof_chunks: &mut proof_chunks,
            web_layout,
            ea_env: &ea_env,
            anchor_rel_bounds,
        };
        let scaled_pieces = scale_drop_cap_pieces(pieces, drop_cap_target_h, measurer);
        for (piece_idx, piece) in scaled_pieces.as_ref().iter().enumerate() {
            active_piece_idx.set(piece_idx);
            push_piece_as_atom(piece, &mut push_ctx)?;
        }
        group_ea_ornament_atoms(&mut atoms, &ea_env)?;
    }
    let citation_tags = merge_inline_and_tbx_citations(&citation_positions, &tbx_citation_tags);

    let tbx_comment_spans: Vec<_> = tbx_comment_map.into_iter().collect();

    let only_page_break = is_only_page_break(&atoms);

    let para_has_cjk = atoms.iter().any(|atom| match atom {
        LineAtom::Text(t) => t.text.chars().any(|c| is_east_asian_script(c.script())),
        _ => false,
    });

    let markup_mode = read_env.map_or(MarkupViewMode::NoMarkup, |r| r.options.markup_mode);
    let has_explicit_jc = effective_p_pr_for_mode(pre.story.p_pr.as_deref(), markup_mode)
        .is_some_and(|ppr| find_wml_child(ppr, "jc").is_some());
    let display_math_align = if has_explicit_jc {
        None
    } else {
        atoms.iter().find_map(|atom| match atom {
            LineAtom::Math(m) if m.is_display => Some(m.align),
            _ => None,
        })
    };

    let heading_level = resolve_heading_level(pre, &para_style, style_meta);
    let effective_grid_pitch = if para_style.drop_cap.is_some() {
        None
    } else {
        effective_doc_grid_pitch(&para_style, grid_pitch_pt, in_table_cell, compat)
    };
    let (mut empty_h, mut empty_asc) =
        compute_empty_line_metrics(&para_style, compat, measurer, effective_grid_pitch);
    if para_style.has_spec_vanish_mark() {
        para_style.space_after_pt = 0.0;
        if atoms.is_empty() {
            empty_h = 0.0;
            empty_asc = 0.0;
        }
    }
    let is_fully_vanished_para = para_style.mark_run_style().is_vanish()
        && atoms.iter().all(|a| matches!(a, LineAtom::Hidden(_)))
        && marker.is_none()
        && floating_anchors.is_empty()
        && para_style.drop_cap.is_none()
        && !para_style.page_break_before()
        && para_style.borders.is_none()
        && para_style.shading_color.is_none()
        && para_style.shading_pattern.is_none();
    if is_fully_vanished_para {
        para_style.space_before_pt = 0.0;
        para_style.space_after_pt = 0.0;
        empty_h = 0.0;
        empty_asc = 0.0;
    }
    let char_grid_pitch_pt = char_grid.char_pitch_pt(cascade.default_ea_font_size_pt());
    let empty_caret_x_rel = compute_empty_caret_x_rel(&para_style, col_width, char_grid_pitch_pt);

    let has_section_break = pre.story.sect_pr.is_some();
    let paragraph_composer = read_env
        .and_then(|r| r.options.paragraph_composer)
        .unwrap_or_else(|| compat.paragraph_composer());
    let hyphenation = read_env.map_or_else(HyphenationSettings::default, |r| r.hyphenation);
    let hyphenators = match read_env {
        Some(r) => r.hyphenators,
        None => bundled_hyphenator_registry(),
    };
    let line_ctx = LineBuildCtx {
        part_id: &part_id,
        paragraph_id,
        para_style: &para_style,
        marker,
        col_width,
        default_tab_stop_pt: cascade.default_tab_stop_pt(),
        compat,
        measurer,
        empty_ascent_pt: empty_asc,
        empty_height_pt: empty_h,
        para_has_cjk,
        grid_pitch_pt: effective_grid_pitch,
        char_grid,
        default_ea_font_size_pt: cascade.default_ea_font_size_pt(),
        kinsoku_settings: cascade.kinsoku_settings(),
        default_ea_lang: cascade.default_east_asia_lang(),
        note_marks,
        active_note_id,
        display_math_align,
        change_markers: &pre.walked.change_markers,
        ppr_change_author: pre.walked.ppr_change_author,
        has_section_break,
        no_wrap,
        vertical_mode,
        paragraph_composer,
        hyphenation,
        hyphenators,
    };
    let (lines, run_in_from_prev_x) = if let Some(x_end) = first_line_start_override {
        let suppressed = BTreeSet::new();
        let (candidate, emergency_flags) =
            break_atoms_greedy_from_with_start(&line_ctx, &atoms, 0, &suppressed, Some(x_end))?;
        let emergency_first = emergency_flags.first().copied().unwrap_or(false);
        if !emergency_first
            && candidate
                .first()
                .is_some_and(|l| l.rect.x1 <= col_width + 0.5)
        {
            (candidate, Some(x_end))
        } else {
            (break_atoms_into_lines(&line_ctx, &atoms)?, None)
        }
    } else {
        (break_atoms_into_lines(&line_ctx, &atoms)?, None)
    };
    if run_in_from_prev_x.is_some() {
        para_style.space_before_pt = 0.0;
    }
    let marker_text = marker
        .filter(|m| m.num_fmt != NumberFormat::Bullet)
        .map(|m| {
            m.marker_text
                .trim()
                .trim_end_matches(['.', ':', ')'])
                .trim()
                .to_owned()
        })
        .filter(|s| !s.is_empty());
    let toc_marker_text = marker
        .filter(|m| !matches!(m.num_fmt, NumberFormat::Bullet | NumberFormat::None))
        .map(|m| m.marker_text.trim().to_owned())
        .filter(|s| !s.is_empty());
    let bookmark_texts = compute_bookmark_texts(
        &pre.walked.bookmark_spans,
        pieces,
        &visible_text,
        pre.walked.total_utf16_len,
    );

    let mut bookmark_starts = pre.story.leading_block_bookmarks.clone();
    bookmark_starts.extend(pre.walked.bookmark_start_ids.iter().cloned());
    let mut bookmark_ends = pre.walked.bookmark_end_ids.clone();
    bookmark_ends.extend(pre.story.trailing_block_bookmark_ends.iter().cloned());

    let has_picture = pre
        .walked
        .tokens
        .iter()
        .any(|t| matches!(t, crate::walker::InlineToken::Drawing { .. }));
    let mut built_sdt_controls: Vec<SdtControlBox> = pre
        .story
        .enclosing_sdts
        .iter()
        .filter(|m| m.is_form_eligible)
        .map(|m| {
            m.to_control_box(
                m.block_full_text.as_deref().unwrap_or(&visible_text),
                m.block_has_picture || has_picture,
            )
        })
        .collect();
    built_sdt_controls.extend(pre.walked.sdt_controls.iter().cloned());

    Ok(BuiltParagraphLines {
        part_id,
        paragraph_id,
        style_id: para_style.style_id.as_deref().map(Arc::from),
        para_style,
        utf16_len: pre.walked.total_utf16_len,
        is_rtl,
        empty_line_height_pt: empty_h,
        empty_baseline_y_pt: empty_asc,
        empty_caret_x_rel,
        vertical_mode,
        inline_budget_pt: col_width,
        lines,
        sdt_controls: built_sdt_controls,
        only_page_break,
        is_toc_synthesized: false,
        heading_level,
        visible_text,
        marker_text,
        toc_marker_text,
        bookmarks: pre.walked.bookmark_spans.clone(),
        bookmark_texts,
        bookmark_starts,
        bookmark_ends,
        tc_entries,
        xe_entries,
        seq_entries,
        ta_entries,
        self_stat_words,
        self_stat_chars,
        citation_tags,
        proof_chunks,
        tbx_proof_chunks,
        floating_anchors,
        comment_spans: pre.walked.comment_spans.clone(),
        tbx_comment_spans,
        run_in_from_prev_x,
        reflow: Box::new(ParagraphReflowData {
            atoms,
            marker_resolved: marker.cloned(),
            default_tab_stop_pt: cascade.default_tab_stop_pt(),
            para_has_cjk,
            effective_grid_pitch,
            char_grid,
            default_ea_font_size_pt: cascade.default_ea_font_size_pt(),
            display_math_align,
            change_markers: pre.walked.change_markers.clone(),
            ppr_change_author: pre.walked.ppr_change_author,
            has_section_break,
        }),
    })
}

pub(super) fn slice_utf16_subrange(text: &str, start_u16: usize, end_u16: usize) -> String {
    let mut out = String::new();
    let mut pos = 0usize;
    for ch in text.chars() {
        let len = ch.len_utf16();
        let next = pos + len;
        if next > start_u16 && pos < end_u16 {
            out.push(ch);
        }
        pos = next;
    }
    out
}

pub(super) fn extract_bookmark_span_text(
    bm_s: u32,
    bm_e: u32,
    pieces: &[ResolvedInlinePiece],
    visible_text: &str,
    total_utf16_len: u32,
) -> String {
    if bm_s == bm_e || (bm_s == 0 && bm_e >= total_utf16_len) {
        return visible_text.trim().to_owned();
    }
    let mut buf = String::new();
    for piece in pieces {
        match piece {
            ResolvedInlinePiece::Text {
                text,
                utf16_start,
                utf16_len,
                ..
            } => {
                if *utf16_len == 0 {
                    if *utf16_start >= bm_s && *utf16_start < bm_e {
                        buf.push_str(text);
                    }
                    continue;
                }
                let p_start = *utf16_start;
                let p_end = p_start.saturating_add(*utf16_len);
                if p_start >= bm_e || p_end <= bm_s {
                    continue;
                }
                if p_start >= bm_s && p_end <= bm_e {
                    buf.push_str(text);
                } else {
                    let text_u16 = text.encode_utf16().count();
                    if text_u16 == *utf16_len as usize {
                        let lo = bm_s.saturating_sub(p_start) as usize;
                        let hi = bm_e.saturating_sub(p_start).min(*utf16_len) as usize;
                        buf.push_str(&slice_utf16_subrange(text, lo, hi));
                    } else {
                        buf.push_str(text);
                    }
                }
            }
            ResolvedInlinePiece::Tab {
                utf16_start,
                utf16_len,
                ..
            } => {
                let p_end = utf16_start.saturating_add((*utf16_len).max(1));
                if *utf16_start < bm_e && p_end > bm_s {
                    buf.push('\t');
                }
            }
            _ => {}
        }
    }
    buf.trim().to_owned()
}

pub(super) fn compute_bookmark_texts(
    bookmarks: &[(String, u32, u32)],
    pieces: &[ResolvedInlinePiece],
    visible_text: &str,
    total_utf16_len: u32,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (name, s, e) in bookmarks {
        let text = extract_bookmark_span_text(*s, *e, pieces, visible_text, total_utf16_len);
        out.insert(name.clone(), text);
    }
    out
}

pub(super) fn compute_empty_caret_x_rel(
    para_style: &ResolvedParagraphStyle,
    col_width: f64,
    char_grid_pitch_pt: Option<f64>,
) -> f64 {
    let (start_rel, end_rel) =
        line_visual_horizontal_bounds(para_style, col_width, 0, char_grid_pitch_pt);
    match effective_line_alignment(para_style) {
        ParagraphAlignment::Center => start_rel + (end_rel - start_rel) * 0.5,
        ParagraphAlignment::Right => end_rel,
        ParagraphAlignment::Both
        | ParagraphAlignment::Distribute
        | ParagraphAlignment::LowKashida
        | ParagraphAlignment::MediumKashida
        | ParagraphAlignment::HighKashida
        | ParagraphAlignment::ThaiDistribute
            if para_style.bidi() =>
        {
            end_rel
        }
        _ => start_rel,
    }
}

pub(super) fn effective_para_style_with_marker(
    base: &ResolvedParagraphStyle,
    marker: Option<&ResolvedListItem>,
) -> ResolvedParagraphStyle {
    let mut out = base.clone();
    if let Some(m) = marker {
        if m.indent.stated_left && !base.indent_left_overrides_num() {
            out.indent_left_pt = m.indent.left_pt;
        }
        if m.indent.stated_right && !base.indent_right_overrides_num() {
            out.indent_right_pt = m.indent.right_pt;
        }
        if m.indent.stated_first_line_offset && !base.indent_first_line_overrides_num() {
            out.indent_hanging_pt = m.indent.hanging_pt;
            out.indent_first_line_pt = m.indent.first_line_pt;
        }
    }
    out
}
