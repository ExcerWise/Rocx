use super::{
    ActiveColumnPage, BorderBox, BorderRunEdges, BuiltParagraphLines, CellBlockCursor,
    CellBuiltBlock, CellSpacingOpts, CellVAlign, CompatibilityProfile, FragRowSlice,
    MAX_NESTED_SPLIT_DEPTH, MAX_PARAGRAPH_SPACING_PT, NestedSliceResult, ParsedTable,
    PreparedTable, Rect, RowFragBuild, RowHeightSpec, RowSliceResult, RowSplitCursor,
    SlicedCellContent, TakenNestedRow, border_group_matches, cell_para_gap, count_fitting_lines,
    emit_fragment_borders, emit_table_perimeter_borders, next_para_continues_border_group,
    para_bottom_border_pad_pt, para_top_border_pad_pt, vertical_para_height_pt,
};

pub(super) fn row_blocked_by_obstacle(
    ap: &ActiveColumnPage,
    x_span: (f64, f64),
    y_row: (f64, f64, f64),
    compat: &CompatibilityProfile,
) -> bool {
    let (cur_y, row_h, avail_h) = y_row;
    if ap.wrap_obstacles.is_empty() || row_h > avail_h + 0.5 {
        return false;
    }
    let col = &ap.spec.columns[ap.cur_col_idx];
    let col_x0 = ap.spec.margin_left_pt + col.x_offset_pt;
    let col_x1 = col_x0 + col.width_pt;
    let segs = crate::drawing::available_segments_for_band(
        col_x0,
        col_x1,
        cur_y,
        (cur_y + row_h).max(cur_y + 1.0),
        &ap.wrap_obstacles,
        compat,
    );
    !segs
        .iter()
        .any(|&(s0, s1)| s0 <= x_span.0 + 0.5 && s1 >= x_span.1 - 0.5)
}

pub(super) fn min_row_slice_height(
    table: &PreparedTable,
    row_idx: usize,
    fixed_spacing: bool,
) -> f64 {
    let row = &table.parsed.rows[row_idx];
    let mut min_h = 0.0_f64;
    for (c_idx, cell) in row.cells.iter().enumerate() {
        if cell.is_vmerge_continue || cell.row_span > 1 {
            continue;
        }
        let first_blk_h = table.cell_blocks[row_idx][c_idx]
            .first()
            .map_or(0.0, |b| match b {
                CellBuiltBlock::Paragraph(p) => {
                    let before = p
                        .para_style
                        .space_before_pt
                        .clamp(0.0, MAX_PARAGRAPH_SPACING_PT);
                    before
                        + p.lines
                            .first()
                            .map_or(p.empty_line_height_pt, |l| l.rect.height())
                }
                CellBuiltBlock::NestedTable(nt) => {
                    if !nt.parsed.rows.is_empty() && can_row_split_across_pages(nt, 0) {
                        min_row_slice_height(nt, 0, fixed_spacing)
                    } else {
                        nt.row_heights_pt.first().copied().unwrap_or(12.0)
                    }
                }
            });
        let _ = fixed_spacing;
        min_h = min_h.max(cell.margins.top + first_blk_h);
    }
    min_h.max(12.0)
}

pub(super) fn can_row_split_across_pages(table: &PreparedTable, row_idx: usize) -> bool {
    can_row_split_across_pages_depth(table, row_idx, 0)
}

pub(super) fn can_row_split_across_pages_depth(
    table: &PreparedTable,
    row_idx: usize,
    depth: usize,
) -> bool {
    if depth > MAX_NESTED_SPLIT_DEPTH {
        return false;
    }
    let row = &table.parsed.rows[row_idx];
    if matches!(row.height_spec, RowHeightSpec::Exact(_)) {
        return false;
    }
    for (c_idx, cell) in row.cells.iter().enumerate() {
        if cell.is_vmerge_continue || cell.row_span > 1 {
            continue;
        }
        let blocks = &table.cell_blocks[row_idx][c_idx];
        if blocks.len() > 1 {
            return true;
        }
        match blocks.first() {
            Some(CellBuiltBlock::Paragraph(p)) if p.lines.len() > 1 => return true,
            Some(CellBuiltBlock::NestedTable(nt))
                if nt.parsed.rows.len() > 1
                    || (nt.parsed.rows.len() == 1
                        && can_row_split_across_pages_depth(nt, 0, depth + 1)) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

pub(super) fn slice_row_for_height(
    table: &PreparedTable,
    split_cur: &RowSplitCursor,
    avail_h: f64,
    force_progress: bool,
    spacing: CellSpacingOpts,
) -> RowSliceResult {
    slice_row_for_height_depth(table, split_cur, avail_h, force_progress, spacing, 0)
}

pub(super) fn slice_row_for_height_depth(
    table: &PreparedTable,
    split_cur: &RowSplitCursor,
    avail_h: f64,
    force_progress: bool,
    spacing: CellSpacingOpts,
    depth: usize,
) -> RowSliceResult {
    let r = split_cur.row_idx;
    let row = &table.parsed.rows[r];
    let mut sliced_cells = Vec::with_capacity(row.cells.len());
    let mut next_cursors = Vec::with_capacity(row.cells.len());
    let mut any_remaining = false;
    let mut any_placed = false;
    let mut max_frag_h = 0.0_f64;

    for (c_idx, cell) in row.cells.iter().enumerate() {
        if cell.is_vmerge_continue || cell.row_span > 1 {
            sliced_cells.push(SlicedCellContent {
                blocks: Vec::new(),
                top_margin_pt: 0.0,
                content_height_pt: 0.0,
            });
            next_cursors.push((0, CellBlockCursor::Line(0)));
            continue;
        }
        let top_mar = if split_cur.has_emitted_first_frag {
            0.0
        } else {
            cell.margins.top
        };
        let blocks = &table.cell_blocks[r][c_idx];
        let start_cur = split_cur
            .cursors
            .get(c_idx)
            .cloned()
            .unwrap_or((0, CellBlockCursor::Line(0)));
        let avail_inner = (avail_h - top_mar).max(0.0);

        let (taken, (nb, ncur), content_h) = take_cell_blocks_within_depth(
            blocks,
            start_cur,
            avail_inner,
            force_progress,
            spacing,
            depth,
        );
        if nb < blocks.len() {
            any_remaining = true;
        }
        if !taken.is_empty() || blocks.is_empty() {
            any_placed = true;
        }
        let bot_mar = if nb >= blocks.len() {
            cell.margins.bottom
        } else {
            0.0
        };
        if !taken.is_empty() || blocks.is_empty() {
            max_frag_h = max_frag_h.max(top_mar + content_h + bot_mar);
        }
        sliced_cells.push(SlicedCellContent {
            blocks: taken,
            top_margin_pt: top_mar,
            content_height_pt: content_h,
        });
        next_cursors.push((nb, ncur));
    }

    if !any_placed && any_remaining && !force_progress {
        return RowSliceResult {
            sliced_cells: Vec::new(),
            next_cursors: Some(split_cur.cursors.clone()),
            frag_h: 0.0,
        };
    }

    let next_cursors = any_remaining.then_some(next_cursors);
    RowSliceResult {
        sliced_cells,
        next_cursors,
        frag_h: max_frag_h,
    }
}

pub(super) fn slice_nested_table_within(
    nt: &PreparedTable,
    start: (usize, Option<&RowSplitCursor>),
    avail_h: f64,
    force_progress: bool,
    spacing: CellSpacingOpts,
    depth: usize,
) -> NestedSliceResult {
    let (start_row, active_row) = start;
    if start_row == 0 && active_row.is_none() && nt.total_height_pt() <= avail_h + 0.5 {
        return NestedSliceResult {
            fragment: Some(nt.clone()),
            next_cursor: None,
            used_h: nt.total_height_pt(),
        };
    }

    let total_rows = nt.parsed.rows.len();
    let mut taken_rows: Vec<TakenNestedRow> = Vec::new();
    let mut used_h = 0.0_f64;
    let mut r_idx = start_row;
    let mut next_cursor: Option<CellBlockCursor> = None;

    if let Some(rc) = active_row {
        let force_this = force_progress;
        let res = slice_row_for_height_depth(nt, rc, avail_h, force_this, spacing, depth + 1);
        if res.frag_h <= 0.0 && !force_this {
            return NestedSliceResult {
                fragment: None,
                next_cursor: Some(CellBlockCursor::NestedTable {
                    row_idx: rc.row_idx,
                    active_row: Some(Box::new(rc.clone())),
                }),
                used_h: 0.0,
            };
        }
        let h = if force_this {
            res.frag_h.max(1.0)
        } else {
            res.frag_h
        };
        used_h += h;
        let finished_row = res.next_cursors.is_none();
        taken_rows.push(TakenNestedRow {
            src_row_idx: rc.row_idx,
            height_pt: h,
            cell_slices: Some(res.sliced_cells),
            finished_row,
        });
        if let Some(nc) = res.next_cursors {
            next_cursor = Some(CellBlockCursor::NestedTable {
                row_idx: rc.row_idx,
                active_row: Some(Box::new(RowSplitCursor {
                    row_idx: rc.row_idx,
                    cursors: nc,
                    has_emitted_first_frag: true,
                })),
            });
            return build_nested_slice_result(nt, taken_rows, next_cursor, used_h);
        }
        r_idx = rc.row_idx + 1;
    }

    while r_idx < total_rows {
        let rem = (avail_h - used_h).max(0.0);
        let force_this = force_progress && taken_rows.is_empty();
        let row_h = nt.row_heights_pt[r_idx];
        if row_h <= rem + 0.5 {
            taken_rows.push(TakenNestedRow {
                src_row_idx: r_idx,
                height_pt: row_h,
                cell_slices: None,
                finished_row: true,
            });
            used_h += row_h;
            r_idx += 1;
            continue;
        }
        let row = &nt.parsed.rows[r_idx];
        let can_try_split = (force_this
            || (!row.cant_split && rem >= min_row_slice_height(nt, r_idx, spacing.fixed_spacing)))
            && depth < MAX_NESTED_SPLIT_DEPTH
            && can_row_split_across_pages_depth(nt, r_idx, depth + 1);
        if can_try_split {
            let init_cur = RowSplitCursor {
                row_idx: r_idx,
                cursors: vec![(0, CellBlockCursor::Line(0)); row.cells.len()],
                has_emitted_first_frag: false,
            };
            let res =
                slice_row_for_height_depth(nt, &init_cur, rem, force_this, spacing, depth + 1);
            if res.frag_h > 0.0 || force_this {
                let h = if force_this {
                    res.frag_h.max(1.0)
                } else {
                    res.frag_h
                };
                used_h += h;
                let finished_row = res.next_cursors.is_none();
                taken_rows.push(TakenNestedRow {
                    src_row_idx: r_idx,
                    height_pt: h,
                    cell_slices: Some(res.sliced_cells),
                    finished_row,
                });
                if let Some(nc) = res.next_cursors {
                    next_cursor = Some(CellBlockCursor::NestedTable {
                        row_idx: r_idx,
                        active_row: Some(Box::new(RowSplitCursor {
                            row_idx: r_idx,
                            cursors: nc,
                            has_emitted_first_frag: true,
                        })),
                    });
                    break;
                }
                r_idx += 1;
                continue;
            }
        }
        if force_this {
            taken_rows.push(TakenNestedRow {
                src_row_idx: r_idx,
                height_pt: row_h,
                cell_slices: None,
                finished_row: true,
            });
            used_h += row_h;
            r_idx += 1;
        }
        if r_idx < total_rows {
            next_cursor = Some(CellBlockCursor::NestedTable {
                row_idx: r_idx,
                active_row: None,
            });
        }
        break;
    }

    build_nested_slice_result(nt, taken_rows, next_cursor, used_h)
}

pub(super) fn build_nested_slice_result(
    nt: &PreparedTable,
    taken_rows: Vec<TakenNestedRow>,
    next_cursor: Option<CellBlockCursor>,
    used_h: f64,
) -> NestedSliceResult {
    if taken_rows.is_empty() {
        return NestedSliceResult {
            fragment: None,
            next_cursor,
            used_h: 0.0,
        };
    }
    let mut frag_parsed_rows = Vec::with_capacity(taken_rows.len());
    let mut row_heights_pt = Vec::with_capacity(taken_rows.len());
    let mut cell_blocks = Vec::with_capacity(taken_rows.len());
    let mut cell_content_heights = Vec::with_capacity(taken_rows.len());

    for (out_r, tr) in taken_rows.into_iter().enumerate() {
        let mut pr = nt.parsed.rows[tr.src_row_idx].clone();
        row_heights_pt.push(tr.height_pt);
        if let Some(sliced) = tr.cell_slices {
            pr.height_spec = RowHeightSpec::Auto;
            let mut row_blks = Vec::with_capacity(sliced.len());
            let mut row_ch = Vec::with_capacity(sliced.len());
            for (c_idx, sc) in sliced.into_iter().enumerate() {
                if let Some(cell) = pr.cells.get_mut(c_idx) {
                    cell.margins.top = sc.top_margin_pt;
                    if !tr.finished_row {
                        cell.margins.bottom = 0.0;
                        cell.v_align = CellVAlign::Top;
                    }
                }
                row_blks.push(sc.blocks);
                row_ch.push(sc.content_height_pt);
            }
            cell_blocks.push(row_blks);
            cell_content_heights.push(row_ch);
        } else {
            cell_blocks.push(nt.cell_blocks[tr.src_row_idx].clone());
            cell_content_heights.push(nt.cell_content_heights[tr.src_row_idx].clone());
        }
        for cell in &mut pr.cells {
            cell.is_vmerge_continue = false;
            cell.vmerge_anchor = None;
            cell.row_span = 1;
            cell.vmerge_end_row = out_r;
        }
        frag_parsed_rows.push(pr);
    }

    let slot_map =
        super::super::grid::resolve_vmerge_groups(&mut frag_parsed_rows, nt.parsed.col_count);
    let mut parsed = nt.parsed.clone();
    parsed.rows = frag_parsed_rows;
    parsed.slot_map = slot_map;

    NestedSliceResult {
        fragment: Some(PreparedTable {
            parsed,
            col_widths_pt: nt.col_widths_pt.clone(),
            table_width_pt: nt.table_width_pt,
            table_x0_offset_pt: nt.table_x0_offset_pt,
            row_heights_pt,
            cell_blocks,
            cell_content_heights,
            header_count: 0,
            header_height_pt: 0.0,
            allow_space_of_same_style_in_table: nt.allow_space_of_same_style_in_table,
        }),
        next_cursor,
        used_h,
    }
}

pub(super) fn take_cell_blocks_within(
    blocks: &[CellBuiltBlock],
    start: (usize, CellBlockCursor),
    avail_inner: f64,
    force_progress: bool,
    spacing: CellSpacingOpts,
) -> (Vec<CellBuiltBlock>, (usize, CellBlockCursor), f64) {
    take_cell_blocks_within_depth(blocks, start, avail_inner, force_progress, spacing, 0)
}

pub(super) fn take_vertical_band_within<'a>(
    blocks: &'a [CellBuiltBlock],
    band_start: usize,
    l_idx: usize,
    ctx: (f64, bool, Option<&'a BuiltParagraphLines>),
    out: &mut Vec<CellBuiltBlock>,
) -> Option<(usize, f64, &'a BuiltParagraphLines)> {
    let (rem_avail, allow_overflow_empty, prev_para) = ctx;
    let gap = prev_para.map_or(0.0, |pr| {
        pr.para_style
            .space_after_pt
            .clamp(0.0, MAX_PARAGRAPH_SPACING_PT)
    });
    let mut band_end = band_start;
    let mut band_h = 0.0_f64;
    let mut last_vert: Option<&BuiltParagraphLines> = None;
    while band_end < blocks.len()
        && let CellBuiltBlock::Paragraph(vp) = &blocks[band_end]
        && vp.vertical_mode.is_vertical_flow()
    {
        let h = if band_end == band_start && l_idx > 0 {
            if l_idx >= vp.lines.len() {
                0.0
            } else {
                vp.lines[l_idx..]
                    .iter()
                    .map(|l| l.rect.height())
                    .fold(0.0_f64, f64::max)
            }
        } else {
            vertical_para_height_pt(vp)
        };
        band_h = band_h.max(h);
        last_vert = Some(vp.as_ref());
        band_end += 1;
    }
    if gap + band_h > rem_avail + 0.5 && !allow_overflow_empty {
        return None;
    }
    for (idx, blk) in blocks[band_start..band_end].iter().enumerate() {
        if let CellBuiltBlock::Paragraph(vp) = blk {
            if idx == 0 && l_idx > 0 {
                let mut frag_p = (**vp).clone();
                frag_p.lines = vp.lines.get(l_idx..).unwrap_or(&[]).to_vec();
                out.push(CellBuiltBlock::Paragraph(Box::new(frag_p)));
            } else {
                out.push(blk.clone());
            }
        }
    }
    last_vert.map(|lv| (band_end, gap + band_h, lv))
}

pub(super) fn take_cell_blocks_within_depth(
    blocks: &[CellBuiltBlock],
    start: (usize, CellBlockCursor),
    avail_inner: f64,
    force_progress: bool,
    spacing: CellSpacingOpts,
    depth: usize,
) -> (Vec<CellBuiltBlock>, (usize, CellBlockCursor), f64) {
    let mut out = Vec::new();
    let mut b_idx = start.0;
    let mut cur = start.1;
    let mut cur_y = 0.0_f64;
    let mut prev_para: Option<&BuiltParagraphLines> = None;

    while b_idx < blocks.len() {
        match &blocks[b_idx] {
            CellBuiltBlock::Paragraph(p) if p.vertical_mode.is_vertical_flow() => {
                let l_idx = match cur {
                    CellBlockCursor::Line(l) => l,
                    CellBlockCursor::NestedTable { .. } => 0,
                };
                let rem_avail = (avail_inner - cur_y).max(0.0);
                let allow_overflow = force_progress && out.is_empty();
                let Some((band_end, used_h, last_vert)) = take_vertical_band_within(
                    blocks,
                    b_idx,
                    l_idx,
                    (rem_avail, allow_overflow, prev_para),
                    &mut out,
                ) else {
                    break;
                };
                cur_y += used_h;
                prev_para = Some(last_vert);
                b_idx = band_end;
                cur = CellBlockCursor::Line(0);
            }
            CellBuiltBlock::Paragraph(p) => {
                let mut l_idx = match cur {
                    CellBlockCursor::Line(l) => l,
                    CellBlockCursor::NestedTable { .. } => 0,
                };
                let is_first = l_idx == 0;
                let (gap, _, _) = if is_first {
                    let suppress_before = out.is_empty() && b_idx > 0;
                    cell_para_gap(
                        prev_para,
                        p,
                        suppress_before,
                        spacing.fixed_spacing,
                        spacing.allow_same_style_space,
                    )
                } else {
                    (0.0, 0.0, false)
                };
                let suppress_top =
                    !is_first || prev_para.is_some_and(|pr| border_group_matches(pr, p));
                let pad_t = para_top_border_pad_pt(p, suppress_top);
                let next_para = blocks.get(b_idx + 1).and_then(|n| match n {
                    CellBuiltBlock::Paragraph(np) if !np.vertical_mode.is_vertical_flow() => {
                        Some(np.as_ref())
                    }
                    _ => None,
                });
                let suppress_bottom_at_end = next_para_continues_border_group(p, next_para);
                let final_pad_b = para_bottom_border_pad_pt(p, suppress_bottom_at_end);
                let trailing_after = if b_idx + 1 == blocks.len() {
                    p.para_style
                        .space_after_pt
                        .clamp(0.0, MAX_PARAGRAPH_SPACING_PT)
                } else {
                    0.0
                };
                let rem = (avail_inner - cur_y - gap - pad_t).max(0.0);
                if p.lines.is_empty() {
                    let eh = p.empty_line_height_pt;
                    if cur_y + gap + pad_t + eh + final_pad_b + trailing_after > avail_inner + 0.5
                        && !(force_progress && out.is_empty())
                    {
                        break;
                    }
                    out.push(CellBuiltBlock::Paragraph(p.clone()));
                    cur_y += gap + pad_t + eh + final_pad_b + trailing_after;
                    prev_para = Some(p);
                    b_idx += 1;
                    cur = CellBlockCursor::Line(0);
                    continue;
                }
                let rem_len = p.lines.len() - l_idx;
                let mut fitting = count_fitting_lines(&p.lines[l_idx..], rem);
                if fitting == rem_len && (final_pad_b + trailing_after) > 0.0 {
                    let rem_h: f64 = p.lines[l_idx..].iter().map(|l| l.rect.height()).sum();
                    if rem_h + final_pad_b + trailing_after > rem + 0.5 {
                        fitting = fitting.saturating_sub(1);
                    }
                }
                let take = if fitting > 0 {
                    fitting
                } else if force_progress && out.is_empty() {
                    1
                } else {
                    break;
                };
                let mut frag_p = (**p).clone();
                frag_p.lines = p.lines[l_idx..l_idx + take].to_vec();
                let frag_h: f64 = frag_p.lines.iter().map(|l| l.rect.height()).sum();
                let pad_b = if l_idx + take >= p.lines.len() {
                    final_pad_b + trailing_after
                } else {
                    0.0
                };
                out.push(CellBuiltBlock::Paragraph(Box::new(frag_p)));
                cur_y += gap + pad_t + frag_h + pad_b;
                prev_para = Some(p);
                l_idx += take;
                if l_idx >= p.lines.len() {
                    b_idx += 1;
                    cur = CellBlockCursor::Line(0);
                } else {
                    cur = CellBlockCursor::Line(l_idx);
                    break;
                }
            }
            CellBuiltBlock::NestedTable(nt) => {
                let gap = prev_para.map_or(0.0, |pr| pr.para_style.space_after_pt);
                let (nt_row, nt_active) = match &cur {
                    CellBlockCursor::NestedTable {
                        row_idx,
                        active_row,
                    } => (*row_idx, active_row.as_deref()),
                    CellBlockCursor::Line(_) => (0, None),
                };
                let rem = (avail_inner - cur_y - gap).max(0.0);
                let sliced = slice_nested_table_within(
                    nt,
                    (nt_row, nt_active),
                    rem,
                    force_progress && out.is_empty(),
                    spacing,
                    depth,
                );
                if let Some(frag_tbl) = sliced.fragment {
                    out.push(CellBuiltBlock::NestedTable(Box::new(frag_tbl)));
                    cur_y += gap + sliced.used_h;
                    prev_para = None;
                }
                if let Some(next_nt_cur) = sliced.next_cursor {
                    cur = next_nt_cur;
                    break;
                }
                b_idx += 1;
                cur = CellBlockCursor::Line(0);
            }
        }
    }
    (out, (b_idx, cur), cur_y)
}

pub(super) fn row_xs_for_frag<'a>(
    col_xs: &'a [f64],
    row_col_xs: &'a [Vec<f64>],
    fr_idx: usize,
) -> &'a [f64] {
    row_col_xs.get(fr_idx).map_or(col_xs, Vec::as_slice)
}

pub(super) fn contiguous_border_run_end(
    parsed: &ParsedTable,
    frag_rows: &[RowFragBuild],
    col_xs: &[f64],
    row_col_xs: &[Vec<f64>],
    start: usize,
) -> usize {
    let run_xs = row_xs_for_frag(col_xs, row_col_xs, start);
    let mut end = start + 1;
    while end < frag_rows.len() {
        let next_row = &parsed.rows[frag_rows[end].src_row_idx];
        if next_row.cell_spacing_pt > 0.0 || row_xs_for_frag(col_xs, row_col_xs, end) != run_xs {
            break;
        }
        end += 1;
    }
    end
}

pub(super) fn emit_fragment_border_runs(
    parsed: &ParsedTable,
    table_rect: Rect,
    col_xs: &[f64],
    row_col_xs: &[Vec<f64>],
    border_slices: &[FragRowSlice],
    frag_rows: &[RowFragBuild],
) -> Vec<BorderBox> {
    let mut borders = Vec::new();
    let has_perim = parsed.cell_spacing_pt > 0.0;
    if has_perim {
        emit_table_perimeter_borders(&mut borders, parsed, table_rect);
    }
    let mut idx = 0usize;
    while idx < frag_rows.len() {
        if parsed.rows[frag_rows[idx].src_row_idx].cell_spacing_pt > 0.0 {
            idx += 1;
            continue;
        }
        let end = contiguous_border_run_end(parsed, frag_rows, col_xs, row_col_xs, idx);
        let run_xs = row_xs_for_frag(col_xs, row_col_xs, idx);
        borders.extend(emit_fragment_borders(
            parsed,
            run_xs,
            &border_slices[idx..end],
            BorderRunEdges {
                top_interior: idx > 0 || has_perim,
                bottom_interior: end < frag_rows.len() || has_perim,
                outer_sides_interior: has_perim,
            },
        ));
        idx = end;
    }
    borders
}

pub(super) fn compute_separated_cell_rect(
    x_span: (f64, f64),
    y_span: (f64, f64),
    spacing: (f64, f64, f64),
) -> Rect {
    let (raw_cx0, raw_cx1) = x_span;
    let (row_y0, span_y1) = y_span;
    let (sp_x, sp_top, sp_bot) = spacing;
    let cx0 = (raw_cx0 + sp_x).min(raw_cx1 - 0.5);
    let cx1 = (raw_cx1 - sp_x).max(cx0 + 1.0);
    let cy0 = (row_y0 + sp_top).min(span_y1 - 0.5);
    let cy1 = (span_y1 - sp_bot).max(cy0 + 1.0);
    Rect::new(cx0, cy0, cx1, cy1)
}
