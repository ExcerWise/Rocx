use super::{
    ActiveColumnPage, Arc, BALLOON_FONT_SIZE_PT, BALLOON_LINE_STEP_PT, BALLOON_MAX_LINES,
    BALLOON_MAX_PARAGRAPHS, BALLOON_PARA_GAP_PT, BALLOON_TEXT_WRAP_PT, BTreeMap, BTreeSet,
    BalloonPiece, BalloonRunEmit, BalloonWrappedLine, BlockBox, CommentCollectOut, EmphasisMark,
    FontFallbackSpec, GlyphPositionSlot, LegacyTextEffects, LineNumberCounterState,
    LineNumberPassCfg, LineNumberingSpec, MarkupCatalog, MarkupViewMode, NodeId, PageLayout,
    ParaCommentSpan, PartId, PositionedLineNumber, PositionedRun, PositionedRunExtras,
    PositionedRunKind, Rect, RgbColor, Script, SectionColumnBox, SectionSpec, ShapingOptions,
    TextMeasurer, UnderlineStyle, VerticalAlign, collect_blocks_comments, enter_column_section,
};

pub(super) fn measure_line_number_width(
    text: &str,
    font_family: &str,
    font_size_pt: f32,
    measurer: &dyn TextMeasurer,
) -> f64 {
    let spec = FontFallbackSpec {
        ascii: Some(font_family),
        h_ansi: Some(font_family),
        east_asia: None,
        cs: None,
        hint: None,
    };
    let opts = ShapingOptions {
        font_size_pt: f64::from(font_size_pt),
        ..ShapingOptions::default()
    };
    if let Ok(shaped) = measurer.shape_text(text, &spec, false, Script::Latin, &opts) {
        shaped.width_pt.max(0.0)
    } else {
        text.len() as f64 * f64::from(font_size_pt) * 0.55
    }
}

pub(super) fn compute_line_number_x_pt(
    col_rect: Rect,
    page_width_pt: f64,
    is_rtl_sec: bool,
    distance_twips: Option<i32>,
    label_w: f64,
) -> f64 {
    let distance_pt = distance_twips
        .map_or(18.0, |tw| f64::from(tw) / 20.0)
        .max(0.0);
    if is_rtl_sec {
        let max_left = (page_width_pt - 4.0 - label_w).max(4.0);
        (col_rect.x1 + distance_pt).clamp(4.0, max_left)
    } else {
        let anchor_x = (col_rect.x0 - distance_pt).max(4.0);
        (anchor_x - label_w).max(4.0)
    }
}

pub(super) fn emit_single_line_number(
    num: u32,
    baseline_y_pt: f64,
    col_rect: Rect,
    sec_spec: &SectionSpec,
    ln: LineNumberingSpec,
    cfg: &LineNumberPassCfg<'_>,
    out: &mut Vec<PositionedLineNumber>,
) {
    if ln.count_by > 1 && !num.is_multiple_of(u32::from(ln.count_by)) {
        return;
    }
    let text: Arc<str> = Arc::from(num.to_string());
    let label_w = measure_line_number_width(&text, cfg.font_family, cfg.font_size_pt, cfg.measurer);
    let x_pt = compute_line_number_x_pt(
        col_rect,
        cfg.page_width_pt,
        sec_spec.bidi,
        ln.distance_twips,
        label_w,
    );
    out.push(PositionedLineNumber {
        number: num,
        text,
        x_pt,
        baseline_y_pt,
        font_family: Arc::clone(cfg.font_family),
        font_size_pt: cfg.font_size_pt,
    });
}

pub(super) fn process_col_blocks_line_numbers(
    state: &mut LineNumberCounterState,
    blocks: &[BlockBox],
    col_rect: Rect,
    sec_spec: &SectionSpec,
    cfg: Option<&LineNumberPassCfg<'_>>,
    suppressed: &BTreeSet<NodeId>,
    out: &mut Vec<PositionedLineNumber>,
) {
    let Some(ln) = sec_spec.line_numbering else {
        return;
    };
    for block in blocks {
        let BlockBox::Paragraph(para) = block else {
            continue;
        };
        if suppressed.contains(&para.paragraph_id) {
            continue;
        }
        if !para.lines.is_empty() {
            for line in para.lines.iter() {
                let num = state.next_num;
                state.next_num = state.next_num.saturating_add(1);
                if let Some(c) = cfg {
                    emit_single_line_number(
                        num,
                        line.baseline_y_pt,
                        col_rect,
                        sec_spec,
                        ln,
                        c,
                        out,
                    );
                }
            }
        } else if para.utf16_len == 0 && para.empty_line_height_pt > 0.0 {
            let num = state.next_num;
            state.next_num = state.next_num.saturating_add(1);
            if let Some(c) = cfg {
                emit_single_line_number(
                    num,
                    para.empty_baseline_y_pt,
                    col_rect,
                    sec_spec,
                    ln,
                    c,
                    out,
                );
            }
        }
    }
}

pub(super) fn collect_columns_line_numbers(
    state: &mut LineNumberCounterState,
    columns: &[SectionColumnBox],
    col_sections: &[usize],
    cfg: &LineNumberPassCfg<'_>,
) -> Vec<PositionedLineNumber> {
    let mut page_seen_secs = BTreeSet::new();
    let mut out = Vec::new();
    for (col, &sec_idx) in columns.iter().zip(col_sections.iter()) {
        let Some(sec_spec) = cfg.section_specs.get(sec_idx) else {
            continue;
        };
        enter_column_section(state, &mut page_seen_secs, sec_idx, sec_spec);
        process_col_blocks_line_numbers(
            state,
            &col.blocks,
            col.rect,
            sec_spec,
            Some(cfg),
            cfg.suppressed,
            &mut out,
        );
    }
    out
}

pub(crate) fn advance_active_page_line_counter(
    state: &mut LineNumberCounterState,
    ap: &ActiveColumnPage,
    section_specs: &[SectionSpec],
    suppressed: &BTreeSet<NodeId>,
) {
    if ap.is_blank_filler {
        return;
    }
    let mut page_seen_secs = BTreeSet::new();
    let mut scratch = Vec::new();
    for band in &ap.committed_bands {
        for (c_idx, blocks) in band.col_blocks.iter().enumerate() {
            let sec_idx = band
                .col_section_indices
                .get(c_idx)
                .copied()
                .unwrap_or(band.section_index);
            if let Some(sec_spec) = section_specs.get(sec_idx) {
                enter_column_section(state, &mut page_seen_secs, sec_idx, sec_spec);
                process_col_blocks_line_numbers(
                    state,
                    blocks,
                    Rect::ZERO,
                    sec_spec,
                    None,
                    suppressed,
                    &mut scratch,
                );
            }
        }
    }
    for (c_idx, blocks) in ap.col_blocks.iter().enumerate() {
        let sec_idx = ap
            .col_section_indices
            .get(c_idx)
            .copied()
            .unwrap_or(ap.section_index);
        if let Some(sec_spec) = section_specs.get(sec_idx) {
            enter_column_section(state, &mut page_seen_secs, sec_idx, sec_spec);
            process_col_blocks_line_numbers(
                state,
                blocks,
                Rect::ZERO,
                sec_spec,
                None,
                suppressed,
                &mut scratch,
            );
        }
    }
}

pub(super) fn populate_page_markup(
    page: &mut PageLayout,
    mode: MarkupViewMode,
    show_comments: bool,
    catalog: &MarkupCatalog,
    body_spans: &BTreeMap<(PartId, NodeId), Vec<ParaCommentSpan>>,
    hf_spans: &[((PartId, NodeId), Vec<ParaCommentSpan>)],
) {
    if !matches!(
        mode,
        MarkupViewMode::AllMarkup | MarkupViewMode::SimpleMarkup
    ) {
        return;
    }
    page.author_colors = catalog.author_colors.clone();
    if !show_comments || catalog.comment_authors.is_empty() {
        return;
    }
    let mut out = CommentCollectOut {
        highlights: Vec::new(),
        anchors: Vec::new(),
        seen_anchors: BTreeSet::new(),
    };
    for col in page.columns.iter() {
        collect_blocks_comments(&col.blocks, body_spans, hf_spans, 0, &mut out);
    }
    collect_blocks_comments(&page.footnotes, body_spans, hf_spans, 0, &mut out);
    collect_blocks_comments(&page.endnotes, body_spans, hf_spans, 0, &mut out);
    for hdr in page.headers.iter() {
        collect_blocks_comments(&hdr.blocks, body_spans, hf_spans, 0, &mut out);
    }
    for ftr in page.footers.iter() {
        collect_blocks_comments(&ftr.blocks, body_spans, hf_spans, 0, &mut out);
    }
    for anchor in page.floating_anchors.iter() {
        if let Some(ref db) = anchor.drawing {
            collect_blocks_comments(&db.textbox_blocks, body_spans, hf_spans, 0, &mut out);
        }
    }
    page.comment_highlights = out.highlights;
    page.comment_anchors = out.anchors;
}

pub(super) fn populate_page_comment_balloons(
    page: &mut PageLayout,
    mode: MarkupViewMode,
    catalog: &MarkupCatalog,
    comments_by_id: &BTreeMap<String, rocx_store::CommentSummary>,
    measurer: &dyn TextMeasurer,
) {
    if mode != MarkupViewMode::AllMarkup
        || page.comment_anchors.is_empty()
        || comments_by_id.is_empty()
    {
        return;
    }
    let mut balloons = Vec::with_capacity(page.comment_anchors.len());
    for anchor in &page.comment_anchors {
        let Some(summary) = comments_by_id.get(&anchor.comment_id) else {
            continue;
        };
        let author = if summary.author.trim().is_empty() {
            catalog
                .comment_authors
                .get(&anchor.comment_id)
                .cloned()
                .unwrap_or_else(|| "Reviewer".to_owned())
        } else {
            summary.author.clone()
        };
        let author_color = catalog
            .author_colors
            .get(&author)
            .copied()
            .unwrap_or(rocx_contracts::AuthorColorIndex(0));
        let anchor_x_pt = page
            .comment_highlights
            .iter()
            .filter(|hl| hl.comment_id == anchor.comment_id)
            .map(|hl| hl.x_pt + hl.width_pt)
            .max_by(|a, b| a.total_cmp(b))
            .unwrap_or(page.content_rect.x1);
        let tag = summary
            .initials
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(author.as_str());
        let header_line = format!("Commented [{tag}]:");
        let (runs, content_height_pt) = shape_comment_balloon_runs(
            measurer,
            &anchor.part_id,
            &header_line,
            summary,
            BALLOON_TEXT_WRAP_PT,
        );
        balloons.push(crate::model::CommentBalloonBox {
            comment_id: anchor.comment_id.clone(),
            author,
            author_color,
            anchor_x_pt,
            anchor_y_pt: anchor.anchor_y_pt,
            content_height_pt,
            runs,
        });
    }
    page.comment_balloons = balloons;
}

pub(super) fn shape_balloon_text(
    measurer: &dyn TextMeasurer,
    text: &str,
    font_size_pt: f64,
    style: &rocx_store::CommentRunStyle,
) -> Option<rocx_fonts::ShapedRun> {
    let family = style.font_family.as_deref().unwrap_or("Calibri");
    let spec = FontFallbackSpec {
        ascii: Some(family),
        h_ansi: Some(family),
        east_asia: None,
        cs: Some(family),
        hint: None,
    };
    let opts = ShapingOptions {
        font_size_pt,
        char_scale_pct: 100.0,
        tracking_pt: 0.0,
        optional_ligatures: false,
        kerning_min_pt: None,
        bold: style.bold,
        italic: style.italic,
        small_caps: false,
        ..ShapingOptions::default()
    };
    measurer
        .shape_text(text, &spec, false, Script::Common, &opts)
        .ok()
}

pub(super) fn parse_balloon_rgb(hex: Option<&str>, fallback: RgbColor) -> RgbColor {
    let Some(raw) = hex.map(|s| s.trim().trim_start_matches('#')) else {
        return fallback;
    };
    if raw.len() != 6 {
        return fallback;
    }
    let (Ok(r), Ok(g), Ok(b)) = (
        u8::from_str_radix(&raw[0..2], 16),
        u8::from_str_radix(&raw[2..4], 16),
        u8::from_str_radix(&raw[4..6], 16),
    ) else {
        return fallback;
    };
    RgbColor::new(r, g, b)
}

pub(super) fn tokenize_balloon_text(text: &str) -> Vec<(&str, bool)> {
    let mut out = Vec::new();
    let mut start = None;
    let mut cur_ws = false;
    for (idx, ch) in text.char_indices() {
        let is_ws = ch.is_whitespace();
        match start {
            None => {
                start = Some(idx);
                cur_ws = is_ws;
            }
            Some(s) if is_ws != cur_ws => {
                out.push((&text[s..idx], cur_ws));
                start = Some(idx);
                cur_ws = is_ws;
            }
            Some(_) => {}
        }
    }
    if let Some(s) = start {
        out.push((&text[s..], cur_ws));
    }
    out
}

pub(super) fn append_balloon_piece(cur_line: &mut Vec<BalloonPiece>, piece: BalloonPiece) {
    if let Some(prev) = cur_line.last_mut()
        && prev.style == piece.style
        && prev.hyperlink_target == piece.hyperlink_target
        && prev.is_link == piece.is_link
    {
        prev.text.push_str(&piece.text);
        return;
    }
    cur_line.push(piece);
}

pub(super) fn measure_balloon_token(
    measurer: &dyn TextMeasurer,
    text: &str,
    style: &rocx_store::CommentRunStyle,
) -> f64 {
    shape_balloon_text(measurer, text, f64::from(BALLOON_FONT_SIZE_PT), style)
        .map_or(0.0, |s| s.width_pt)
}

pub(super) fn wrap_rich_comment_paragraph(
    measurer: &dyn TextMeasurer,
    para: &rocx_store::CommentRichParagraph,
    max_width_pt: f64,
    para_break_before: bool,
    out_lines: &mut Vec<BalloonWrappedLine>,
) {
    let indent_pt = para
        .list
        .as_ref()
        .map_or(0.0, |m| 10.0 + f64::from(m.ilvl.min(4)) * 8.0);
    let avail_width = (max_width_pt - indent_pt).max(36.0);
    let mut marker = para.list.as_ref().map(|m| m.marker_text.clone());
    let mut cur_pieces: Vec<BalloonPiece> = Vec::new();
    let mut cur_x = 0.0_f64;
    let mut first_line = true;

    let flush = |pieces: &mut Vec<BalloonPiece>,
                 marker: &mut Option<String>,
                 first_line: &mut bool,
                 out: &mut Vec<BalloonWrappedLine>| {
        out.push(BalloonWrappedLine {
            indent_pt,
            marker: marker.take(),
            pieces: std::mem::take(pieces),
            para_break_before: *first_line && para_break_before,
        });
        *first_line = false;
    };

    for span in &para.spans {
        if out_lines.len() >= BALLOON_MAX_LINES {
            break;
        }
        let is_link = span.hyperlink_url.is_some() || span.hyperlink_anchor.is_some();
        let hyperlink_target = span
            .hyperlink_url
            .as_ref()
            .map(|u| Arc::new(u.clone()))
            .or_else(|| {
                span.hyperlink_anchor
                    .as_ref()
                    .map(|a| Arc::new(format!("#{a}")))
            });
        for (seg_idx, seg_text) in span.text.split('\n').enumerate() {
            if out_lines.len() >= BALLOON_MAX_LINES {
                break;
            }
            if seg_idx > 0 {
                flush(&mut cur_pieces, &mut marker, &mut first_line, out_lines);
                cur_x = 0.0;
                if out_lines.len() >= BALLOON_MAX_LINES {
                    break;
                }
            }
            for (tok, is_ws) in tokenize_balloon_text(seg_text) {
                if out_lines.len() >= BALLOON_MAX_LINES {
                    break;
                }
                if is_ws && cur_pieces.is_empty() {
                    continue;
                }
                let tok_w = measure_balloon_token(measurer, tok, &span.style);
                if !is_ws && !cur_pieces.is_empty() && cur_x + tok_w > avail_width {
                    if let Some(last) = cur_pieces.last_mut()
                        && last.text.chars().all(char::is_whitespace)
                    {
                        cur_pieces.pop();
                    }
                    if !cur_pieces.is_empty() {
                        flush(&mut cur_pieces, &mut marker, &mut first_line, out_lines);
                        cur_x = 0.0;
                    }
                } else if is_ws && cur_x + tok_w > avail_width && !cur_pieces.is_empty() {
                    flush(&mut cur_pieces, &mut marker, &mut first_line, out_lines);
                    cur_x = 0.0;
                    continue;
                }
                append_balloon_piece(
                    &mut cur_pieces,
                    BalloonPiece {
                        text: tok.to_owned(),
                        style: span.style.clone(),
                        hyperlink_target: hyperlink_target.clone(),
                        is_link,
                    },
                );
                cur_x += tok_w;
            }
        }
    }

    if out_lines.len() < BALLOON_MAX_LINES && (!cur_pieces.is_empty() || first_line) {
        flush(&mut cur_pieces, &mut marker, &mut first_line, out_lines);
    }
}

pub(super) fn build_balloon_positioned_run(
    measurer: &dyn TextMeasurer,
    emit: BalloonRunEmit<'_>,
) -> Option<(PositionedRun, f64)> {
    let shaped = shape_balloon_text(
        measurer,
        emit.text,
        f64::from(BALLOON_FONT_SIZE_PT),
        emit.style,
    )?;
    let mut glyphs = Vec::with_capacity(shaped.glyphs.len());
    let mut pen_x = 0.0_f64;
    let baseline_y = emit.y_pt + f64::from(BALLOON_FONT_SIZE_PT) * 0.85;
    for g in &shaped.glyphs {
        glyphs.push(GlyphPositionSlot {
            glyph_id: g.glyph_id,
            cluster_utf16: 0,
            x_pt: (emit.x_pt + pen_x + g.x_offset_pt) as f32,
            y_pt: (baseline_y + g.y_offset_pt) as f32,
            advance_pt: g.x_advance_pt as f32,
            utf16_len: 0,
        });
        pen_x += g.x_advance_pt;
    }
    let width = pen_x.max(shaped.width_pt);
    let default_color = if emit.is_link {
        RgbColor::new(5, 99, 193)
    } else {
        emit.fallback_color
    };
    let color = parse_balloon_rgb(emit.style.color.as_deref(), default_color);
    let underline = if emit.style.underline || emit.is_link {
        UnderlineStyle::Single
    } else {
        UnderlineStyle::None
    };
    let run = PositionedRun {
        part_id: emit.part_id.clone(),
        paragraph_id: NodeId(0),
        utf16_start: 0,
        utf16_len: 0,
        is_rtl: false,
        x_pt: emit.x_pt,
        baseline_y_pt: baseline_y,
        width_pt: width,
        ascent_pt: shaped.ascent_pt,
        descent_pt: shaped.descent_pt,
        font_key: shaped.font_key,
        font_size_pt: BALLOON_FONT_SIZE_PT,
        synthesis: shaped.synthesis,
        color,
        underline,
        underline_color: None,
        strike: false,
        double_strike: false,
        baseline_shift_pt: 0.0,
        vertical_align: VerticalAlign::Baseline,
        kind: PositionedRunKind::Text,
        revision_decoration: None,
        hyperlink_target: emit.hyperlink_target,
        glyphs: Arc::from(glyphs),
        extras: PositionedRunExtras::pack(
            None,
            (!emit.text.is_empty()).then(|| Arc::new(emit.text.to_owned())),
            None,
        ),
        vertical_orientation: rocx_fonts::VerticalRunOrientation::Horizontal,
        emphasis_mark: EmphasisMark::None,
        legacy_effects: LegacyTextEffects::default(),
    };
    Some((run, width))
}

pub(super) fn fallback_rich_paragraphs(
    summary: &rocx_store::CommentSummary,
) -> Vec<rocx_store::CommentRichParagraph> {
    if !summary.rich_paragraphs.is_empty() {
        return summary.rich_paragraphs.clone();
    }
    summary
        .text
        .split('\n')
        .map(|line| rocx_store::CommentRichParagraph {
            para_id: None,
            list: None,
            spans: if line.is_empty() {
                Vec::new()
            } else {
                vec![rocx_store::CommentRichSpan {
                    text: line.to_owned(),
                    style: rocx_store::CommentRunStyle::default(),
                    hyperlink_url: None,
                    hyperlink_anchor: None,
                }]
            },
        })
        .collect()
}

pub(super) fn format_balloon_metadata_line(summary: &rocx_store::CommentSummary) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(task) = &summary.task
        && task.is_task
    {
        let box_mark = if task.done { "[x]" } else { "[ ]" };
        let mut label = format!("{box_mark} Task");
        if let Some(assignee) = task.assignee.as_deref().filter(|s| !s.trim().is_empty()) {
            label.push_str(&format!(" ({assignee})"));
        }
        parts.push(label);
    }
    if !summary.reactions.is_empty() {
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for reaction in &summary.reactions {
            *counts.entry(reaction.reaction_type.as_str()).or_insert(0) += 1;
        }
        let joined: Vec<String> = counts
            .into_iter()
            .map(|(kind, count)| {
                if count > 1 {
                    format!("{kind}x{count}")
                } else {
                    kind.to_owned()
                }
            })
            .collect();
        parts.push(joined.join(" "));
    }
    (!parts.is_empty()).then(|| parts.join(" | "))
}

pub(super) fn shape_comment_balloon_runs(
    measurer: &dyn TextMeasurer,
    part_id: &PartId,
    header_line: &str,
    summary: &rocx_store::CommentSummary,
    max_width_pt: f64,
) -> (Arc<[PositionedRun]>, f64) {
    let mut runs = Vec::new();
    let mut y_offset = 0.0_f64;

    let header_style = rocx_store::CommentRunStyle {
        bold: true,
        ..rocx_store::CommentRunStyle::default()
    };
    if let Some((run, _)) = build_balloon_positioned_run(
        measurer,
        BalloonRunEmit {
            part_id,
            text: header_line,
            style: &header_style,
            x_pt: 0.0,
            y_pt: y_offset,
            fallback_color: RgbColor::new(40, 40, 40),
            hyperlink_target: None,
            is_link: false,
        },
    ) {
        runs.push(run);
    }
    y_offset += BALLOON_LINE_STEP_PT;

    let paragraphs = fallback_rich_paragraphs(summary);
    let mut wrapped_lines = Vec::new();
    for (idx, para) in paragraphs.iter().take(BALLOON_MAX_PARAGRAPHS).enumerate() {
        if wrapped_lines.len() >= BALLOON_MAX_LINES {
            break;
        }
        wrap_rich_comment_paragraph(measurer, para, max_width_pt, idx > 0, &mut wrapped_lines);
    }

    let plain_style = rocx_store::CommentRunStyle::default();
    for line in wrapped_lines {
        if line.para_break_before {
            y_offset += BALLOON_PARA_GAP_PT;
        }
        if let Some(marker) = line.marker.as_deref() {
            let marker_x = (line.indent_pt - 9.0).max(0.0);
            if let Some((run, _)) = build_balloon_positioned_run(
                measurer,
                BalloonRunEmit {
                    part_id,
                    text: marker,
                    style: &plain_style,
                    x_pt: marker_x,
                    y_pt: y_offset,
                    fallback_color: RgbColor::new(48, 48, 48),
                    hyperlink_target: None,
                    is_link: false,
                },
            ) {
                runs.push(run);
            }
        }
        let mut cur_x = line.indent_pt;
        for piece in line.pieces {
            if let Some((run, width)) = build_balloon_positioned_run(
                measurer,
                BalloonRunEmit {
                    part_id,
                    text: &piece.text,
                    style: &piece.style,
                    x_pt: cur_x,
                    y_pt: y_offset,
                    fallback_color: RgbColor::new(24, 24, 24),
                    hyperlink_target: piece.hyperlink_target,
                    is_link: piece.is_link,
                },
            ) {
                cur_x += width;
                runs.push(run);
            }
        }
        y_offset += BALLOON_LINE_STEP_PT;
    }

    if let Some(meta_line) = format_balloon_metadata_line(summary) {
        let meta_style = rocx_store::CommentRunStyle {
            italic: true,
            ..rocx_store::CommentRunStyle::default()
        };
        if let Some((run, _)) = build_balloon_positioned_run(
            measurer,
            BalloonRunEmit {
                part_id,
                text: &meta_line,
                style: &meta_style,
                x_pt: 0.0,
                y_pt: y_offset + 1.0,
                fallback_color: RgbColor::new(72, 88, 108),
                hyperlink_target: None,
                is_link: false,
            },
        ) {
            runs.push(run);
            y_offset += BALLOON_LINE_STEP_PT + 1.0;
        }
    }

    (Arc::from(runs), y_offset.max(BALLOON_LINE_STEP_PT))
}
