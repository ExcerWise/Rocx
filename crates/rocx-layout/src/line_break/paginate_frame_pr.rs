use super::{
    ActiveColumnPage, AnchorPlacement, Arc, BTreeMap, BlockBox, BuiltParagraphLines,
    CommentCollectOut, CompatibilityProfile, CropRectFraction, DrawingBox, DrawingWrapKind,
    DrawingWrapPaddingPt, DrawingWrapText, DropCapLayoutSpec, DropCapMode, FieldSettlementState,
    FrameAlign, FrameHAnchor, FrameHeightRule, FrameVAnchor, FrameWrap, InlineSpacerKind,
    LayoutError, LineBox, MAX_LAYOUT_PAGES, MAX_TABLE_DEPTH, NodeId,
    POINT_COMMENT_HIGHLIGHT_WIDTH_PT, PageCommentAnchor, PaginationCursor, ParaCommentSpan,
    ParagraphBorderSuppression, ParagraphBox, PartId, PendingSectionItem,
    PositionedCommentHighlight, PositionedRunKind, PrewalkedSubDocument, Rect, ResolvedFramePr,
    SUBDOC_CARD_GAP_PT, SUBDOC_CARD_HEIGHT_PT, ShapeStrokeDash, SubDocumentBox, TableBox,
    WrapObstacle, advance_column_or_page_cursor, advance_y_past_full_width_obstacles,
    at_column_top, border_group_matches, build_paragraph_decorations_with_suppression,
    compute_inter_paragraph_gap, line_has_column_break, next_para_continues_border_group,
    para_top_border_pad_pt, record_settled_para_metadata, resolve_sdt_controls_for_fragment,
    shift_blocks_xy, should_collapse_contextual, start_new_page_with_oracle, translate_line_box,
};

pub(super) fn collect_blocks_comments(
    blocks: &[BlockBox],
    body_spans: &BTreeMap<(PartId, NodeId), Vec<ParaCommentSpan>>,
    hf_spans: &[((PartId, NodeId), Vec<ParaCommentSpan>)],
    depth: usize,
    out: &mut CommentCollectOut,
) {
    if depth > MAX_TABLE_DEPTH {
        return;
    }
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                collect_para_comments(p, body_spans, hf_spans, depth, out);
            }
            BlockBox::Table(t) => collect_table_comments(t, body_spans, hf_spans, depth, out),
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn collect_table_comments(
    t: &TableBox,
    body_spans: &BTreeMap<(PartId, NodeId), Vec<ParaCommentSpan>>,
    hf_spans: &[((PartId, NodeId), Vec<ParaCommentSpan>)],
    depth: usize,
    out: &mut CommentCollectOut,
) {
    for row in t.rows.iter() {
        for cell in row.cells.iter() {
            collect_blocks_comments(&cell.blocks, body_spans, hf_spans, depth + 1, out);
        }
    }
}

pub(super) fn lookup_para_comment_spans<'a>(
    part_id: &PartId,
    paragraph_id: NodeId,
    body_spans: &'a BTreeMap<(PartId, NodeId), Vec<ParaCommentSpan>>,
    hf_spans: &'a [((PartId, NodeId), Vec<ParaCommentSpan>)],
) -> Option<&'a [ParaCommentSpan]> {
    if let Some(v) = body_spans.get(&(part_id.clone(), paragraph_id)) {
        return Some(v);
    }
    hf_spans
        .iter()
        .find(|((pid, nid), _)| pid == part_id && *nid == paragraph_id)
        .map(|(_, v)| v.as_slice())
}

pub(super) fn collect_para_comments(
    p: &ParagraphBox,
    body_spans: &BTreeMap<(PartId, NodeId), Vec<ParaCommentSpan>>,
    hf_spans: &[((PartId, NodeId), Vec<ParaCommentSpan>)],
    depth: usize,
    out: &mut CommentCollectOut,
) {
    if let Some(spans) = lookup_para_comment_spans(&p.part_id, p.paragraph_id, body_spans, hf_spans)
    {
        for sp in spans {
            append_para_comment_span(p, sp, out);
        }
    }
    for line in p.lines.iter() {
        for spacer in line.spacers.iter() {
            if let InlineSpacerKind::InlineDrawing(Some(db)) = &spacer.kind {
                collect_blocks_comments(&db.textbox_blocks, body_spans, hf_spans, depth + 1, out);
            }
        }
    }
}

pub(super) fn append_point_comment_highlight(
    p: &ParagraphBox,
    sp: &ParaCommentSpan,
    out: &mut CommentCollectOut,
) {
    if let Some(line) = p
        .lines
        .iter()
        .find(|l| sp.utf16_start >= l.utf16_start && sp.utf16_start <= l.utf16_end)
    {
        let (caret_x, _) = crate::query::caret_x_and_dir_on_line(p, line, sp.utf16_start);
        let x0 = (caret_x - POINT_COMMENT_HIGHLIGHT_WIDTH_PT * 0.5).max(p.content_rect.x0);
        let height_pt = if line.rect.height() > 0.1 {
            line.rect.height()
        } else {
            p.empty_line_height_pt.max(10.0)
        };
        out.highlights.push(PositionedCommentHighlight {
            comment_id: sp.comment_id.clone(),
            x_pt: x0,
            y_pt: line.rect.y0,
            width_pt: POINT_COMMENT_HIGHLIGHT_WIDTH_PT,
            height_pt,
            author_color: sp.author_color,
        });
    } else if p.lines.is_empty() && sp.is_start_paragraph {
        let x0 =
            (p.empty_caret_x_pt - POINT_COMMENT_HIGHLIGHT_WIDTH_PT * 0.5).max(p.content_rect.x0);
        out.highlights.push(PositionedCommentHighlight {
            comment_id: sp.comment_id.clone(),
            x_pt: x0,
            y_pt: p.content_rect.y0,
            width_pt: POINT_COMMENT_HIGHLIGHT_WIDTH_PT,
            height_pt: p.empty_line_height_pt.max(10.0),
            author_color: sp.author_color,
        });
    }
}

pub(super) fn append_para_comment_span(
    p: &ParagraphBox,
    sp: &ParaCommentSpan,
    out: &mut CommentCollectOut,
) {
    let before_len = out.highlights.len();
    if sp.utf16_start < sp.utf16_end {
        for line in p.lines.iter() {
            for (x0, x1) in
                crate::query::line_x_intervals_for_utf16_range(line, sp.utf16_start, sp.utf16_end)
            {
                out.highlights.push(PositionedCommentHighlight {
                    comment_id: sp.comment_id.clone(),
                    x_pt: x0,
                    y_pt: line.rect.y0,
                    width_pt: x1 - x0,
                    height_pt: line.rect.height(),
                    author_color: sp.author_color,
                });
            }
        }
    }
    if out.highlights.len() == before_len && sp.is_start_paragraph {
        append_point_comment_highlight(p, sp, out);
    }
    if sp.is_start_paragraph
        && !out.seen_anchors.contains(&sp.comment_id)
        && let Some(anchor_y_pt) = find_anchor_y_in_para(p, sp.utf16_start, sp.utf16_end)
    {
        out.seen_anchors.insert(sp.comment_id.clone());
        out.anchors.push(PageCommentAnchor {
            comment_id: sp.comment_id.clone(),
            part_id: p.part_id.clone(),
            paragraph_id: p.paragraph_id,
            anchor_y_pt,
        });
    }
}

pub(super) fn find_anchor_y_in_para(
    p: &ParagraphBox,
    utf16_start: u32,
    utf16_end: u32,
) -> Option<f64> {
    if p.lines.is_empty() {
        return Some(p.content_rect.y0);
    }
    if utf16_start < utf16_end
        && let Some(line) = p
            .lines
            .iter()
            .find(|l| utf16_start >= l.utf16_start && utf16_start < l.utf16_end)
    {
        return Some(line.rect.y0);
    }
    p.lines
        .iter()
        .find(|l| utf16_start >= l.utf16_start && utf16_start <= l.utf16_end)
        .map(|l| l.rect.y0)
}

pub(super) fn at_column_or_drop_cap_pair_top(ap: Option<&ActiveColumnPage>) -> bool {
    at_column_top(ap) || ap.is_some_and(|p| p.drop_cap_pair_active)
}

pub(super) fn tight_drop_cap_line_bounds(line: &LineBox) -> (f64, f64) {
    let mut x0 = f64::INFINITY;
    let mut x1 = f64::NEG_INFINITY;
    for r in line.runs.iter() {
        if r.kind == PositionedRunKind::Hidden {
            continue;
        }
        x0 = x0.min(r.x_pt);
        x1 = x1.max(r.x_pt + r.width_pt);
    }
    if !x0.is_finite() || !x1.is_finite() {
        (0.0, 0.0)
    } else {
        (x0, x1)
    }
}

pub(super) fn shift_drop_cap_lines(
    src_lines: &[LineBox],
    drop_x0: f64,
    drop_y0: f64,
    empty_line_height_pt: f64,
) -> (Vec<LineBox>, f64, f64) {
    let mut drop_w = 0.0_f64;
    for line in src_lines {
        let (lx0, lx1) = tight_drop_cap_line_bounds(line);
        drop_w = drop_w.max((lx1 - lx0).max(0.0));
    }
    let mut out = Vec::with_capacity(src_lines.len());
    let mut cur_y = drop_y0;
    for line in src_lines {
        let (lx0, _) = tight_drop_cap_line_bounds(line);
        let mut shifted = line.clone();
        let line_h = shifted.rect.height().max(0.0);
        let dx = drop_x0 - lx0;
        let dy = cur_y - shifted.rect.y0;
        translate_line_box(&mut shifted, dx, dy);
        shifted.rect = Rect::new(drop_x0, cur_y, drop_x0 + drop_w, cur_y + line_h);
        out.push(shifted);
        cur_y += line_h;
    }
    let total_h = if out.is_empty() {
        empty_line_height_pt
    } else {
        (cur_y - drop_y0).max(0.0)
    };
    (out, drop_w, total_h)
}

pub(super) fn drop_cap_initial_gap(
    ap: Option<&ActiveColumnPage>,
    p: &BuiltParagraphLines,
    next_para_opt: Option<&BuiltParagraphLines>,
    fixed_spacing: bool,
) -> f64 {
    let Some(page) = ap else {
        return 0.0;
    };
    let is_top = at_column_top(Some(page));
    let ref_para = next_para_opt
        .filter(|np| np.para_style.drop_cap.is_none() && !np.para_style.page_break_before())
        .unwrap_or(p);
    compute_inter_paragraph_gap(
        page.last_para_in_col.as_deref(),
        ref_para,
        is_top,
        fixed_spacing,
    )
    .0
}

pub(super) fn push_drop_cap_wrap_obstacle(
    ap: &mut ActiveColumnPage,
    drop_rtl: bool,
    drop_rect: Rect,
    col_bounds: (f64, f64),
    dc: &DropCapLayoutSpec,
    next_para_opt: Option<&BuiltParagraphLines>,
) {
    let (col_x0, col_x1) = col_bounds;
    let max_span_h = next_para_opt
        .and_then(|np| np.lines.first())
        .map(|l| f64::from(dc.lines) * l.rect.height())
        .unwrap_or_else(|| drop_rect.height());
    let obs_h = (drop_rect.height().min(max_span_h) - 0.75).max(1.0);
    let (obs_x0, obs_x1) = if drop_rtl {
        ((drop_rect.x0 - dc.distance_pt).max(col_x0), col_x1)
    } else {
        (col_x0, (drop_rect.x1 + dc.distance_pt).min(col_x1))
    };
    let outer_rect = Rect::new(obs_x0, drop_rect.y0, obs_x1, drop_rect.y0 + obs_h);
    ap.wrap_obstacles.push(WrapObstacle {
        outer_rect,
        wrap_kind: DrawingWrapKind::Square,
        wrap_text: DrawingWrapText::BothSides,
        dist: DrawingWrapPaddingPt::default(),
        polygon_pt: Arc::from(Vec::new()),
    });
}

pub(super) fn paginate_drop_cap_paragraph(
    pages_in_prog: &mut Vec<ActiveColumnPage>,
    mut cursor: PaginationCursor<'_>,
    p: &Arc<BuiltParagraphLines>,
    next_para_opt: Option<&BuiltParagraphLines>,
    settlement: &mut FieldSettlementState,
    dc: &DropCapLayoutSpec,
) -> Result<(), LayoutError> {
    if let Some(ap) = pages_in_prog.last_mut() {
        ap.drop_cap_pair_active = false;
        if let Some(prev_clear_y) = ap.drop_cap_min_clear_y.take() {
            ap.cursor_y = ap.cursor_y.max(prev_clear_y);
        }
    }
    if !cursor.virtual_unbounded
        && p.para_style.page_break_before()
        && !at_column_top(pages_in_prog.last())
    {
        *cursor.page_num_counter += 1;
        *cursor.sec_page_idx += 1;
        start_new_page_with_oracle(
            pages_in_prog,
            cursor.sec_spec,
            cursor.sec_idx,
            *cursor.sec_page_idx,
            *cursor.page_num_counter,
            false,
            cursor.oracle,
        )?;
    }

    let (_, raw_w, raw_h) = shift_drop_cap_lines(&p.lines, 0.0, 0.0, p.empty_line_height_pt);
    let mut gap =
        drop_cap_initial_gap(pages_in_prog.last(), p, next_para_opt, cursor.fixed_spacing);
    if !cursor.virtual_unbounded
        && let Some(ap) = pages_in_prog.last()
    {
        let col_bottom = ap.col_bottom_pt();
        if !at_column_top(Some(ap)) && ap.cursor_y + gap + raw_h > col_bottom + 0.5 {
            advance_column_or_page_cursor(pages_in_prog, &mut cursor)?;
            gap = 0.0;
        }
    }

    let Some(ap) = pages_in_prog.last_mut() else {
        return Err(LayoutError::InvalidDefinition(
            "missing active page for drop cap".to_owned(),
        ));
    };
    let col_idx = ap.cur_col_idx;
    let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[col_idx].x_offset_pt;
    let col_x1 = col_x0 + ap.spec.columns[col_idx].width_pt;
    let drop_y0 = ap.cursor_y + gap;
    let drop_rtl = p.is_rtl || next_para_opt.is_some_and(|np| np.is_rtl);
    let drop_x0 = match (dc.mode, drop_rtl) {
        (DropCapMode::Dropped, false) => col_x0,
        (DropCapMode::Dropped, true) => col_x1 - raw_w,
        (DropCapMode::InMargin, false) => col_x0 - raw_w - dc.distance_pt,
        (DropCapMode::InMargin, true) => col_x1 + dc.distance_pt,
        (DropCapMode::None, _) => col_x0,
    };

    let (placed_lines, drop_w, drop_h) =
        shift_drop_cap_lines(&p.lines, drop_x0, drop_y0, p.empty_line_height_pt);
    let drop_y1 = drop_y0 + drop_h;
    let drop_rect = Rect::new(drop_x0, drop_y0, drop_x0 + drop_w, drop_y1);
    let lines_arc: Arc<[LineBox]> = Arc::from(placed_lines);
    let sdt_controls = resolve_sdt_controls_for_fragment(
        &p.sdt_controls,
        &lines_arc,
        drop_rect,
        drop_x0,
        drop_y0 + p.empty_baseline_y_pt,
        p.empty_line_height_pt,
    );
    ap.col_blocks[col_idx].push(BlockBox::Paragraph(Arc::new(ParagraphBox {
        part_id: p.part_id.clone(),
        paragraph_id: p.paragraph_id,
        style_id: p.style_id.clone(),
        rect: drop_rect,
        content_rect: drop_rect,
        utf16_len: p.utf16_len,
        is_rtl: p.is_rtl,
        empty_line_height_pt: p.empty_line_height_pt,
        empty_baseline_y_pt: drop_y0 + p.empty_baseline_y_pt,
        empty_caret_x_pt: drop_x0,
        lines: lines_arc,
        borders: Arc::from(Vec::new()),
        shadings: Arc::from(Vec::new()),
        proof_spans: Arc::from(Vec::new()),
        proof_squiggles: Arc::from(Vec::new()),
        space_before_collapsed_pt: gap,
        space_after_collapsed_pt: 0.0,
        contextual_spacing_applied: false,
        keep_next: p.para_style.keep_next(),
        keep_lines: p.para_style.keep_lines(),
        page_break_before: p.para_style.page_break_before(),
        redacted: p.para_style.redacted(),
        vertical_mode: p.vertical_mode,
        sdt_controls,
    })));

    let has_col_brk = p.lines.last().is_some_and(line_has_column_break);
    let has_pg_brk = p.lines.last().is_some_and(|l| l.ended_by_page_break);
    let paired = !p.reflow.has_section_break
        && !has_col_brk
        && !has_pg_brk
        && next_para_opt.is_some_and(|np| {
            np.para_style.drop_cap.is_none()
                && (cursor.virtual_unbounded || !np.para_style.page_break_before())
        });
    if paired {
        if dc.mode == DropCapMode::Dropped {
            push_drop_cap_wrap_obstacle(
                ap,
                drop_rtl,
                drop_rect,
                (col_x0, col_x1),
                dc,
                next_para_opt,
            );
        }
        ap.cursor_y = drop_y0;
        ap.drop_cap_min_clear_y = Some(drop_y1);
        ap.drop_cap_pair_active = true;
    } else {
        ap.cursor_y = drop_y1;
        ap.last_para_in_col = Some(Arc::clone(p));
        ap.drop_cap_min_clear_y = None;
        ap.drop_cap_pair_active = false;
    }
    record_settled_para_metadata(pages_in_prog.last(), p, cursor.collect_tc, settlement);
    if !cursor.virtual_unbounded {
        if has_pg_brk {
            *cursor.page_num_counter += 1;
            *cursor.sec_page_idx += 1;
            start_new_page_with_oracle(
                pages_in_prog,
                cursor.sec_spec,
                cursor.sec_idx,
                *cursor.sec_page_idx,
                *cursor.page_num_counter,
                false,
                cursor.oracle,
            )?;
        } else if has_col_brk {
            advance_column_or_page_cursor(pages_in_prog, &mut cursor)?;
        }
    }
    Ok(())
}

pub(super) fn paginate_subdocument_item(
    pages: &mut Vec<ActiveColumnPage>,
    mut cursor: PaginationCursor<'_>,
    subdoc: &PrewalkedSubDocument,
    compat: &CompatibilityProfile,
) -> Result<(), LayoutError> {
    if let Some(ap) = pages.last_mut() {
        ap.sync_for_horizontal_flow();
        ap.drop_cap_pair_active = false;
        if let Some(clear_y) = ap.drop_cap_min_clear_y.take() {
            ap.cursor_y = ap.cursor_y.max(clear_y);
        }
        if !at_column_top(Some(ap))
            && let Some(prev_p) = ap.last_para_in_col.as_deref()
        {
            ap.cursor_y += prev_p.para_style.space_after_pt;
        }
        ap.last_para_in_col = None;
        ap.continued_border_para = None;
    }

    for _ in 0..MAX_LAYOUT_PAGES {
        let Some(ap_ro) = pages.last() else {
            return Ok(());
        };
        let is_top = at_column_top(Some(ap_ro));
        let col_idx = ap_ro.cur_col_idx;
        let col_x0 = ap_ro.spec.margin_left_pt + ap_ro.spec.columns[col_idx].x_offset_pt;
        let col_w = ap_ro.spec.columns[col_idx].width_pt;
        let col_bottom = ap_ro.col_bottom_pt();
        let gap = if is_top { 0.0 } else { SUBDOC_CARD_GAP_PT };
        let y0 = if cursor.virtual_unbounded {
            ap_ro.cursor_y + gap
        } else {
            advance_y_past_full_width_obstacles(
                col_x0,
                col_w,
                ap_ro.cursor_y + gap,
                SUBDOC_CARD_HEIGHT_PT,
                &ap_ro.wrap_obstacles,
                compat,
            )
        };
        if !cursor.virtual_unbounded && !is_top && y0 + SUBDOC_CARD_HEIGHT_PT > col_bottom + 0.5 {
            advance_column_or_page_cursor(pages, &mut cursor)?;
            continue;
        }
        if let Some(ap) = pages.last_mut() {
            let rect = Rect::new(col_x0, y0, col_x0 + col_w, y0 + SUBDOC_CARD_HEIGHT_PT);
            ap.col_blocks[col_idx].push(BlockBox::SubDocument(Arc::new(SubDocumentBox {
                part_id: subdoc.part_id.clone(),
                node_id: subdoc.node_id,
                rel_id: subdoc.rel_id.clone(),
                target_path: subdoc.target_path.clone(),
                rect,
                locked: subdoc.locked,
            })));
            ap.cursor_y = rect.y1;
            ap.last_para_in_col = None;
            ap.continued_border_para = None;
        }
        return Ok(());
    }
    Ok(())
}

pub(super) fn frame_group_natural_width_pt(p: &BuiltParagraphLines) -> f64 {
    let mut max_w = 0.0_f64;
    for line in &p.lines {
        let mut line_max_x = 0.0_f64;
        for r in line.runs.iter() {
            line_max_x = line_max_x.max(r.x_pt + r.width_pt);
        }
        for sp in line.spacers.iter() {
            line_max_x = line_max_x.max(sp.x_pt + sp.width_pt);
        }
        max_w = max_w.max(line_max_x);
    }
    max_w + p.para_style.indent_left_pt + p.para_style.indent_right_pt
}

pub(super) fn paginate_frame_pr_group(
    pages_in_prog: &mut Vec<ActiveColumnPage>,
    mut cursor: PaginationCursor<'_>,
    group: &[PendingSectionItem],
    fp: &ResolvedFramePr,
    compat: &CompatibilityProfile,
    settlement: &mut FieldSettlementState,
) -> Result<(), LayoutError> {
    if let Some(ap) = pages_in_prog.last_mut() {
        ap.drop_cap_pair_active = false;
        if let Some(clear_y) = ap.drop_cap_min_clear_y.take() {
            ap.cursor_y = ap.cursor_y.max(clear_y);
        }
    }
    if !cursor.virtual_unbounded
        && let Some(first_p) = group.first().and_then(|item| match item {
            PendingSectionItem::Paragraph { para, .. } => Some(para),
            _ => None,
        })
        && first_p.para_style.page_break_before()
        && !at_column_top(pages_in_prog.last())
    {
        *cursor.page_num_counter += 1;
        *cursor.sec_page_idx += 1;
        start_new_page_with_oracle(
            pages_in_prog,
            cursor.sec_spec,
            cursor.sec_idx,
            *cursor.sec_page_idx,
            *cursor.page_num_counter,
            false,
            cursor.oracle,
        )?;
    }

    let Some(ap0) = pages_in_prog.last() else {
        return Ok(());
    };
    let col_idx = ap0.cur_col_idx;
    let col_w = ap0.spec.columns[col_idx].width_pt;
    let frame_w = fp.width_pt.unwrap_or_else(|| {
        let nat = group
            .iter()
            .filter_map(|item| match item {
                PendingSectionItem::Paragraph { para, .. } => {
                    Some(frame_group_natural_width_pt(para))
                }
                _ => None,
            })
            .fold(0.0_f64, f64::max);
        if nat > 1.0 {
            nat.clamp(18.0, col_w)
        } else {
            col_w
        }
    });

    let mut local_blocks: Vec<BlockBox> = Vec::with_capacity(group.len());
    let mut local_y = 0.0_f64;
    let mut prev_p: Option<&BuiltParagraphLines> = None;
    for (g_idx, item) in group.iter().enumerate() {
        let PendingSectionItem::Paragraph { para: p, .. } = item else {
            continue;
        };
        let (gap, sb_col, ctx_applied) =
            compute_inter_paragraph_gap(prev_p, p, g_idx == 0, cursor.fixed_spacing);
        let prev_same = prev_p.is_some_and(|pr| border_group_matches(pr, p));
        let pad_t = para_top_border_pad_pt(p, prev_same);
        let y0 = local_y + gap + pad_t;
        let next_p = group.get(g_idx + 1).and_then(|n| match n {
            PendingSectionItem::Paragraph { para, .. } => Some(para.as_ref()),
            _ => None,
        });
        let suppress_bottom = next_para_continues_border_group(p, next_p);
        let (lines_vec, content_rect, _) = if p.lines.is_empty() {
            let h = p.empty_line_height_pt;
            (Vec::new(), Rect::new(0.0, y0, frame_w, y0 + h), y0 + h)
        } else {
            let mut shifted = Vec::with_capacity(p.lines.len());
            let mut cy = y0;
            for src in &p.lines {
                let lh = src.rect.height();
                let mut lb = src.clone();
                translate_line_box(&mut lb, 0.0, cy);
                shifted.push(lb);
                cy += lh;
            }
            (shifted, Rect::new(0.0, y0, frame_w, cy), cy)
        };
        let (borders, shadings, outer_rect) = build_paragraph_decorations_with_suppression(
            prev_p,
            p,
            content_rect,
            local_blocks.last_mut(),
            ParagraphBorderSuppression {
                suppress_top: prev_same,
                suppress_bottom,
                allow_between: prev_same,
                ..ParagraphBorderSuppression::default()
            },
        );
        let ctx_after = next_p.is_some_and(|np| should_collapse_contextual(p, np));
        let sa_col = if ctx_after {
            0.0
        } else {
            p.para_style.space_after_pt
        };
        let lines_arc: Arc<[LineBox]> = Arc::from(lines_vec);
        let sdt_controls = resolve_sdt_controls_for_fragment(
            &p.sdt_controls,
            &lines_arc,
            content_rect,
            p.empty_caret_x_rel,
            y0 + p.empty_baseline_y_pt,
            p.empty_line_height_pt,
        );
        local_blocks.push(BlockBox::Paragraph(Arc::new(ParagraphBox {
            part_id: p.part_id.clone(),
            paragraph_id: p.paragraph_id,
            style_id: p.style_id.clone(),
            rect: outer_rect,
            content_rect,
            utf16_len: p.utf16_len,
            is_rtl: p.is_rtl,
            empty_line_height_pt: p.empty_line_height_pt,
            empty_baseline_y_pt: y0 + p.empty_baseline_y_pt,
            empty_caret_x_pt: p.empty_caret_x_rel,
            lines: lines_arc,
            borders: Arc::from(borders),
            shadings: Arc::from(shadings),
            proof_spans: Arc::from(Vec::new()),
            proof_squiggles: Arc::from(Vec::new()),
            space_before_collapsed_pt: sb_col,
            space_after_collapsed_pt: sa_col,
            contextual_spacing_applied: ctx_applied,
            keep_next: p.para_style.keep_next(),
            keep_lines: p.para_style.keep_lines(),
            page_break_before: p.para_style.page_break_before(),
            redacted: p.para_style.redacted(),
            vertical_mode: p.vertical_mode,
            sdt_controls,
        })));
        local_y = outer_rect.y1;
        prev_p = Some(p.as_ref());
    }
    let content_h = local_y.max(12.0);
    let frame_h = match fp.h_rule {
        FrameHeightRule::Exact => fp.height_pt.unwrap_or(content_h),
        FrameHeightRule::AtLeast => content_h.max(fp.height_pt.unwrap_or(0.0)),
        FrameHeightRule::Auto => content_h,
    };

    if !cursor.virtual_unbounded
        && fp.v_anchor == FrameVAnchor::Text
        && let Some(ap_ro) = pages_in_prog.last()
    {
        let usable_h = ap_ro.col_bottom_pt() - ap_ro.raw_eff_top_pt;
        let col_bottom = ap_ro.col_bottom_pt();
        let y_rel = fp.y_pt.unwrap_or(0.0);
        if !at_column_top(Some(ap_ro))
            && ap_ro.cursor_y + y_rel + frame_h > col_bottom + 0.5
            && frame_h <= usable_h + 0.5
        {
            advance_column_or_page_cursor(pages_in_prog, &mut cursor)?;
        }
    }

    let Some(ap) = pages_in_prog.last_mut() else {
        return Ok(());
    };
    let col_idx = ap.cur_col_idx;
    let col_x0 = ap.spec.margin_left_pt + ap.spec.columns[col_idx].x_offset_pt;
    let col_x1 = col_x0 + ap.spec.columns[col_idx].width_pt;
    let col_bottom = ap.col_bottom_pt();
    let is_even = ap.display_page_number.is_multiple_of(2);

    let (hx0, hx1) = match fp.h_anchor {
        FrameHAnchor::Page => (0.0, ap.spec.width_pt),
        FrameHAnchor::Margin => (
            ap.spec.margin_left_pt,
            ap.spec.width_pt - ap.spec.margin_right_pt,
        ),
        FrameHAnchor::Text => (col_x0, col_x1),
    };
    let frame_x = match fp.x_align {
        Some(FrameAlign::Left) => hx0,
        Some(FrameAlign::Center) => hx0 + ((hx1 - hx0) - frame_w) * 0.5,
        Some(FrameAlign::Right) => hx1 - frame_w,
        Some(FrameAlign::Inside) => {
            if is_even {
                hx1 - frame_w
            } else {
                hx0
            }
        }
        Some(FrameAlign::Outside) => {
            if is_even {
                hx0
            } else {
                hx1 - frame_w
            }
        }
        _ => hx0 + fp.x_pt.unwrap_or(0.0),
    };

    let (vy0, vy1) = match fp.v_anchor {
        FrameVAnchor::Page => (0.0, ap.spec.height_pt),
        FrameVAnchor::Margin => (ap.raw_eff_top_pt, ap.raw_eff_bottom_pt),
        FrameVAnchor::Text => {
            let base_y = if cursor.virtual_unbounded {
                ap.cursor_y
            } else {
                advance_y_past_full_width_obstacles(
                    col_x0,
                    col_x1 - col_x0,
                    ap.cursor_y,
                    frame_h,
                    &ap.wrap_obstacles,
                    compat,
                )
            };
            (base_y, col_bottom)
        }
    };
    let frame_y = match fp.y_align {
        Some(FrameAlign::Top) => vy0,
        Some(FrameAlign::Center) => vy0 + ((vy1 - vy0) - frame_h) * 0.5,
        Some(FrameAlign::Bottom) => vy1 - frame_h,
        _ => vy0 + fp.y_pt.unwrap_or(0.0),
    };

    shift_blocks_xy(&mut local_blocks, frame_x, frame_y);
    let frame_rect = Rect::new(frame_x, frame_y, frame_x + frame_w, frame_y + frame_h);
    let Some(PendingSectionItem::Paragraph { para: first_p, .. }) = group.first() else {
        return Ok(());
    };
    let drawing = Arc::new(DrawingBox {
        node_id: first_p.paragraph_id,
        part_id: first_p.part_id.clone(),
        embed_rel_id: None,
        rect: frame_rect,
        rotation_deg: 0.0,
        flip_h: false,
        flip_v: false,
        opacity: 1.0,
        crop: CropRectFraction::default(),
        vector_path: None,
        fill_color: None,
        stroke_color: None,
        stroke_width_pt: 0.0,
        textbox_blocks: Arc::from(local_blocks),
        image_effects: None,
        stroke_dash: ShapeStrokeDash::default(),
        linked_txbx_id: None,
        linked_txbx_seq: None,
        has_overflow: false,
        diagram_shapes: Arc::from([]),
        attachment_card: None,
        shape_fill: None,
        text_warp: None,
        style_extras: None,
    });
    ap.floating_anchors.push(AnchorPlacement {
        node_id: first_p.paragraph_id,
        rect: frame_rect,
        behind_doc: false,
        allow_overlap: fp.wrap == FrameWrap::None,
        wrap_polygon_pt: Arc::from([]),
        drawing: Some(drawing),
    });

    match fp.wrap {
        FrameWrap::None => {}
        FrameWrap::NotBeside => {
            ap.wrap_obstacles.push(WrapObstacle {
                outer_rect: Rect::new(
                    col_x0,
                    frame_rect.y0 - fp.v_space_pt,
                    col_x1,
                    frame_rect.y1 + fp.v_space_pt,
                ),
                wrap_kind: DrawingWrapKind::TopAndBottom,
                wrap_text: DrawingWrapText::BothSides,
                dist: DrawingWrapPaddingPt {
                    left: 0.0,
                    top: fp.v_space_pt,
                    right: 0.0,
                    bottom: fp.v_space_pt,
                },
                polygon_pt: Arc::from([]),
            });
            if fp.v_anchor == FrameVAnchor::Text {
                ap.cursor_y = ap.cursor_y.max(frame_rect.y1 + fp.v_space_pt);
                ap.last_para_in_col = None;
                ap.continued_border_para = None;
            }
        }
        FrameWrap::Auto | FrameWrap::Around | FrameWrap::Tight | FrameWrap::Through => {
            ap.wrap_obstacles.push(WrapObstacle {
                outer_rect: Rect::new(
                    frame_rect.x0 - fp.h_space_pt,
                    frame_rect.y0 - fp.v_space_pt,
                    frame_rect.x1 + fp.h_space_pt,
                    frame_rect.y1 + fp.v_space_pt,
                ),
                wrap_kind: DrawingWrapKind::Square,
                wrap_text: DrawingWrapText::BothSides,
                dist: DrawingWrapPaddingPt {
                    left: fp.h_space_pt,
                    top: fp.v_space_pt,
                    right: fp.h_space_pt,
                    bottom: fp.v_space_pt,
                },
                polygon_pt: Arc::from([]),
            });
        }
    }

    for item in group {
        if let PendingSectionItem::Paragraph { para: p, .. } = item {
            record_settled_para_metadata(pages_in_prog.last(), p, cursor.collect_tc, settlement);
        }
    }
    Ok(())
}
