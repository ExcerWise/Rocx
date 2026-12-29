use super::{
    ActiveColumnPage, AnchorPlacement, AnchorResolveCtx, Arc, BlockBox, BuiltParagraphLines,
    CellBoxOrigin, CellBuiltBlock, CellLayoutFlags, CellParaPos, CellVAlign, CompatibilityProfile,
    FieldSettlementState, MAX_PARAGRAPH_SPACING_PT, MaterializeOutputs, ParagraphBorderSuppression,
    ParagraphBox, Rect, RowFragBuild, border_group_matches,
    build_paragraph_decorations_with_suppression, cell_para_gap, effective_para_style_for_page,
    is_suppressed_hide_mark_para, layout_vertical_cell_blocks, materialize_cell_nested_table,
    next_para_continues_border_group, para_top_border_pad_pt, record_settled_para_metadata,
    resolve_anchor_placement, translate_line_box, vertical_para_height_pt,
};

pub(super) fn resolve_cell_paragraph_floating_anchors(
    ap: &ActiveColumnPage,
    p: &BuiltParagraphLines,
    origin: CellBoxOrigin,
    para_y0: f64,
    compat: &CompatibilityProfile,
    out_anchors: &mut Vec<AnchorPlacement>,
) {
    if p.floating_anchors.is_empty() {
        return;
    }
    let col = &ap.spec.columns[ap.cur_col_idx];
    let col_x0 = ap.spec.margin_left_pt + col.x_offset_pt;
    let col_w = col.width_pt;
    let page_rect = Rect::new(0.0, 0.0, ap.spec.width_pt, ap.spec.height_pt);
    let margin_rect = Rect::new(
        ap.spec.margin_left_pt,
        ap.raw_eff_top_pt,
        ap.spec.width_pt - ap.spec.margin_right_pt,
        ap.raw_eff_bottom_pt,
    );
    let cell_rect = Rect::new(
        origin.cell_x0,
        origin.cell_y0,
        origin.cell_x1,
        origin.cell_y1,
    );
    let eff_style =
        effective_para_style_for_page(&p.para_style, ap.display_page_number.is_multiple_of(2));
    for parsed in &p.floating_anchors {
        let ctx = if parsed.layout_in_cell {
            AnchorResolveCtx {
                page_rect: cell_rect,
                margin_rect: cell_rect,
                col_rect: Rect::new(origin.x0, origin.cell_y0, origin.x1, origin.cell_y1),
                anchor_para_y_pt: para_y0,
                anchor_line_y_pt: para_y0,
                anchor_char_x_pt: origin.x0 + eff_style.indent_left_pt,
                page_index: ap.page_index,
                mirror_margins: ap.spec.mirror_margins,
                in_header_footer: false,
            }
        } else {
            AnchorResolveCtx {
                page_rect,
                margin_rect,
                col_rect: Rect::new(col_x0, ap.col_top_pt(), col_x0 + col_w, ap.col_bottom_pt()),
                anchor_para_y_pt: para_y0,
                anchor_line_y_pt: para_y0,
                anchor_char_x_pt: origin.x0 + eff_style.indent_left_pt,
                page_index: ap.page_index,
                mirror_margins: ap.spec.mirror_margins,
                in_header_footer: false,
            }
        };
        let (placement, _) = resolve_anchor_placement(parsed, ctx, compat);
        out_anchors.push(placement);
    }
}

pub(super) fn effective_band_text_direction(
    first_p: &BuiltParagraphLines,
    fallback: rocx_fonts::TextDirection,
) -> rocx_fonts::TextDirection {
    if first_p.para_style.has_explicit_text_direction() {
        first_p.para_style.text_direction()
    } else {
        fallback
    }
}

pub(super) fn cell_is_pure_vertical(blocks: &[CellBuiltBlock], flags: CellLayoutFlags) -> bool {
    flags.text_direction.is_vertical_flow()
        && !blocks.is_empty()
        && blocks.iter().all(
            |b| matches!(b, CellBuiltBlock::Paragraph(p) if p.vertical_mode.is_vertical_flow()),
        )
}

pub(super) fn layout_cell_blocks(
    ap: &ActiveColumnPage,
    blocks: &[CellBuiltBlock],
    origin: CellBoxOrigin,
    flags: CellLayoutFlags,
    compat: &CompatibilityProfile,
    floating_anchors: &mut Vec<AnchorPlacement>,
    settlement: &mut FieldSettlementState,
) -> Vec<BlockBox> {
    if cell_is_pure_vertical(blocks, flags) {
        return layout_vertical_cell_blocks(
            ap,
            blocks,
            origin,
            flags,
            compat,
            floating_anchors,
            settlement,
        );
    }
    let mut out: Vec<BlockBox> = Vec::with_capacity(blocks.len());
    let mut cur_y = origin.y0;
    let mut prev_para: Option<&BuiltParagraphLines> = None;
    let mut idx = 0usize;

    while idx < blocks.len() {
        match &blocks[idx] {
            CellBuiltBlock::Paragraph(first_p) if first_p.vertical_mode.is_vertical_flow() => {
                if let Some(pr) = prev_para {
                    cur_y += pr
                        .para_style
                        .space_after_pt
                        .clamp(0.0, MAX_PARAGRAPH_SPACING_PT);
                }
                let band_start = idx;
                let mut band_h = 0.0_f64;
                let mut last_v: Option<&BuiltParagraphLines> = None;
                while idx < blocks.len()
                    && let CellBuiltBlock::Paragraph(vp) = &blocks[idx]
                    && vp.vertical_mode.is_vertical_flow()
                {
                    if !is_suppressed_hide_mark_para(blocks, idx, vp, flags.hide_mark) {
                        band_h = band_h.max(vertical_para_height_pt(vp));
                        last_v = Some(vp);
                    }
                    idx += 1;
                }
                let band_h = band_h.max(1.0);
                let mut band_flags = flags;
                band_flags.text_direction =
                    effective_band_text_direction(first_p, flags.text_direction);
                if !flags.text_direction.is_vertical_flow() {
                    band_flags.v_align = CellVAlign::Top;
                }
                let band_origin = CellBoxOrigin {
                    y0: cur_y,
                    max_y1: cur_y + band_h,
                    ..origin
                };
                if !flags.clip_exact || cur_y < origin.max_y1 {
                    out.extend(layout_vertical_cell_blocks(
                        ap,
                        &blocks[band_start..idx],
                        band_origin,
                        band_flags,
                        compat,
                        floating_anchors,
                        settlement,
                    ));
                }
                cur_y += band_h;
                prev_para = last_v;
            }
            CellBuiltBlock::Paragraph(p) => {
                let suppress_empty_mark =
                    is_suppressed_hide_mark_para(blocks, idx, p, flags.hide_mark);
                let (gap, space_before_col, ctx_applied) = if suppress_empty_mark {
                    (0.0, 0.0, false)
                } else {
                    cell_para_gap(
                        prev_para,
                        p,
                        idx == 0 && flags.suppress_leading_before,
                        flags.fixed_spacing,
                        flags.allow_same_style_space,
                    )
                };
                let prev_same = prev_para.is_some_and(|pr| border_group_matches(pr, p));
                let next_para = blocks.get(idx + 1).and_then(|n| match n {
                    CellBuiltBlock::Paragraph(np) if !np.vertical_mode.is_vertical_flow() => {
                        Some(np.as_ref())
                    }
                    _ => None,
                });
                let suppress_bottom = next_para_continues_border_group(p, next_para);
                let pad_t = if suppress_empty_mark {
                    0.0
                } else {
                    para_top_border_pad_pt(p, prev_same)
                };
                let frag_y0 = cur_y + gap + pad_t;
                let para_box = materialize_cell_paragraph(
                    p,
                    prev_para,
                    out.last_mut(),
                    CellParaPos {
                        x0: origin.x0,
                        x1: origin.x1,
                        y0: frag_y0,
                        space_before_col,
                        ctx_applied,
                        suppress_empty_mark,
                        suppression: ParagraphBorderSuppression {
                            suppress_top: prev_same,
                            suppress_bottom,
                            allow_between: prev_same,
                            suppress_contextual_collapse: flags.allow_same_style_space,
                            ..ParagraphBorderSuppression::default()
                        },
                    },
                );
                let next_y = para_box.rect.y1;
                let emitted = !flags.clip_exact || frag_y0 < origin.max_y1;
                if emitted {
                    out.push(BlockBox::Paragraph(Arc::new(para_box)));
                    resolve_cell_paragraph_floating_anchors(
                        ap,
                        p,
                        origin,
                        frag_y0,
                        compat,
                        floating_anchors,
                    );
                    if flags.record_settlement
                        && !settlement.paragraph_pages.contains_key(&p.paragraph_id)
                    {
                        record_settled_para_metadata(Some(ap), p, flags.collect_tc, settlement);
                    }
                }
                cur_y = next_y;
                if !suppress_empty_mark {
                    prev_para = Some(p);
                }
                idx += 1;
            }
            CellBuiltBlock::NestedTable(nt) => {
                if let Some(pr) = prev_para {
                    cur_y += pr.para_style.space_after_pt;
                }
                let nested_box = materialize_cell_nested_table(
                    ap,
                    nt,
                    origin,
                    cur_y,
                    flags,
                    compat,
                    MaterializeOutputs {
                        vmerge_carries: None,
                        floating_anchors,
                        settlement,
                    },
                );
                cur_y = nested_box.rect.y1;
                prev_para = None;
                out.push(BlockBox::Table(Arc::new(nested_box)));
                idx += 1;
            }
        }
    }
    out
}

pub(super) fn materialize_cell_paragraph(
    p: &BuiltParagraphLines,
    prev_para: Option<&BuiltParagraphLines>,
    prev_block: Option<&mut BlockBox>,
    pos: CellParaPos,
) -> ParagraphBox {
    if p.lines.is_empty() {
        let eff_h = if pos.suppress_empty_mark {
            0.0
        } else {
            p.empty_line_height_pt
        };
        let content_rect = Rect::new(pos.x0, pos.y0, pos.x1, pos.y0 + eff_h);
        let (borders, shadings, outer_rect) = if pos.suppress_empty_mark {
            (Vec::new(), Vec::new(), content_rect)
        } else {
            build_paragraph_decorations_with_suppression(
                prev_para,
                p,
                content_rect,
                prev_block,
                pos.suppression,
            )
        };
        let sdt_controls = crate::line_break::resolve_sdt_controls_for_fragment(
            &p.sdt_controls,
            &[],
            content_rect,
            pos.x0 + p.empty_caret_x_rel,
            pos.y0 + p.empty_baseline_y_pt,
            p.empty_line_height_pt,
        );
        return ParagraphBox {
            part_id: p.part_id.clone(),
            paragraph_id: p.paragraph_id,
            style_id: p.style_id.clone(),
            rect: outer_rect,
            content_rect,
            utf16_len: p.utf16_len,
            is_rtl: p.is_rtl,
            empty_line_height_pt: p.empty_line_height_pt,
            empty_baseline_y_pt: pos.y0 + p.empty_baseline_y_pt,
            empty_caret_x_pt: pos.x0 + p.empty_caret_x_rel,
            lines: Arc::from(Vec::new()),
            borders: Arc::from(borders),
            shadings: Arc::from(shadings),
            proof_spans: Arc::from(Vec::new()),
            proof_squiggles: Arc::from(Vec::new()),
            space_before_collapsed_pt: pos.space_before_col,
            space_after_collapsed_pt: if pos.suppress_empty_mark {
                0.0
            } else {
                p.para_style.space_after_pt
            },
            contextual_spacing_applied: pos.ctx_applied,
            keep_next: p.para_style.keep_next(),
            keep_lines: p.para_style.keep_lines(),
            page_break_before: p.para_style.page_break_before(),
            redacted: p.para_style.redacted(),
            vertical_mode: p.vertical_mode,
            sdt_controls,
        };
    }

    let mut shifted_lines = Vec::with_capacity(p.lines.len());
    let mut cur_y = pos.y0;
    for src in &p.lines {
        let lh = src.rect.height();
        let mut l = src.clone();
        translate_line_box(&mut l, pos.x0, cur_y);
        shifted_lines.push(l);
        cur_y += lh;
    }
    let content_rect = Rect::new(pos.x0, pos.y0, pos.x1, cur_y);
    let (borders, shadings, outer_rect) = build_paragraph_decorations_with_suppression(
        prev_para,
        p,
        content_rect,
        prev_block,
        pos.suppression,
    );
    let lines_arc: Arc<[crate::model::LineBox]> = Arc::from(shifted_lines);
    let sdt_controls = crate::line_break::resolve_sdt_controls_for_fragment(
        &p.sdt_controls,
        &lines_arc,
        content_rect,
        pos.x0 + p.empty_caret_x_rel,
        pos.y0 + p.empty_baseline_y_pt,
        p.empty_line_height_pt,
    );
    ParagraphBox {
        part_id: p.part_id.clone(),
        paragraph_id: p.paragraph_id,
        style_id: p.style_id.clone(),
        rect: outer_rect,
        content_rect,
        utf16_len: p.utf16_len,
        is_rtl: p.is_rtl,
        empty_line_height_pt: p.empty_line_height_pt,
        empty_baseline_y_pt: pos.y0 + p.empty_baseline_y_pt,
        empty_caret_x_pt: pos.x0 + p.empty_caret_x_rel,
        lines: lines_arc,
        borders: Arc::from(borders),
        shadings: Arc::from(shadings),
        proof_spans: Arc::from(Vec::new()),
        proof_squiggles: Arc::from(Vec::new()),
        space_before_collapsed_pt: pos.space_before_col,
        space_after_collapsed_pt: p.para_style.space_after_pt,
        contextual_spacing_applied: pos.ctx_applied,
        keep_next: p.para_style.keep_next(),
        keep_lines: p.para_style.keep_lines(),
        page_break_before: p.para_style.page_break_before(),
        redacted: p.para_style.redacted(),
        vertical_mode: p.vertical_mode,
        sdt_controls,
    }
}

pub(super) fn compute_cell_span_in_fragment(
    frag_rows: &[RowFragBuild],
    row_y0s: &[f64],
    start_frag_idx: usize,
    vmerge_end_row: usize,
) -> (usize, f64, bool) {
    let start_hdr = frag_rows[start_frag_idx].is_repeated_header;
    let mut span = 1usize;
    let mut last_src = frag_rows[start_frag_idx].src_row_idx;
    let mut end_y1 = row_y0s[start_frag_idx] + frag_rows[start_frag_idx].height_pt;
    for idx in (start_frag_idx + 1)..frag_rows.len() {
        if frag_rows[idx].is_repeated_header != start_hdr {
            break;
        }
        if frag_rows[idx].src_row_idx <= vmerge_end_row {
            span += 1;
            last_src = frag_rows[idx].src_row_idx;
            end_y1 = row_y0s[idx] + frag_rows[idx].height_pt;
        } else {
            break;
        }
    }
    (span, end_y1, last_src >= vmerge_end_row)
}

pub(super) fn build_col_xs(table_x0: f64, col_widths: &[f64], bidi_visual: bool) -> Vec<f64> {
    let mut xs = Vec::with_capacity(col_widths.len() + 1);
    if bidi_visual {
        let mut x = table_x0 + col_widths.iter().sum::<f64>();
        xs.push(x);
        for &w in col_widths {
            x -= w;
            xs.push(x);
        }
    } else {
        let mut x = table_x0;
        xs.push(x);
        for &w in col_widths {
            x += w;
            xs.push(x);
        }
    }
    xs
}
