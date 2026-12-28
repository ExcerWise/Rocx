use super::{
    ActiveColumnPage, Arc, BTreeMap, BlockBox, BuiltParagraphLines, CellBlockCursor,
    CellBuiltBlock, CellSpacingOpts, CompatibilityProfile, CompatibilityRule, DrawingWrapKind,
    DrawingWrapPaddingPt, DrawingWrapText, FieldSettlementState, FloatHorzAnchor, FloatVertAnchor,
    FloatXSpec, FloatYSpec, LayoutError, MAX_PARAGRAPH_SPACING_PT, MaterializeOutputs,
    MaterializePos, PaginationCursor, ParsedRow, ParsedTable, PreparedTable, Rect, RowFragBuild,
    RowHeightSpec, RowSliceResult, RowSplitCursor, TableAlign, TableFloatSpec, VMergeCarryMap,
    WrapObstacle, advance_column_or_page_cursor, at_column_top, border_group_matches,
    can_row_split_across_pages, cell_has_only_empty_paras, cell_para_gap, is_empty_cell_para,
    materialize_table_box, min_row_slice_height, next_para_continues_border_group,
    para_bottom_border_pad_pt, para_top_border_pad_pt, row_blocked_by_obstacle,
    slice_row_for_height, take_cell_blocks_within,
};

pub(super) fn is_suppressed_hide_mark_para(
    blocks: &[CellBuiltBlock],
    idx: usize,
    p: &BuiltParagraphLines,
    hide_mark: bool,
) -> bool {
    hide_mark
        && is_empty_cell_para(p)
        && (idx + 1 == blocks.len() || cell_has_only_empty_paras(blocks))
}

pub(super) fn vertical_para_height_pt(p: &BuiltParagraphLines) -> f64 {
    if p.lines.is_empty() {
        p.empty_line_height_pt
    } else {
        p.lines
            .iter()
            .map(|l| l.rect.height())
            .fold(0.0_f64, f64::max)
    }
}

pub(super) fn measure_cell_blocks_height(
    blocks: &[CellBuiltBlock],
    fixed_spacing: bool,
    allow_same_style_space: bool,
    hide_mark: bool,
) -> f64 {
    if hide_mark && cell_has_only_empty_paras(blocks) {
        return 0.0;
    }
    let mut y = 0.0_f64;
    let mut prev_para: Option<&BuiltParagraphLines> = None;
    let mut idx = 0usize;
    while idx < blocks.len() {
        match &blocks[idx] {
            CellBuiltBlock::Paragraph(p) if p.vertical_mode.is_vertical_flow() => {
                if let Some(pr) = prev_para {
                    y += pr
                        .para_style
                        .space_after_pt
                        .clamp(0.0, MAX_PARAGRAPH_SPACING_PT);
                }
                let mut band_h = 0.0_f64;
                let mut last_vert: Option<&BuiltParagraphLines> = None;
                while idx < blocks.len()
                    && let CellBuiltBlock::Paragraph(vp) = &blocks[idx]
                    && vp.vertical_mode.is_vertical_flow()
                {
                    if !is_suppressed_hide_mark_para(blocks, idx, vp, hide_mark) {
                        band_h = band_h.max(vertical_para_height_pt(vp));
                        last_vert = Some(vp);
                    }
                    idx += 1;
                }
                y += band_h;
                prev_para = last_vert;
            }
            CellBuiltBlock::Paragraph(p) => {
                if is_suppressed_hide_mark_para(blocks, idx, p, hide_mark) {
                    idx += 1;
                    continue;
                }
                let (gap, _, _) =
                    cell_para_gap(prev_para, p, false, fixed_spacing, allow_same_style_space);
                let prev_same = prev_para.is_some_and(|pr| border_group_matches(pr, p));
                let next_para = blocks.get(idx + 1).and_then(|n| match n {
                    CellBuiltBlock::Paragraph(np) if !np.vertical_mode.is_vertical_flow() => {
                        Some(np.as_ref())
                    }
                    _ => None,
                });
                let next_same = next_para_continues_border_group(p, next_para);
                let pad_t = para_top_border_pad_pt(p, prev_same);
                let pad_b = para_bottom_border_pad_pt(p, next_same);
                y += gap + pad_t + paragraph_natural_height(p) + pad_b;
                prev_para = Some(p);
                idx += 1;
            }
            CellBuiltBlock::NestedTable(tbl) => {
                if let Some(pr) = prev_para {
                    y += pr.para_style.space_after_pt;
                }
                y += tbl.total_height_pt();
                prev_para = None;
                idx += 1;
            }
        }
    }
    if let Some(pr) = prev_para
        && !pr.vertical_mode.is_vertical_flow()
    {
        y += pr
            .para_style
            .space_after_pt
            .clamp(0.0, MAX_PARAGRAPH_SPACING_PT);
    }
    y
}

pub(super) fn paragraph_natural_height(p: &BuiltParagraphLines) -> f64 {
    if p.lines.is_empty() {
        p.empty_line_height_pt
    } else {
        p.lines.iter().map(|l| l.rect.height()).sum()
    }
}

pub(super) fn solve_row_heights(
    parsed: &ParsedTable,
    cell_content_heights: &[Vec<f64>],
) -> Vec<f64> {
    let row_count = parsed.rows.len();
    let mut row_heights = vec![0.0_f64; row_count];

    for (r_idx, row) in parsed.rows.iter().enumerate() {
        let mut max_single = 0.0_f64;
        for (c_idx, cell) in row.cells.iter().enumerate() {
            if cell.is_vmerge_continue || cell.row_span > 1 {
                continue;
            }
            let ch = cell_content_heights[r_idx][c_idx];
            let border_pad = super::super::borders::cell_horiz_border_pad_pt(parsed, r_idx, c_idx);
            let spacing_pad = 2.0 * row.cell_spacing_pt;
            let total = cell.margins.top + ch + cell.margins.bottom + border_pad + spacing_pad;
            max_single = max_single.max(total);
        }
        row_heights[r_idx] = match row.height_spec {
            RowHeightSpec::Exact(h) => h.max(1.0),
            RowHeightSpec::AtLeast(h) => max_single.max(h),
            RowHeightSpec::Auto => max_single,
        };
    }

    // Collect vertical merges and sort by ending row so final merged row reserves overflow.
    let mut merges: Vec<(usize, usize, usize, f64)> = Vec::new();
    for (r_idx, row) in parsed.rows.iter().enumerate() {
        for (c_idx, cell) in row.cells.iter().enumerate() {
            if !cell.is_vmerge_continue && cell.row_span >= 2 {
                let border_pad =
                    super::super::borders::cell_horiz_border_pad_pt(parsed, r_idx, c_idx);
                let spacing_pad = row.cell_spacing_pt
                    + parsed
                        .rows
                        .get(cell.vmerge_end_row)
                        .map_or(row.cell_spacing_pt, |er| er.cell_spacing_pt);
                let needed = cell.margins.top
                    + cell_content_heights[r_idx][c_idx]
                    + cell.margins.bottom
                    + border_pad
                    + spacing_pad;
                merges.push((r_idx, cell.vmerge_end_row, c_idx, needed));
            }
        }
    }
    merges.sort_by_key(|m| (m.1, m.0));

    for (start_r, end_r, _, needed) in merges {
        let current_sum: f64 = row_heights[start_r..=end_r].iter().sum();
        if needed > current_sum {
            let deficit = needed - current_sum;
            let target_r = (start_r..=end_r)
                .rev()
                .find(|&k| !matches!(parsed.rows[k].height_spec, RowHeightSpec::Exact(_)))
                .unwrap_or(end_r);
            if !matches!(parsed.rows[target_r].height_spec, RowHeightSpec::Exact(_)) {
                row_heights[target_r] += deficit;
            }
        }
    }

    row_heights
}

pub(super) fn count_leading_header_rows(rows: &[ParsedRow]) -> usize {
    let mut count = 0usize;
    for r in rows {
        if r.is_tbl_header {
            count += 1;
        } else {
            break;
        }
    }
    if count >= rows.len() { 0 } else { count }
}

pub(crate) fn paginate_table_across_pages(
    pages: &mut Vec<ActiveColumnPage>,
    mut cursor: PaginationCursor<'_>,
    table: &PreparedTable,
    compat: &CompatibilityProfile,
    settlement: &mut FieldSettlementState,
) -> Result<(), LayoutError> {
    if table.parsed.rows.is_empty() {
        return Ok(());
    }

    // Advance past previous paragraph's spaceAfter before placing an inline table
    // or a text-anchored/inline floating table. Page/margin-anchored floats do not
    // interrupt body paragraph spacing unless they actually advance cursor_y.
    if let Some(ap) = pages.last_mut() {
        let needs_flow_advance = table.parsed.float_spec.is_none_or(|fp| {
            fp.vert_anchor == FloatVertAnchor::Text || fp.y_spec == Some(FloatYSpec::Inline)
        });
        if needs_flow_advance {
            ap.sync_for_horizontal_flow();
            let ignore_space_for_wrap = table.parsed.float_spec.is_none()
                && !ap.wrap_obstacles.is_empty()
                && compat.applies(CompatibilityRule::LayoutRawTableWidth);
            if !ignore_space_for_wrap
                && !at_column_top(Some(ap))
                && let Some(prev_p) = ap.last_para_in_col.as_deref()
            {
                ap.cursor_y += prev_p.para_style.space_after_pt;
            }
            ap.last_para_in_col = None;
            ap.continued_border_para = None;
        }
    }

    // Handle floating table (`w:tblpPr`) + `DoNotBreakWrappedTables` + wrap obstacles.
    if let Some(fp) = table.parsed.float_spec {
        let usable_page_h = {
            let ap = pages.last().expect("active page");
            (ap.spec.height_pt - ap.spec.margin_bottom_pt - ap.col_top_pt()).max(18.0)
        };
        let total_h = table.total_height_pt();
        let keep_whole = compat.applies(CompatibilityRule::DoNotBreakWrappedTables)
            && total_h <= usable_page_h + 0.5;
        if keep_whole {
            let fits_here = if cursor.virtual_unbounded {
                true
            } else {
                let ap = pages.last().expect("active page");
                let col_bottom = ap.spec.height_pt - ap.spec.margin_bottom_pt;
                let x0 = compute_float_x(ap, fp, table.table_width_pt);
                let start_y = avoid_float_overlap_y(
                    ap,
                    fp,
                    x0,
                    compute_float_y(ap, fp, total_h),
                    table.table_width_pt,
                    total_h,
                );
                start_y + total_h <= col_bottom + 0.5
            };
            if !fits_here && !at_column_top(pages.last()) {
                advance_column_or_page_cursor(pages, &mut cursor)?;
            }
            let ap = pages.last_mut().expect("active page");
            let x0 = compute_float_x(ap, fp, table.table_width_pt);
            let raw_y0 = compute_float_y(ap, fp, total_h);
            let y0 = avoid_float_overlap_y(ap, fp, x0, raw_y0, table.table_width_pt, total_h);
            emit_whole_table_on_page(
                ap,
                table,
                MaterializePos {
                    x0,
                    y0,
                    fixed_spacing: cursor.fixed_spacing,
                    allow_same_style_space: table.allow_space_of_same_style_in_table,
                    collect_tc: cursor.collect_tc,
                },
                compat,
                settlement,
            );
            let rect = Rect::new(x0, y0, x0 + table.table_width_pt, y0 + total_h);
            if register_float_table_obstacle_and_cursor(ap, fp, rect) {
                ap.last_para_in_col = None;
                ap.continued_border_para = None;
            }
            return Ok(());
        }
        return paginate_table_fragments(pages, &mut cursor, table, Some(fp), compat, settlement);
    }

    paginate_table_fragments(pages, &mut cursor, table, None, compat, settlement)
}

pub(super) fn compute_float_x(ap: &ActiveColumnPage, fp: TableFloatSpec, table_w: f64) -> f64 {
    let col = &ap.spec.columns[ap.cur_col_idx];
    let (ax0, ax1) = match fp.horz_anchor {
        FloatHorzAnchor::Page => (0.0, ap.spec.width_pt),
        FloatHorzAnchor::Margin => (
            ap.spec.margin_left_pt,
            (ap.spec.width_pt - ap.spec.margin_right_pt).max(ap.spec.margin_left_pt),
        ),
        FloatHorzAnchor::Text => {
            let cx0 = ap.spec.margin_left_pt + col.x_offset_pt;
            (cx0, cx0 + col.width_pt)
        }
    };
    match fp.x_spec {
        Some(FloatXSpec::Left) => ax0,
        Some(FloatXSpec::Center) => ax0 + ((ax1 - ax0) - table_w) * 0.5,
        Some(FloatXSpec::Right) => ax1 - table_w,
        None => ax0 + fp.x_pt,
    }
}

pub(super) fn compute_float_y(ap: &ActiveColumnPage, fp: TableFloatSpec, table_h: f64) -> f64 {
    let (ay0, ay1) = match fp.vert_anchor {
        FloatVertAnchor::Page => (0.0, ap.spec.height_pt),
        FloatVertAnchor::Margin => (
            ap.spec.margin_top_pt,
            (ap.spec.height_pt - ap.spec.margin_bottom_pt).max(ap.spec.margin_top_pt),
        ),
        FloatVertAnchor::Text => (ap.cursor_y, ap.spec.height_pt - ap.spec.margin_bottom_pt),
    };
    match fp.y_spec {
        Some(FloatYSpec::Inline) => ap.cursor_y,
        Some(FloatYSpec::Top) => ay0,
        Some(FloatYSpec::Center) => ay0 + ((ay1 - ay0) - table_h) * 0.5,
        Some(FloatYSpec::Bottom) => ay1 - table_h,
        None => {
            let y = ay0 + fp.y_pt;
            match fp.vert_anchor {
                FloatVertAnchor::Page | FloatVertAnchor::Margin => {
                    y.clamp(0.0, (ap.spec.height_pt - 12.0).max(0.0))
                }
                FloatVertAnchor::Text => y.max(0.0),
            }
        }
    }
}

pub(super) fn avoid_float_overlap_y(
    ap: &ActiveColumnPage,
    fp: TableFloatSpec,
    x0: f64,
    mut y0: f64,
    table_w: f64,
    est_h: f64,
) -> f64 {
    if !fp.overlap_never {
        return y0;
    }
    let fx0 = x0 - fp.left_from_text_pt;
    let fx1 = x0 + table_w + fp.right_from_text_pt;
    for _ in 0..ap.wrap_obstacles.len().max(1) {
        let fy0 = y0 - fp.top_from_text_pt;
        let fy1 = y0 + est_h + fp.bottom_from_text_pt;
        let mut pushed = false;
        for obs in &ap.wrap_obstacles {
            if obs.wrap_kind == DrawingWrapKind::None {
                continue;
            }
            if fx1 > obs.outer_rect.x0 + 0.5
                && fx0 < obs.outer_rect.x1 - 0.5
                && fy1 > obs.outer_rect.y0 + 0.5
                && fy0 < obs.outer_rect.y1 - 0.5
            {
                let next_y = obs.outer_rect.y1 + fp.top_from_text_pt;
                if next_y > y0 + 0.1 {
                    y0 = next_y;
                    pushed = true;
                }
            }
        }
        if !pushed {
            break;
        }
    }
    y0
}

pub(super) fn register_float_table_obstacle_and_cursor(
    ap: &mut ActiveColumnPage,
    fp: TableFloatSpec,
    rect: Rect,
) -> bool {
    let obs_rect = Rect::new(
        rect.x0 - fp.left_from_text_pt,
        rect.y0 - fp.top_from_text_pt,
        rect.x1 + fp.right_from_text_pt,
        rect.y1 + fp.bottom_from_text_pt,
    );
    ap.wrap_obstacles.push(WrapObstacle {
        outer_rect: obs_rect,
        wrap_kind: DrawingWrapKind::Square,
        wrap_text: DrawingWrapText::BothSides,
        dist: DrawingWrapPaddingPt {
            left: fp.left_from_text_pt,
            top: fp.top_from_text_pt,
            right: fp.right_from_text_pt,
            bottom: fp.bottom_from_text_pt,
        },
        polygon_pt: Arc::from([]),
    });
    let col = &ap.spec.columns[ap.cur_col_idx];
    let col_x0 = ap.spec.margin_left_pt + col.x_offset_pt;
    let col_x1 = col_x0 + col.width_pt;
    let side_room = (obs_rect.x0 - col_x0).max(col_x1 - obs_rect.x1);
    let prev_y = ap.cursor_y;
    if fp.y_spec == Some(FloatYSpec::Inline) || side_room < 36.0 {
        ap.cursor_y = ap.cursor_y.max(rect.y1 + fp.bottom_from_text_pt);
    }
    ap.cursor_y > prev_y + 1e-6
}

pub(super) fn emit_whole_table_on_page(
    ap: &mut ActiveColumnPage,
    table: &PreparedTable,
    pos: MaterializePos,
    compat: &CompatibilityProfile,
    settlement: &mut FieldSettlementState,
) {
    let slices: Vec<RowFragBuild> = (0..table.parsed.rows.len())
        .map(|r| RowFragBuild {
            src_row_idx: r,
            is_repeated_header: false,
            is_row_continuation: false,
            height_pt: table.row_heights_pt[r],
            cell_slices: None,
        })
        .collect();
    let mut cell_anchors = Vec::new();
    let table_box = materialize_table_box(
        ap,
        table,
        &slices,
        pos,
        compat,
        MaterializeOutputs {
            vmerge_carries: None,
            floating_anchors: &mut cell_anchors,
            settlement,
        },
    );
    ap.floating_anchors.extend(cell_anchors);
    ap.col_blocks[ap.cur_col_idx].push(BlockBox::Table(Arc::new(table_box)));
}

pub(super) fn cursor_is_start(cur: &(usize, CellBlockCursor)) -> bool {
    cur.0 == 0 && matches!(cur.1, CellBlockCursor::Line(0))
}

/// Computes the `(x0, y0)` origin for an inline table, wrapping beside active
/// floating obstacles when a clear horizontal segment fits `table.table_width_pt`,
/// or advancing vertically past blocking obstacles when no segment fits.
pub(super) fn inline_table_origin_for_obstacles(
    ap: &ActiveColumnPage,
    table: &PreparedTable,
    band_h: f64,
    col_top_initial: bool,
    virtual_unbounded: bool,
    compat: &CompatibilityProfile,
) -> (f64, f64) {
    let col = &ap.spec.columns[ap.cur_col_idx];
    let col_x0 = ap.spec.margin_left_pt + col.x_offset_pt;
    let col_x1 = col_x0 + col.width_pt;
    let default_x0 = col_x0 + table.table_x0_offset_pt;
    let mut y = ap.cursor_y;
    let col_bottom = ap.spec.height_pt - ap.spec.margin_bottom_pt;
    if virtual_unbounded || ap.wrap_obstacles.is_empty() || y >= col_bottom {
        return (default_x0, y);
    }
    let band_h = band_h.max(1.0);
    for _ in 0..=ap.wrap_obstacles.len().max(1) {
        let band_y1 = (y + band_h).min(col_bottom);
        if band_y1 <= y + 1e-4 {
            break;
        }
        let segs = crate::drawing::available_segments_for_band(
            col_x0,
            col_x1,
            y,
            band_y1,
            &ap.wrap_obstacles,
            compat,
        );
        let narrowed = segs.len() != 1 || segs[0].0 > col_x0 + 0.5 || segs[0].1 < col_x1 - 0.5;
        if !narrowed {
            return (default_x0, y);
        }
        let block_wrap_squeeze = compat.applies(CompatibilityRule::DoNotAutofitConstrainedTables)
            && (table.parsed.tbl_w != super::super::grid::TblWidth::Auto
                || table.parsed.rows.iter().any(|r| {
                    r.cells
                        .iter()
                        .any(|c| c.preferred_w != super::super::grid::TblWidth::Auto)
                }));
        if !block_wrap_squeeze
            && let Some((seg_x0, seg_x1)) = segs
                .iter()
                .copied()
                .filter(|(s0, s1)| (s1 - s0) >= table.table_width_pt - 0.5)
                .max_by(|a, b| (a.1 - a.0).total_cmp(&(b.1 - b.0)))
        {
            let seg_w = seg_x1 - seg_x0;
            let x0 = match (table.parsed.bidi_visual, table.parsed.align) {
                (false, TableAlign::Left) => seg_x0 + table.parsed.indent_pt.max(0.0),
                (true, TableAlign::Left) => {
                    seg_x1 - table.table_width_pt - table.parsed.indent_pt.max(0.0)
                }
                (_, TableAlign::Center) => seg_x0 + (seg_w - table.table_width_pt) * 0.5,
                (false, TableAlign::Right) => seg_x1 - table.table_width_pt,
                (true, TableAlign::Right) => seg_x0,
            };
            return (x0, y);
        }
        let Some(next_y) = crate::drawing::next_obstacle_clear_y(y, band_y1, &ap.wrap_obstacles)
        else {
            break;
        };
        if next_y <= y + 1e-4 {
            break;
        }
        if col_top_initial && next_y + band_h > col_bottom + 0.5 {
            return (default_x0, ap.cursor_y);
        }
        y = next_y;
    }
    (default_x0, y)
}

fn min_carried_vmerge_row_height(
    table: &PreparedTable,
    row_idx: usize,
    frag_rows: &[RowFragBuild],
    vmerge_carries: &VMergeCarryMap,
    fixed_spacing: bool,
) -> f64 {
    let mut min_h = 0.0_f64;
    if vmerge_carries.is_empty()
        || matches!(
            table.parsed.rows[row_idx].height_spec,
            RowHeightSpec::Exact(_)
        )
    {
        return 0.0;
    }
    for cell in &table.parsed.rows[row_idx].cells {
        if !cell.is_vmerge_continue {
            continue;
        }
        let Some(anchor) = cell.vmerge_anchor else {
            continue;
        };
        if frag_rows
            .iter()
            .any(|fr| !fr.is_repeated_header && fr.src_row_idx == anchor.0)
        {
            continue;
        }
        let anchor_cell = &table.parsed.rows[anchor.0].cells[anchor.1];
        if anchor_cell.vmerge_end_row != row_idx {
            continue;
        }
        let Some(sc) = vmerge_carries.get(&anchor) else {
            continue;
        };
        let (_, _, taken_h) = take_cell_blocks_within(
            &table.cell_blocks[anchor.0][anchor.1],
            sc.clone(),
            1e9,
            true,
            CellSpacingOpts {
                fixed_spacing,
                allow_same_style_space: table.allow_space_of_same_style_in_table,
            },
        );
        if taken_h <= 0.0 {
            continue;
        }
        let top_mar = if cursor_is_start(sc) {
            anchor_cell.margins.top
        } else {
            0.0
        };
        let mut already_h = 0.0_f64;
        let mut first_cont: Option<(usize, bool)> = None;
        for fr in frag_rows {
            if !fr.is_repeated_header && fr.src_row_idx > anchor.0 && fr.src_row_idx < row_idx {
                if first_cont.is_none() {
                    first_cont = Some((fr.src_row_idx, fr.is_row_continuation));
                }
                already_h += fr.height_pt;
            }
        }
        let sp_top = match first_cont {
            Some((_, true)) => 0.0,
            Some((src_r, false)) => table.parsed.rows[src_r].cell_spacing_pt,
            None => table.parsed.rows[row_idx].cell_spacing_pt,
        };
        let sp_bot = table.parsed.rows[row_idx].cell_spacing_pt;
        let border_pad =
            super::super::borders::cell_horiz_border_pad_pt(&table.parsed, anchor.0, anchor.1);
        let needed_span =
            top_mar + taken_h + anchor_cell.margins.bottom + border_pad + sp_top + sp_bot;
        min_h = min_h.max(needed_span - already_h);
    }
    min_h
}

fn finish_row_slice_height(
    table: &PreparedTable,
    row_idx: usize,
    frag_rows: &[RowFragBuild],
    vmerge_carries: &VMergeCarryMap,
    fixed_spacing: bool,
    base_h: f64,
    is_final_slice: bool,
) -> f64 {
    if is_final_slice {
        base_h.max(min_carried_vmerge_row_height(
            table,
            row_idx,
            frag_rows,
            vmerge_carries,
            fixed_spacing,
        ))
    } else {
        base_h
    }
}

fn initial_row_height_for_obstacles(
    table: &PreparedTable,
    row_idx: usize,
    frag_rows: &[RowFragBuild],
    vmerge_carries: &VMergeCarryMap,
    fixed_spacing: bool,
) -> f64 {
    let carried_h = if row_idx < table.parsed.rows.len() {
        min_carried_vmerge_row_height(table, row_idx, frag_rows, vmerge_carries, fixed_spacing)
    } else {
        0.0
    };
    table
        .row_heights_pt
        .get(row_idx)
        .copied()
        .unwrap_or(14.0)
        .max(carried_h)
        .max(1.0)
}

pub(super) fn paginate_table_fragments(
    pages: &mut Vec<ActiveColumnPage>,
    cursor: &mut PaginationCursor<'_>,
    table: &PreparedTable,
    float_spec: Option<TableFloatSpec>,
    compat: &CompatibilityProfile,
    settlement: &mut FieldSettlementState,
) -> Result<(), LayoutError> {
    let total_rows = table.parsed.rows.len();
    let mut row_idx = 0usize;
    let mut active_split: Option<RowSplitCursor> = None;
    let mut vmerge_carries: VMergeCarryMap = BTreeMap::new();
    let mut placed_any_table_frag = false;

    let usable_h = {
        let ap = pages.last().expect("active page");
        (ap.spec.height_pt - ap.spec.margin_bottom_pt - ap.col_top_pt()).max(18.0)
    };
    let repeat_headers = !cursor.virtual_unbounded
        && table.header_count > 0
        && table.header_height_pt < usable_h - 1.0;

    while row_idx < total_rows {
        let mut frag_rows: Vec<RowFragBuild> = Vec::new();
        let col_top_initial = at_column_top(pages.last());
        let (page_x0, mut cur_y) = {
            let ap = pages.last().expect("active page");
            if let Some(fp) = float_spec {
                let fx0 = compute_float_x(ap, fp, table.table_width_pt);
                let fy0 = if !placed_any_table_frag {
                    let raw_y0 = compute_float_y(ap, fp, table.total_height_pt());
                    avoid_float_overlap_y(
                        ap,
                        fp,
                        fx0,
                        raw_y0,
                        table.table_width_pt,
                        table.row_heights_pt.get(row_idx).copied().unwrap_or(14.0),
                    )
                } else {
                    ap.col_top_pt()
                };
                (fx0, fy0)
            } else {
                let row_h = initial_row_height_for_obstacles(
                    table,
                    row_idx,
                    &frag_rows,
                    &vmerge_carries,
                    cursor.fixed_spacing,
                );
                let inline_band_h = if active_split.is_some()
                    || (!table.parsed.rows[row_idx].cant_split
                        && can_row_split_across_pages(table, row_idx))
                {
                    min_row_slice_height(table, row_idx, cursor.fixed_spacing)
                        .min(row_h)
                        .max(1.0)
                } else {
                    row_h
                };
                inline_table_origin_for_obstacles(
                    ap,
                    table,
                    inline_band_h,
                    col_top_initial,
                    cursor.virtual_unbounded,
                    compat,
                )
            }
        };
        let frag_y0 = cur_y;
        let col_bottom = if cursor.virtual_unbounded {
            f64::INFINITY
        } else {
            let ap = pages.last().expect("active page");
            ap.spec.height_pt - ap.spec.margin_bottom_pt
        };

        let emit_headers_now =
            placed_any_table_frag && repeat_headers && row_idx >= table.header_count;
        if emit_headers_now {
            let first_body_min = min_row_slice_height(table, row_idx, cursor.fixed_spacing);
            if !col_top_initial
                && cur_y + table.header_height_pt + first_body_min > col_bottom + 0.5
            {
                advance_column_or_page_cursor(pages, cursor)?;
                continue;
            }
            for (h_idx, &hh) in table
                .row_heights_pt
                .iter()
                .enumerate()
                .take(table.header_count)
            {
                frag_rows.push(RowFragBuild {
                    src_row_idx: h_idx,
                    is_repeated_header: true,
                    is_row_continuation: false,
                    height_pt: hh,
                    cell_slices: None,
                });
                cur_y += hh;
            }
        }

        let mut placed_body_on_this_page = false;
        let mut split_for_row_obstacle = false;
        let rows_apart = float_spec.is_none()
            && !cursor.virtual_unbounded
            && compat.applies(CompatibilityRule::LayoutTableRowsApart);
        while row_idx < total_rows {
            let avail_h = (col_bottom - cur_y).max(0.0);
            let fresh_band = col_top_initial && !placed_body_on_this_page;

            if rows_apart
                && placed_body_on_this_page
                && active_split.is_none()
                && row_blocked_by_obstacle(
                    pages.last().expect("active page"),
                    (page_x0, page_x0 + table.table_width_pt),
                    (cur_y, table.row_heights_pt[row_idx], avail_h),
                    compat,
                )
            {
                split_for_row_obstacle = true;
                break;
            }

            if let Some(mut split_cur) = active_split.take() {
                let RowSliceResult {
                    sliced_cells: sliced,
                    next_cursors: next_cur,
                    frag_h,
                } = slice_row_for_height(
                    table,
                    &split_cur,
                    avail_h,
                    fresh_band,
                    CellSpacingOpts {
                        fixed_spacing: cursor.fixed_spacing,
                        allow_same_style_space: table.allow_space_of_same_style_in_table,
                    },
                );
                if frag_h <= 0.0 && !fresh_band {
                    active_split = Some(split_cur);
                    break;
                }
                let base_h = if fresh_band { frag_h.max(1.0) } else { frag_h };
                let used_h = finish_row_slice_height(
                    table,
                    split_cur.row_idx,
                    &frag_rows,
                    &vmerge_carries,
                    cursor.fixed_spacing,
                    base_h,
                    next_cur.is_none(),
                );
                frag_rows.push(RowFragBuild {
                    src_row_idx: split_cur.row_idx,
                    is_repeated_header: false,
                    is_row_continuation: split_cur.has_emitted_first_frag,
                    height_pt: used_h,
                    cell_slices: Some(sliced),
                });
                placed_body_on_this_page = true;
                if let Some(nc) = next_cur {
                    split_cur.cursors = nc;
                    split_cur.has_emitted_first_frag = true;
                    active_split = Some(split_cur);
                    break;
                }
                cur_y += used_h;
                row_idx += 1;
                continue;
            }

            let row_h = table.row_heights_pt[row_idx].max(min_carried_vmerge_row_height(
                table,
                row_idx,
                &frag_rows,
                &vmerge_carries,
                cursor.fixed_spacing,
            ));
            if cursor.virtual_unbounded || row_h <= avail_h + 0.5 {
                frag_rows.push(RowFragBuild {
                    src_row_idx: row_idx,
                    is_repeated_header: false,
                    is_row_continuation: false,
                    height_pt: row_h,
                    cell_slices: None,
                });
                cur_y += row_h;
                placed_body_on_this_page = true;
                row_idx += 1;
                continue;
            }

            // Row does not fit whole on this page.
            let row = &table.parsed.rows[row_idx];
            if !fresh_band
                && (row.cant_split
                    || avail_h < min_row_slice_height(table, row_idx, cursor.fixed_spacing))
            {
                break;
            }

            // Either !cant_split with some room, OR oversized cant_split on fresh_band!
            let init_cur = RowSplitCursor {
                row_idx,
                cursors: vec![(0, CellBlockCursor::Line(0)); row.cells.len()],
                has_emitted_first_frag: false,
            };
            if can_row_split_across_pages(table, row_idx) {
                let RowSliceResult {
                    sliced_cells: sliced,
                    next_cursors: next_cur,
                    frag_h,
                } = slice_row_for_height(
                    table,
                    &init_cur,
                    avail_h,
                    fresh_band,
                    CellSpacingOpts {
                        fixed_spacing: cursor.fixed_spacing,
                        allow_same_style_space: table.allow_space_of_same_style_in_table,
                    },
                );
                if frag_h > 0.0 || fresh_band {
                    let used_h = finish_row_slice_height(
                        table,
                        row_idx,
                        &frag_rows,
                        &vmerge_carries,
                        cursor.fixed_spacing,
                        frag_h.max(1.0),
                        next_cur.is_none(),
                    );
                    frag_rows.push(RowFragBuild {
                        src_row_idx: row_idx,
                        is_repeated_header: false,
                        is_row_continuation: false,
                        height_pt: used_h,
                        cell_slices: Some(sliced),
                    });
                    placed_body_on_this_page = true;
                    if let Some(nc) = next_cur {
                        active_split = Some(RowSplitCursor {
                            row_idx,
                            cursors: nc,
                            has_emitted_first_frag: true,
                        });
                        break;
                    }
                    cur_y += used_h;
                    row_idx += 1;
                    continue;
                }
            }

            if fresh_band {
                // Unsplittable single row taller than page: place it whole to guarantee progress.
                frag_rows.push(RowFragBuild {
                    src_row_idx: row_idx,
                    is_repeated_header: false,
                    is_row_continuation: false,
                    height_pt: row_h,
                    cell_slices: None,
                });
                placed_body_on_this_page = true;
                row_idx += 1;
            }
            break;
        }

        if placed_body_on_this_page {
            let ap = pages.last_mut().expect("active page");
            let mut cell_anchors = Vec::new();
            let table_box = materialize_table_box(
                ap,
                table,
                &frag_rows,
                MaterializePos {
                    x0: page_x0,
                    y0: frag_y0,
                    fixed_spacing: cursor.fixed_spacing,
                    allow_same_style_space: table.allow_space_of_same_style_in_table,
                    collect_tc: cursor.collect_tc,
                },
                compat,
                MaterializeOutputs {
                    vmerge_carries: Some(&mut vmerge_carries),
                    floating_anchors: &mut cell_anchors,
                    settlement,
                },
            );
            ap.floating_anchors.extend(cell_anchors);
            let rect = table_box.rect;
            ap.col_blocks[ap.cur_col_idx].push(BlockBox::Table(Arc::new(table_box)));
            if let Some(fp) = float_spec {
                if register_float_table_obstacle_and_cursor(ap, fp, rect) {
                    ap.last_para_in_col = None;
                    ap.continued_border_para = None;
                }
            } else {
                ap.cursor_y = rect.y1;
                ap.last_para_in_col = None;
                ap.continued_border_para = None;
            }
            placed_any_table_frag = true;
        }

        if (row_idx < total_rows || active_split.is_some()) && !split_for_row_obstacle {
            advance_column_or_page_cursor(pages, cursor)?;
        }
    }
    Ok(())
}
