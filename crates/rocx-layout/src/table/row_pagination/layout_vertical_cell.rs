use super::{
    ActiveColumnPage, AnchorPlacement, Arc, BTreeSet, BlockBox, BuiltParagraphLines,
    CellBlockCursor, CellBoxOrigin, CellBuiltBlock, CellLayoutFlags, CellSpacingOpts, CellVAlign,
    CompatibilityProfile, FieldSettlementState, FloatXSpec, FragRowSlice, MaterializeCellCtx,
    MaterializeMutState, MaterializePos, ParagraphBox, PreparedTable, Rect, RowFragBuild,
    RowHeightSpec, ShadingBox, ShadingKind, TableBox, TableCellBox, TableFloatSpec, TableRowBox,
    VMergeCarryMap, build_col_xs, cell_para_gap, compute_cell_span_in_fragment,
    compute_separated_cell_rect, cursor_is_start, emit_fragment_border_runs,
    is_suppressed_hide_mark_para, layout_cell_blocks, push_diagonal_borders,
    push_separated_cell_borders, record_settled_para_metadata,
    resolve_cell_paragraph_floating_anchors, row_col_xs_and_bounds, row_has_x_offset,
    take_cell_blocks_within,
};

pub(super) fn materialize_table_box(
    ap: &ActiveColumnPage,
    table: &PreparedTable,
    frag_rows: &[RowFragBuild],
    pos: MaterializePos,
    compat: &CompatibilityProfile,
    vmerge_carries: Option<&mut VMergeCarryMap>,
    floating_anchors: &mut Vec<AnchorPlacement>,
    settlement: &mut FieldSettlementState,
) -> TableBox {
    let table_x0 = pos.x0;
    let table_y0 = pos.y0;
    let col_xs = build_col_xs(table_x0, &table.col_widths_pt, table.parsed.bidi_visual);
    let any_row_x_offset = table
        .parsed
        .rows
        .iter()
        .any(|r| row_has_x_offset(&table.parsed, r, table.table_width_pt));
    let mut row_boxes = Vec::with_capacity(frag_rows.len());
    let mut border_slices = Vec::with_capacity(frag_rows.len());
    let mut row_col_xs = Vec::with_capacity(if any_row_x_offset { frag_rows.len() } else { 0 });
    let mut row_x_bounds = Vec::with_capacity(frag_rows.len());

    let mut row_y0s = Vec::with_capacity(frag_rows.len());
    let mut y_cursor = table_y0;
    for fr in frag_rows {
        row_y0s.push(y_cursor);
        border_slices.push(FragRowSlice {
            src_row_idx: fr.src_row_idx,
            y0: y_cursor,
            y1: y_cursor + fr.height_pt,
        });
        if any_row_x_offset {
            let (rxs, rx0, rx1) = row_col_xs_and_bounds(table_x0, table, fr.src_row_idx);
            row_col_xs.push(rxs);
            row_x_bounds.push((rx0, rx1));
        } else {
            let r = &table.parsed.rows[fr.src_row_idx];
            if r.grid_before > 0 || r.grid_after > 0 {
                let start_c = r.grid_before.min(table.parsed.col_count);
                let end_c = table
                    .parsed
                    .col_count
                    .saturating_sub(r.grid_after)
                    .max(start_c);
                row_x_bounds.push(super::super::ordered_pair(col_xs[start_c], col_xs[end_c]));
            } else {
                row_x_bounds.push((table_x0, table_x0 + table.table_width_pt));
            }
        }
        y_cursor += fr.height_pt;
    }

    let ctx = MaterializeCellCtx {
        ap,
        table,
        frag_rows,
        row_y0s: &row_y0s,
        col_xs: &col_xs,
        row_col_xs: &row_col_xs,
        pos,
        compat,
    };
    let mut mstate = MaterializeMutState {
        resumed_anchors: BTreeSet::new(),
        vmerge_carries,
        shadings: Vec::new(),
        extra_borders: Vec::new(),
        floating_anchors,
        settlement,
    };

    for (fr_idx, fr) in frag_rows.iter().enumerate() {
        let row_y0 = row_y0s[fr_idx];
        let row_y1 = row_y0 + fr.height_pt;
        let src_row = &table.parsed.rows[fr.src_row_idx];
        let mut cell_boxes = Vec::new();

        for c_idx in 0..src_row.cells.len() {
            if let Some(cb) = materialize_single_cell(&ctx, fr_idx, c_idx, &mut mstate) {
                cell_boxes.push(cb);
            }
        }

        let (rx0, rx1) = row_x_bounds[fr_idx];
        row_boxes.push(TableRowBox {
            node_id: src_row.node_id,
            rect: Rect::new(rx0, row_y0, rx1, row_y1),
            is_repeated_header: fr.is_repeated_header,
            cells: Arc::from(cell_boxes),
        });
    }

    let table_rect = Rect::new(
        table_x0,
        table_y0,
        table_x0 + table.table_width_pt,
        y_cursor,
    );
    let mut borders = emit_fragment_border_runs(
        &table.parsed,
        table_rect,
        &col_xs,
        &row_col_xs,
        &border_slices,
        frag_rows,
    );
    borders.append(&mut mstate.extra_borders);
    TableBox {
        node_id: table.parsed.node_id,
        part_id: table.parsed.part_id.clone(),
        rect: table_rect,
        rows: Arc::from(row_boxes),
        borders: Arc::from(borders),
        shadings: Arc::from(mstate.shadings),
        caption: table.parsed.caption.clone(),
        description: table.parsed.description.clone(),
    }
}

pub(super) fn frag_row_col_xs<'a>(ctx: &'a MaterializeCellCtx<'a>, fr_idx: usize) -> &'a [f64] {
    ctx.row_col_xs.get(fr_idx).map_or(ctx.col_xs, Vec::as_slice)
}

pub(super) fn frag_end_src_row(
    frag_rows: &[RowFragBuild],
    fr_idx: usize,
    vmerge_end_row: usize,
    is_repeated_header: bool,
) -> usize {
    if is_repeated_header {
        return frag_rows[fr_idx].src_row_idx;
    }
    let mut last = frag_rows[fr_idx].src_row_idx;
    for fr in &frag_rows[fr_idx + 1..] {
        if fr.is_repeated_header || fr.src_row_idx > vmerge_end_row {
            break;
        }
        last = fr.src_row_idx;
    }
    last
}

pub(super) fn materialize_single_cell(
    ctx: &MaterializeCellCtx<'_>,
    fr_idx: usize,
    c_idx: usize,
    mstate: &mut MaterializeMutState<'_>,
) -> Option<TableCellBox> {
    let fr = &ctx.frag_rows[fr_idx];
    let row_y0 = ctx.row_y0s[fr_idx];
    let row_y1 = row_y0 + fr.height_pt;
    let src_row = &ctx.table.parsed.rows[fr.src_row_idx];
    let cell = &src_row.cells[c_idx];

    if cell.is_vmerge_continue {
        return materialize_vmerge_continue_cell(ctx, fr_idx, cell, mstate);
    }

    let rxs = frag_row_col_xs(ctx, fr_idx);
    let (raw_cx0, raw_cx1) =
        super::super::ordered_pair(rxs[cell.col_start], rxs[cell.col_start + cell.grid_span]);
    let (span_rows, span_y1, ends_group) = if fr.is_repeated_header {
        (1, row_y1, true)
    } else {
        compute_cell_span_in_fragment(ctx.frag_rows, ctx.row_y0s, fr_idx, cell.vmerge_end_row)
    };
    let end_r = frag_end_src_row(
        ctx.frag_rows,
        fr_idx,
        cell.vmerge_end_row,
        fr.is_repeated_header,
    );
    let sp_x = src_row.cell_spacing_pt;
    let sp_top = if fr.is_row_continuation {
        0.0
    } else {
        src_row.cell_spacing_pt
    };
    let sp_bot = if ends_group {
        ctx.table.parsed.rows[end_r].cell_spacing_pt
    } else {
        0.0
    };
    let crect = compute_separated_cell_rect(
        (raw_cx0, raw_cx1),
        (row_y0, span_y1),
        (sp_x, sp_top, sp_bot),
    );
    let (cx0, cy0, cx1, cy1) = (crect.x0, crect.y0, crect.x1, crect.y1);
    if let Some(shd) = cell.shading {
        mstate.shadings.push(ShadingBox {
            rect: crect,
            color: shd,
            kind: ShadingKind::TableCell,
            pattern: cell.shading_pattern,
        });
    }
    push_diagonal_borders(&mut mstate.extra_borders, &cell.borders, crect);
    if src_row.cell_spacing_pt > 0.0 {
        push_separated_cell_borders(
            &mut mstate.extra_borders,
            &ctx.table.parsed,
            fr.src_row_idx,
            end_r,
            cell,
            crect,
        );
    }

    let mut owned_blocks: Option<Vec<CellBuiltBlock>> = None;
    let (blocks_slice, top_mar, content_h, effective_valign): (
        &[CellBuiltBlock],
        f64,
        f64,
        CellVAlign,
    ) = if !fr.is_repeated_header
        && cell.row_span > 1
        && let Some(carries) = mstate.vmerge_carries.as_deref_mut()
    {
        resolve_vmerge_anchor_cell_content(
            ctx,
            fr_idx,
            c_idx,
            (span_y1, ends_group),
            carries,
            &mut owned_blocks,
        )
    } else if let Some(sliced_vec) = &fr.cell_slices {
        let sc = &sliced_vec[c_idx];
        (
            &sc.blocks,
            sc.top_margin_pt,
            sc.content_height_pt,
            cell.v_align,
        )
    } else {
        (
            &ctx.table.cell_blocks[fr.src_row_idx][c_idx],
            cell.margins.top,
            ctx.table.cell_content_heights[fr.src_row_idx][c_idx],
            cell.v_align,
        )
    };

    let cell_box_h = cy1 - cy0;
    let avail_interior = (cell_box_h - top_mar - cell.margins.bottom).max(0.0);
    let extra_y = (avail_interior - content_h).max(0.0);
    let valign_dy = if cell.text_direction.is_vertical_flow() {
        top_mar
    } else {
        match effective_valign {
            CellVAlign::Top => top_mar,
            CellVAlign::Center => top_mar + extra_y * 0.5,
            CellVAlign::Bottom => top_mar + extra_y,
        }
    };
    let (vis_mar_l, vis_mar_r) = if ctx.table.parsed.bidi_visual {
        (cell.margins.right, cell.margins.left)
    } else {
        (cell.margins.left, cell.margins.right)
    };
    let content_x0 = cx0 + vis_mar_l;
    let content_x1 = (cx1 - vis_mar_r).max(content_x0 + 1.0);
    let content_y0 = cy0 + valign_dy;

    let laid_blocks = layout_cell_blocks(
        ctx.ap,
        blocks_slice,
        CellBoxOrigin {
            x0: content_x0,
            x1: content_x1,
            cell_x0: cx0,
            cell_x1: cx1,
            cell_y0: cy0,
            cell_y1: cy1,
            y0: content_y0,
            max_y1: (cy1 - cell.margins.bottom).max(content_y0),
        },
        CellLayoutFlags {
            fixed_spacing: ctx.pos.fixed_spacing,
            allow_same_style_space: ctx.pos.allow_same_style_space,
            collect_tc: ctx.pos.collect_tc,
            record_settlement: !fr.is_repeated_header,
            clip_exact: matches!(src_row.height_spec, RowHeightSpec::Exact(_)),
            suppress_leading_before: fr.is_row_continuation,
            hide_mark: cell.hide_mark,
            text_direction: cell.text_direction,
            v_align: effective_valign,
        },
        ctx.compat,
        mstate.floating_anchors,
        mstate.settlement,
    );

    Some(TableCellBox {
        node_id: cell.node_id,
        col_index: cell.col_start,
        grid_span: cell.grid_span,
        row_span: span_rows,
        rect: crect,
        blocks: Arc::from(laid_blocks),
        text_direction: cell.text_direction,
        revision_decoration: cell.cell_rev_decoration,
    })
}

pub(super) fn resolve_vmerge_anchor_cell_content<'a>(
    ctx: &MaterializeCellCtx<'a>,
    fr_idx: usize,
    c_idx: usize,
    span_info: (f64, bool),
    carries: &mut VMergeCarryMap,
    owned_blocks: &'a mut Option<Vec<CellBuiltBlock>>,
) -> (&'a [CellBuiltBlock], f64, f64, CellVAlign) {
    let fr = &ctx.frag_rows[fr_idx];
    let row_y0 = ctx.row_y0s[fr_idx];
    let (span_y1, ends_group) = span_info;
    let cell = &ctx.table.parsed.rows[fr.src_row_idx].cells[c_idx];
    let full_blocks = &ctx.table.cell_blocks[fr.src_row_idx][c_idx];
    if ends_group && !fr.is_row_continuation {
        return (
            full_blocks.as_slice(),
            cell.margins.top,
            ctx.table.cell_content_heights[fr.src_row_idx][c_idx],
            cell.v_align,
        );
    }
    let top_mar = if fr.is_row_continuation {
        0.0
    } else {
        cell.margins.top
    };
    let start_cur = if fr.is_row_continuation {
        carries
            .remove(&(fr.src_row_idx, c_idx))
            .unwrap_or((full_blocks.len(), CellBlockCursor::Line(0)))
    } else {
        (0, CellBlockCursor::Line(0))
    };
    let avail_inner = if ends_group {
        1e9
    } else {
        (span_y1 - row_y0 - top_mar).max(0.0)
    };
    let (taken, next_cur, taken_h) = take_cell_blocks_within(
        full_blocks,
        start_cur.clone(),
        avail_inner,
        ends_group,
        CellSpacingOpts {
            fixed_spacing: ctx.pos.fixed_spacing,
            allow_same_style_space: ctx.pos.allow_same_style_space,
        },
    );
    if !ends_group {
        carries.insert((fr.src_row_idx, c_idx), next_cur);
    }
    let valign = if ends_group && cursor_is_start(&start_cur) {
        cell.v_align
    } else {
        CellVAlign::Top
    };
    let slice_ref = owned_blocks.insert(taken);
    (slice_ref.as_slice(), top_mar, taken_h, valign)
}

pub(super) fn materialize_vmerge_continue_cell(
    ctx: &MaterializeCellCtx<'_>,
    fr_idx: usize,
    cell: &super::super::grid::ParsedCell,
    mstate: &mut MaterializeMutState<'_>,
) -> Option<TableCellBox> {
    let fr = &ctx.frag_rows[fr_idx];
    if fr.is_repeated_header {
        return None;
    }
    let anchor = cell.vmerge_anchor?;
    let anchor_in_frag = ctx
        .frag_rows
        .iter()
        .any(|x| x.src_row_idx == anchor.0 && !x.is_repeated_header);
    if anchor_in_frag || !mstate.resumed_anchors.insert(anchor) {
        return None;
    }
    let anchor_cell = &ctx.table.parsed.rows[anchor.0].cells[anchor.1];
    let row_y0 = ctx.row_y0s[fr_idx];
    let (span_rows, span_y1, ends_group) = compute_cell_span_in_fragment(
        ctx.frag_rows,
        ctx.row_y0s,
        fr_idx,
        anchor_cell.vmerge_end_row,
    );
    let rxs = frag_row_col_xs(ctx, fr_idx);
    let (raw_cx0, raw_cx1) =
        super::super::ordered_pair(rxs[cell.col_start], rxs[cell.col_start + cell.grid_span]);
    let end_r = frag_end_src_row(
        ctx.frag_rows,
        fr_idx,
        anchor_cell.vmerge_end_row,
        fr.is_repeated_header,
    );
    let src_row = &ctx.table.parsed.rows[fr.src_row_idx];
    let sp_x = src_row.cell_spacing_pt;
    let sp_top = if fr.is_row_continuation {
        0.0
    } else {
        src_row.cell_spacing_pt
    };
    let sp_bot = if ends_group {
        ctx.table.parsed.rows[end_r].cell_spacing_pt
    } else {
        0.0
    };
    let crect = compute_separated_cell_rect(
        (raw_cx0, raw_cx1),
        (row_y0, span_y1),
        (sp_x, sp_top, sp_bot),
    );
    let (cx0, cy0, cx1, cy1) = (crect.x0, crect.y0, crect.x1, crect.y1);
    if let Some(shd) = cell.shading.or(anchor_cell.shading) {
        mstate.shadings.push(ShadingBox {
            rect: crect,
            color: shd,
            kind: ShadingKind::TableCell,
            pattern: cell
                .shading
                .map_or(anchor_cell.shading_pattern, |_| cell.shading_pattern),
        });
    }
    push_diagonal_borders(&mut mstate.extra_borders, &anchor_cell.borders, crect);
    if src_row.cell_spacing_pt > 0.0 {
        push_separated_cell_borders(
            &mut mstate.extra_borders,
            &ctx.table.parsed,
            fr.src_row_idx,
            end_r,
            anchor_cell,
            crect,
        );
    }
    let laid_blocks = take_and_layout_carried_vmerge(
        ctx,
        anchor,
        anchor_cell,
        (cx0, cx1, cy0, cy1),
        ends_group,
        mstate,
    );
    Some(TableCellBox {
        node_id: cell.node_id,
        col_index: cell.col_start,
        grid_span: cell.grid_span,
        row_span: span_rows,
        rect: crect,
        blocks: Arc::from(laid_blocks),
        text_direction: anchor_cell.text_direction,
        revision_decoration: cell.cell_rev_decoration,
    })
}

pub(super) fn take_and_layout_carried_vmerge(
    ctx: &MaterializeCellCtx<'_>,
    anchor: (usize, usize),
    anchor_cell: &super::super::grid::ParsedCell,
    bounds: (f64, f64, f64, f64),
    ends_group: bool,
    mstate: &mut MaterializeMutState<'_>,
) -> Vec<BlockBox> {
    let Some(carries) = mstate.vmerge_carries.as_deref_mut() else {
        return Vec::new();
    };
    let Some(sc) = carries.remove(&anchor) else {
        return Vec::new();
    };
    let (cx0, cx1, row_y0, span_y1) = bounds;
    let full_blocks = &ctx.table.cell_blocks[anchor.0][anchor.1];
    let starts_at_top = cursor_is_start(&sc);
    let top_mar = if starts_at_top {
        anchor_cell.margins.top
    } else {
        0.0
    };
    let avail_inner = if ends_group {
        1e9
    } else {
        (span_y1 - row_y0 - top_mar).max(0.0)
    };
    let (taken, next_cur, taken_h) = take_cell_blocks_within(
        full_blocks,
        sc,
        avail_inner,
        ends_group,
        CellSpacingOpts {
            fixed_spacing: ctx.pos.fixed_spacing,
            allow_same_style_space: ctx.pos.allow_same_style_space,
        },
    );
    if !ends_group {
        carries.insert(anchor, next_cur);
    }
    let (vis_mar_l, vis_mar_r) = if ctx.table.parsed.bidi_visual {
        (anchor_cell.margins.right, anchor_cell.margins.left)
    } else {
        (anchor_cell.margins.left, anchor_cell.margins.right)
    };
    let content_x0 = cx0 + vis_mar_l;
    let content_x1 = (cx1 - vis_mar_r).max(content_x0 + 1.0);
    let avail_interior = (span_y1 - row_y0 - top_mar - anchor_cell.margins.bottom).max(0.0);
    let extra_y = (avail_interior - taken_h).max(0.0);
    let valign_dy = if ends_group && !anchor_cell.text_direction.is_vertical_flow() {
        match anchor_cell.v_align {
            CellVAlign::Top => top_mar,
            CellVAlign::Center => top_mar + extra_y * 0.5,
            CellVAlign::Bottom => top_mar + extra_y,
        }
    } else {
        top_mar
    };
    layout_cell_blocks(
        ctx.ap,
        &taken,
        CellBoxOrigin {
            x0: content_x0,
            x1: content_x1,
            cell_x0: cx0,
            cell_x1: cx1,
            cell_y0: row_y0,
            cell_y1: span_y1,
            y0: row_y0 + valign_dy,
            max_y1: (span_y1 - anchor_cell.margins.bottom).max(row_y0 + valign_dy),
        },
        CellLayoutFlags {
            fixed_spacing: ctx.pos.fixed_spacing,
            allow_same_style_space: ctx.pos.allow_same_style_space,
            collect_tc: ctx.pos.collect_tc,
            record_settlement: true,
            clip_exact: false,
            suppress_leading_before: !starts_at_top,
            hide_mark: anchor_cell.hide_mark,
            text_direction: anchor_cell.text_direction,
            v_align: anchor_cell.v_align,
        },
        ctx.compat,
        mstate.floating_anchors,
        mstate.settlement,
    )
}

/// Word positions nested floating tables (`<w:tblpPr>`) relative to the enclosing cell outer box.
pub(super) fn compute_nested_float_x(
    cell_x0: f64,
    cell_x1: f64,
    fp: TableFloatSpec,
    table_w: f64,
) -> f64 {
    match fp.x_spec {
        Some(FloatXSpec::Left) => cell_x0,
        Some(FloatXSpec::Center) => cell_x0 + ((cell_x1 - cell_x0) - table_w) * 0.5,
        Some(FloatXSpec::Right) => cell_x1 - table_w,
        None => cell_x0 + fp.x_pt,
    }
}

pub(super) fn vertical_para_thickness(p: &BuiltParagraphLines) -> f64 {
    if p.lines.is_empty() {
        p.empty_line_height_pt.max(1.0)
    } else {
        p.lines.iter().map(|l| l.rect.width().max(1.0)).sum()
    }
}

pub(super) fn vertical_inline_align_factor(
    mode: rocx_fonts::VerticalLayoutMode,
    align: crate::cascade::ParagraphAlignment,
) -> f64 {
    use crate::cascade::ParagraphAlignment;
    let is_btt = mode.flows_bottom_to_top();
    match (is_btt, align) {
        (_, ParagraphAlignment::Center | ParagraphAlignment::Distribute) => 0.5,
        (true, ParagraphAlignment::Right) => 0.0,
        (true, _) => 1.0,
        (false, ParagraphAlignment::Right) => 1.0,
        (false, _) => 0.0,
    }
}

pub(super) fn layout_vertical_cell_blocks(
    ap: &ActiveColumnPage,
    blocks: &[CellBuiltBlock],
    origin: CellBoxOrigin,
    flags: CellLayoutFlags,
    compat: &CompatibilityProfile,
    floating_anchors: &mut Vec<AnchorPlacement>,
    settlement: &mut FieldSettlementState,
) -> Vec<BlockBox> {
    let mut out: Vec<BlockBox> = Vec::with_capacity(blocks.len());
    let cell_inner_h = (origin.max_y1 - origin.y0).max(1.0);
    let stacks_rl = flags.text_direction.stacks_right_to_left();
    let mut content_w = 0.0_f64;
    let mut prev_p: Option<&BuiltParagraphLines> = None;
    for (idx, blk) in blocks.iter().enumerate() {
        if let CellBuiltBlock::Paragraph(p) = blk {
            if is_suppressed_hide_mark_para(blocks, idx, p, flags.hide_mark) {
                continue;
            }
            let (gap, _, _) = cell_para_gap(
                prev_p,
                p,
                idx == 0 && flags.suppress_leading_before,
                flags.fixed_spacing,
                flags.allow_same_style_space,
            );
            content_w += gap + vertical_para_thickness(p);
            prev_p = Some(p);
        }
    }
    let avail_w = (origin.x1 - origin.x0).max(0.0);
    let extra_x = (avail_w - content_w).max(0.0);
    let mut cur_x = if stacks_rl {
        match flags.v_align {
            CellVAlign::Top => origin.x1,
            CellVAlign::Center => origin.x1 - extra_x * 0.5,
            CellVAlign::Bottom => (origin.x0 + content_w).min(origin.x1),
        }
    } else {
        match flags.v_align {
            CellVAlign::Top => origin.x0,
            CellVAlign::Center => origin.x0 + extra_x * 0.5,
            CellVAlign::Bottom => (origin.x1 - content_w).max(origin.x0),
        }
    };
    let mut prev_para: Option<&BuiltParagraphLines> = None;
    for (idx, blk) in blocks.iter().enumerate() {
        let CellBuiltBlock::Paragraph(p) = blk else {
            continue;
        };
        let suppress_empty_mark = is_suppressed_hide_mark_para(blocks, idx, p, flags.hide_mark);
        let (gap, sb_col, ctx_applied) = if suppress_empty_mark {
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
        let start_x = if stacks_rl { cur_x - gap } else { cur_x + gap };
        let v_mode = if p.vertical_mode.is_vertical_flow() {
            p.vertical_mode
        } else {
            flags.text_direction.to_layout_mode()
        };
        let factor = vertical_inline_align_factor(v_mode, p.para_style.alignment);
        let dy = origin.y0 + factor * (cell_inner_h - p.inline_budget_pt);
        let (para_box, next_x) = if p.lines.is_empty() {
            let w = if suppress_empty_mark {
                0.0
            } else {
                p.empty_line_height_pt.max(1.0)
            };
            let (x0, x1) = if stacks_rl {
                (start_x - w, start_x)
            } else {
                (start_x, start_x + w)
            };
            let r = Rect::new(x0, origin.y0, x1, origin.y0 + cell_inner_h);
            let pb = ParagraphBox {
                part_id: p.part_id.clone(),
                paragraph_id: p.paragraph_id,
                style_id: p.style_id.clone(),
                rect: r,
                content_rect: r,
                utf16_len: p.utf16_len,
                is_rtl: p.is_rtl,
                empty_line_height_pt: p.empty_line_height_pt,
                empty_baseline_y_pt: origin.y0 + factor * cell_inner_h,
                empty_caret_x_pt: x0 + 0.5 * w,
                lines: Arc::from(Vec::new()),
                borders: Arc::from(Vec::new()),
                shadings: Arc::from(Vec::new()),
                proof_spans: Arc::from(Vec::new()),
                proof_squiggles: Arc::from(Vec::new()),
                space_before_collapsed_pt: sb_col,
                space_after_collapsed_pt: p.para_style.space_after_pt,
                contextual_spacing_applied: ctx_applied,
                keep_next: p.para_style.keep_next(),
                keep_lines: p.para_style.keep_lines(),
                page_break_before: p.para_style.page_break_before(),
                vertical_mode: v_mode,
                sdt_controls: Arc::from(Vec::new()),
            };
            (pb, if stacks_rl { x0 } else { x1 })
        } else {
            let mut x_cursor = start_x;
            let mut shifted_lines = Vec::with_capacity(p.lines.len());
            for src in &p.lines {
                let lw = src.rect.width().max(1.0);
                let lx0 = if stacks_rl { x_cursor - lw } else { x_cursor };
                let mut l = src.clone();
                crate::section::shift_line_contents_xy(&mut l, lx0, dy, false);
                shifted_lines.push(l);
                x_cursor = if stacks_rl {
                    x_cursor - lw
                } else {
                    x_cursor + lw
                };
            }
            let r = Rect::new(
                start_x.min(x_cursor),
                origin.y0,
                start_x.max(x_cursor),
                origin.y0 + cell_inner_h,
            );
            let pb = ParagraphBox {
                part_id: p.part_id.clone(),
                paragraph_id: p.paragraph_id,
                style_id: p.style_id.clone(),
                rect: r,
                content_rect: r,
                utf16_len: p.utf16_len,
                is_rtl: p.is_rtl,
                empty_line_height_pt: p.empty_line_height_pt,
                empty_baseline_y_pt: origin.y0 + factor * cell_inner_h,
                empty_caret_x_pt: r.x0 + 0.5 * r.width(),
                lines: Arc::from(shifted_lines),
                borders: Arc::from(Vec::new()),
                shadings: Arc::from(Vec::new()),
                proof_spans: Arc::from(Vec::new()),
                proof_squiggles: Arc::from(Vec::new()),
                space_before_collapsed_pt: sb_col,
                space_after_collapsed_pt: p.para_style.space_after_pt,
                contextual_spacing_applied: ctx_applied,
                keep_next: p.para_style.keep_next(),
                keep_lines: p.para_style.keep_lines(),
                page_break_before: p.para_style.page_break_before(),
                vertical_mode: v_mode,
                sdt_controls: Arc::from(Vec::new()),
            };
            (pb, x_cursor)
        };
        out.push(BlockBox::Paragraph(Arc::new(para_box)));
        resolve_cell_paragraph_floating_anchors(
            ap,
            p,
            origin,
            origin.y0,
            compat,
            floating_anchors,
        );
        if flags.record_settlement && !settlement.paragraph_pages.contains_key(&p.paragraph_id) {
            record_settled_para_metadata(Some(ap), p, flags.collect_tc, settlement);
        }
        cur_x = next_x;
        if !suppress_empty_mark {
            prev_para = Some(p);
        }
    }
    out
}

pub(super) fn materialize_cell_nested_table(
    ap: &ActiveColumnPage,
    nt: &PreparedTable,
    origin: CellBoxOrigin,
    cur_y: f64,
    flags: CellLayoutFlags,
    compat: &CompatibilityProfile,
    floating_anchors: &mut Vec<AnchorPlacement>,
    settlement: &mut FieldSettlementState,
) -> TableBox {
    let nested_x0 = match nt.parsed.float_spec {
        Some(fp) => compute_nested_float_x(origin.cell_x0, origin.cell_x1, fp, nt.table_width_pt),
        None => origin.x0 + nt.table_x0_offset_pt,
    };
    let slices: Vec<RowFragBuild> = (0..nt.parsed.rows.len())
        .map(|r| RowFragBuild {
            src_row_idx: r,
            is_repeated_header: false,
            is_row_continuation: false,
            height_pt: nt.row_heights_pt[r],
            cell_slices: None,
        })
        .collect();
    materialize_table_box(
        ap,
        nt,
        &slices,
        MaterializePos {
            x0: nested_x0,
            y0: cur_y,
            fixed_spacing: flags.fixed_spacing,
            allow_same_style_space: nt.allow_space_of_same_style_in_table,
            collect_tc: flags.collect_tc,
        },
        compat,
        None,
        floating_anchors,
        settlement,
    )
}
