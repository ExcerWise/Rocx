use super::{
    BTreeMap, BlockBox, MIN_TABLE_COL_WIDTH_PT, NodeId, NodeKind, OoxmlElement, OoxmlNode,
    OoxmlPart, TABLE_HOVER_MARGIN_PX, TABLE_INSERTER_SIZE_PX, TableBox, TableColumnBorderHandle,
    TableDividerSegment, TableHandleKind, TableInserterPill, TableOverlayHandles,
    TableRowBorderHandle, XmlTableMeta, find_element_in_part, project_final_paragraph_text,
};

pub(super) fn extract_xml_table_meta(table: &TableBox, part: Option<&OoxmlPart>) -> XmlTableMeta {
    if let Some(p) = part
        && let Some(tbl_elem) = find_element_in_part(p, table.node_id)
    {
        return extract_meta_from_xml_elem(tbl_elem);
    }
    extract_meta_from_layout_box(table)
}

pub(super) fn extract_meta_from_xml_elem(tbl_elem: &OoxmlElement) -> XmlTableMeta {
    let mut meta = XmlTableMeta::default();
    if let Some(grid) = tbl_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tblGrid"))
    {
        for gc in grid
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("gridCol"))
        {
            if let Some(tw) = gc.wml_attr("w").and_then(|s| s.trim().parse::<i32>().ok()) {
                meta.grid_twips.push(tw.max(1));
            }
        }
    }

    let mut row_idx = 0usize;
    let mut last_para_elem: Option<&OoxmlElement> = None;
    for child in &tbl_elem.children {
        let Some(tr) = child.as_element().filter(|e| e.is_wml("tr")) else {
            continue;
        };
        meta.row_indices.insert(tr.id, row_idx);
        let mut row_paras = Vec::new();
        for tc in tr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("tc"))
        {
            meta.cell_ids.push(tc.id);
            collect_direct_and_nested_paras(tc, &mut row_paras, &mut last_para_elem);
        }
        if let Some(&first_rp) = row_paras.first() {
            meta.row_anchor_paras.insert(row_idx, first_rp);
            if meta.first_para_id.is_none() {
                meta.first_para_id = Some(first_rp);
            }
        }
        if let Some(&last_rp) = row_paras.last() {
            meta.last_para_id = Some(last_rp);
        }
        row_idx += 1;
    }
    if let Some(lp) = last_para_elem {
        let txt = project_final_paragraph_text(lp);
        meta.last_para_utf16_len = u32::try_from(txt.encode_utf16().count()).unwrap_or(u32::MAX);
    }
    meta
}

pub(super) fn collect_direct_and_nested_paras<'a>(
    elem: &'a OoxmlElement,
    out: &mut Vec<NodeId>,
    last_elem: &mut Option<&'a OoxmlElement>,
) {
    if elem.kind == NodeKind::Paragraph {
        out.push(elem.id);
        *last_elem = Some(elem);
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_direct_and_nested_paras(ce, out, last_elem);
        }
    }
}

pub(super) fn extract_meta_from_layout_box(table: &TableBox) -> XmlTableMeta {
    let mut meta = XmlTableMeta::default();
    for (r_idx, row) in table.rows.iter().enumerate() {
        meta.row_indices.insert(row.node_id, r_idx);
        for cell in row.cells.iter() {
            meta.cell_ids.push(cell.node_id);
            for blk in cell.blocks.iter() {
                if let BlockBox::Paragraph(p) = blk {
                    meta.row_anchor_paras.entry(r_idx).or_insert(p.paragraph_id);
                    if meta.first_para_id.is_none() {
                        meta.first_para_id = Some(p.paragraph_id);
                    }
                    meta.last_para_id = Some(p.paragraph_id);
                    meta.last_para_utf16_len = p.utf16_len;
                }
            }
        }
    }
    meta
}

pub(super) fn resolve_table_column_widths(
    table: &TableBox,
    xml_grid: &[i32],
) -> (Vec<f64>, Vec<i32>) {
    let cell_max_cols = table
        .rows
        .iter()
        .flat_map(|r| r.cells.iter())
        .map(|c| c.col_index + c.grid_span)
        .max()
        .unwrap_or(0);
    let num_cols = cell_max_cols.max(xml_grid.len());
    if num_cols == 0 {
        return (Vec::new(), Vec::new());
    }

    let mut widths: Vec<Option<f64>> = vec![None; num_cols];
    for row in table.rows.iter() {
        for cell in row.cells.iter() {
            if cell.grid_span == 1 && cell.col_index < num_cols && widths[cell.col_index].is_none()
            {
                let w = cell.rect.width();
                if w.is_finite() && w > 0.0 {
                    widths[cell.col_index] = Some(w);
                }
            }
        }
    }
    for (i, slot) in widths.iter_mut().enumerate() {
        if slot.is_none()
            && let Some(&tw) = xml_grid.get(i)
        {
            *slot = Some((f64::from(tw) / 20.0).max(1.0));
        }
    }
    let resolved_sum: f64 = widths.iter().flatten().sum();
    let missing_count = widths.iter().filter(|w| w.is_none()).count();
    let fallback_w = if missing_count > 0 {
        ((table.rect.width() - resolved_sum).max(MIN_TABLE_COL_WIDTH_PT * missing_count as f64))
            / missing_count as f64
    } else {
        MIN_TABLE_COL_WIDTH_PT
    };

    let widths_pt: Vec<f64> = widths
        .into_iter()
        .map(|opt| opt.unwrap_or(fallback_w).max(1.0))
        .collect();
    let widths_twips: Vec<i32> = widths_pt
        .iter()
        .enumerate()
        .map(|(i, &w)| {
            xml_grid.get(i).copied().unwrap_or_else(|| {
                #[allow(clippy::cast_possible_truncation)]
                let tw = (w * 20.0).round() as i32;
                tw.max(1)
            })
        })
        .collect();
    (widths_pt, widths_twips)
}

pub(super) fn build_col_x_edges(left_pt: f64, col_widths_pt: &[f64]) -> Vec<f64> {
    let mut xs = Vec::with_capacity(col_widths_pt.len() + 1);
    let mut cur = left_pt;
    xs.push(cur);
    for &w in col_widths_pt {
        cur += w;
        xs.push(cur);
    }
    xs
}

pub(super) fn build_column_borders(
    table: &TableBox,
    col_xs: &[f64],
) -> Vec<TableColumnBorderHandle> {
    if col_xs.len() < 2 {
        return Vec::new();
    }
    let num_cols = col_xs.len() - 1;
    let mut by_col: Vec<Vec<(f64, f64)>> = vec![Vec::new(); num_cols];
    for row in table.rows.iter() {
        for cell in row.cells.iter() {
            let right_col = cell.col_index + cell.grid_span;
            if right_col >= 1 && right_col <= num_cols {
                by_col[right_col - 1].push((cell.rect.y0, cell.rect.y1));
            }
        }
    }

    let mut out = Vec::new();
    for (col_index, raw_segs) in by_col.into_iter().enumerate() {
        let segments_y_pt = merge_divider_segments(raw_segs);
        if !segments_y_pt.is_empty() {
            out.push(TableColumnBorderHandle {
                col_index,
                x_pt: col_xs[col_index + 1],
                segments_y_pt,
            });
        }
    }
    out
}

pub(super) fn build_row_borders(
    table: &TableBox,
    xml_row_indices: &BTreeMap<NodeId, usize>,
) -> Vec<TableRowBorderHandle> {
    let mut out = Vec::with_capacity(table.rows.len());
    for (vis_idx, row) in table.rows.iter().enumerate() {
        let mut raw_segs = Vec::new();
        for scan_row in table.rows.iter() {
            for cell in scan_row.cells.iter() {
                if (cell.rect.y1 - row.rect.y1).abs() <= 0.5 {
                    raw_segs.push((cell.rect.x0, cell.rect.x1));
                }
            }
        }
        let mut segments_x_pt = merge_divider_segments(raw_segs);
        if segments_x_pt.is_empty() {
            segments_x_pt.push(TableDividerSegment {
                start_pt: row.rect.x0,
                end_pt: row.rect.x1,
            });
        }
        out.push(TableRowBorderHandle {
            row_id: row.node_id,
            row_index: xml_row_indices
                .get(&row.node_id)
                .copied()
                .unwrap_or(vis_idx),
            top_pt: row.rect.y0,
            bottom_pt: row.rect.y1,
            segments_x_pt,
            is_repeated_header: row.is_repeated_header,
        });
    }
    out
}

pub(super) fn merge_divider_segments(mut raw: Vec<(f64, f64)>) -> Vec<TableDividerSegment> {
    if raw.is_empty() {
        return Vec::new();
    }
    raw.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
    let mut merged: Vec<TableDividerSegment> = Vec::new();
    for (s, e) in raw {
        if !s.is_finite() || !e.is_finite() || e <= s {
            continue;
        }
        if let Some(last) = merged.last_mut()
            && s <= last.end_pt + 0.5
        {
            last.end_pt = last.end_pt.max(e);
        } else {
            merged.push(TableDividerSegment {
                start_pt: s,
                end_pt: e,
            });
        }
    }
    merged
}

pub(super) fn build_row_inserters(
    table: &TableBox,
    row_borders: &[TableRowBorderHandle],
    vis_band: (f64, f64),
    zoom: f64,
) -> Vec<TableInserterPill> {
    let Some(first) = row_borders.first() else {
        return Vec::new();
    };
    let r_pt = (TABLE_INSERTER_SIZE_PX * 0.5) / zoom;
    let cx = table.rect.x0 - 10.0 / zoom;
    let min_cy = vis_band.0 + r_pt;
    let max_cy = (vis_band.1 - r_pt).max(min_cy);
    let mut pills = Vec::with_capacity(row_borders.len() + 1);

    let push_pill = |pills: &mut Vec<TableInserterPill>, idx: usize, boundary_y: f64| {
        let cy = boundary_y.clamp(min_cy, max_cy);
        pills.push(TableInserterPill {
            index: idx,
            center_pt: (cx, cy),
            rect_pt: kurbo::Rect::new(cx - r_pt, cy - r_pt, cx + r_pt, cy + r_pt),
            guide_span_pt: (table.rect.x0, table.rect.x1),
            boundary_pt: boundary_y,
        });
    };

    push_pill(&mut pills, first.row_index, first.top_pt);
    for (i, rb) in row_borders.iter().enumerate() {
        let next_idx = row_borders
            .get(i + 1)
            .map_or(rb.row_index + 1, |next| next.row_index);
        push_pill(&mut pills, next_idx, rb.bottom_pt);
    }
    pills
}

pub(super) fn build_col_inserters(
    table: &TableBox,
    col_xs: &[f64],
    vis_band: (f64, f64),
    zoom: f64,
) -> Vec<TableInserterPill> {
    let r_pt = (TABLE_INSERTER_SIZE_PX * 0.5) / zoom;
    let min_cy = vis_band.0 + r_pt;
    let max_cy = (vis_band.1 - r_pt).max(min_cy);
    let cy = (table.rect.y0 - 10.0 / zoom).clamp(min_cy, max_cy);

    col_xs
        .iter()
        .enumerate()
        .map(|(col_index, &cx)| TableInserterPill {
            index: col_index,
            center_pt: (cx, cy),
            rect_pt: kurbo::Rect::new(cx - r_pt, cy - r_pt, cx + r_pt, cy + r_pt),
            guide_span_pt: (table.rect.y0, table.rect.y1),
            boundary_pt: cx,
        })
        .collect()
}

pub(super) fn hit_test_single_table(
    tbl: &TableOverlayHandles,
    page_pt: (f64, f64),
    tol_pt: f64,
    pill_r_pt: f64,
    zoom: f64,
) -> Option<TableHandleKind> {
    if point_in_rect(page_pt, tbl.select_all_rect_pt) {
        return Some(TableHandleKind::SelectAll {
            table_id: tbl.table_id,
        });
    }
    if let Some(pill_hit) = hit_test_pills_exact(tbl, page_pt, pill_r_pt) {
        return Some(pill_hit);
    }

    let strict_interior = page_pt.0 > tbl.table_rect.x0 + 2.0 / zoom
        && page_pt.0 < tbl.table_rect.x1 - 2.0 / zoom
        && page_pt.1 > tbl.table_rect.y0 + 2.0 / zoom
        && page_pt.1 < tbl.table_rect.y1 - 2.0 / zoom;
    if !strict_interior {
        if point_in_inflated_rect(page_pt, tbl.select_all_rect_pt, tol_pt) {
            return Some(TableHandleKind::SelectAll {
                table_id: tbl.table_id,
            });
        }
        if let Some(pill_hit) = hit_test_pills_exact(tbl, page_pt, pill_r_pt + tol_pt) {
            return Some(pill_hit);
        }
    }

    hit_test_table_borders(tbl, page_pt, tol_pt)
}

pub(super) fn hit_test_pills_exact(
    tbl: &TableOverlayHandles,
    page_pt: (f64, f64),
    radius_pt: f64,
) -> Option<TableHandleKind> {
    let mut best: Option<(TableHandleKind, f64)> = None;
    for pill in &tbl.row_inserters {
        let dist = (page_pt.0 - pill.center_pt.0).hypot(page_pt.1 - pill.center_pt.1);
        if dist <= radius_pt && best.is_none_or(|(_, d)| dist < d) {
            best = Some((
                TableHandleKind::InsertRow {
                    table_id: tbl.table_id,
                    row_index: pill.index,
                },
                dist,
            ));
        }
    }
    for pill in &tbl.col_inserters {
        let dist = (page_pt.0 - pill.center_pt.0).hypot(page_pt.1 - pill.center_pt.1);
        if dist <= radius_pt && best.is_none_or(|(_, d)| dist < d) {
            best = Some((
                TableHandleKind::InsertColumn {
                    table_id: tbl.table_id,
                    col_index: pill.index,
                },
                dist,
            ));
        }
    }
    best.map(|(k, _)| k)
}

pub(super) fn hit_test_table_borders(
    tbl: &TableOverlayHandles,
    page_pt: (f64, f64),
    tol_pt: f64,
) -> Option<TableHandleKind> {
    let mut best_col: Option<(usize, f64)> = None;
    for b in &tbl.col_borders {
        let dx = (page_pt.0 - b.x_pt).abs();
        if dx <= tol_pt
            && b.segments_y_pt
                .iter()
                .any(|s| page_pt.1 >= s.start_pt - tol_pt && page_pt.1 <= s.end_pt + tol_pt)
            && best_col.is_none_or(|(_, d)| dx < d)
        {
            best_col = Some((b.col_index, dx));
        }
    }

    let mut best_row: Option<(&TableRowBorderHandle, f64)> = None;
    for r in &tbl.row_borders {
        let dy = (page_pt.1 - r.bottom_pt).abs();
        if dy <= tol_pt
            && r.segments_x_pt
                .iter()
                .any(|s| page_pt.0 >= s.start_pt - tol_pt && page_pt.0 <= s.end_pt + tol_pt)
            && best_row.is_none_or(|(_, d)| dy < d)
        {
            best_row = Some((r, dy));
        }
    }

    match (best_col, best_row) {
        (Some((col_index, dx)), Some((row, dy))) => {
            if dx <= dy {
                Some(TableHandleKind::ColumnBorder {
                    table_id: tbl.table_id,
                    col_index,
                })
            } else {
                Some(TableHandleKind::RowBorder {
                    table_id: tbl.table_id,
                    row_id: row.row_id,
                    row_index: row.row_index,
                })
            }
        }
        (Some((col_index, _)), None) => Some(TableHandleKind::ColumnBorder {
            table_id: tbl.table_id,
            col_index,
        }),
        (None, Some((row, _))) => Some(TableHandleKind::RowBorder {
            table_id: tbl.table_id,
            row_id: row.row_id,
            row_index: row.row_index,
        }),
        (None, None) => None,
    }
}

pub(super) fn nearest_edge_inserter(
    tbl: &TableOverlayHandles,
    page_pt: (f64, f64),
    zoom: f64,
) -> Option<TableHandleKind> {
    let edge_tol = 18.0 / zoom;
    let near_left = (page_pt.0 - tbl.table_rect.x0).abs() <= TABLE_HOVER_MARGIN_PX / zoom;
    let near_top = (page_pt.1 - tbl.table_rect.y0).abs() <= TABLE_HOVER_MARGIN_PX / zoom;

    let row_cand = near_left
        .then(|| {
            tbl.row_inserters
                .iter()
                .filter(|p| (page_pt.1 - p.boundary_pt).abs() <= edge_tol)
                .min_by(|a, b| {
                    (page_pt.1 - a.boundary_pt)
                        .abs()
                        .total_cmp(&(page_pt.1 - b.boundary_pt).abs())
                })
                .map(|p| {
                    (
                        TableHandleKind::InsertRow {
                            table_id: tbl.table_id,
                            row_index: p.index,
                        },
                        (page_pt.0 - p.center_pt.0).hypot(page_pt.1 - p.center_pt.1),
                    )
                })
        })
        .flatten();
    let col_cand = near_top
        .then(|| {
            tbl.col_inserters
                .iter()
                .filter(|p| (page_pt.0 - p.boundary_pt).abs() <= edge_tol)
                .min_by(|a, b| {
                    (page_pt.0 - a.boundary_pt)
                        .abs()
                        .total_cmp(&(page_pt.0 - b.boundary_pt).abs())
                })
                .map(|p| {
                    (
                        TableHandleKind::InsertColumn {
                            table_id: tbl.table_id,
                            col_index: p.index,
                        },
                        (page_pt.0 - p.center_pt.0).hypot(page_pt.1 - p.center_pt.1),
                    )
                })
        })
        .flatten();

    match (row_cand, col_cand) {
        (Some((rk, rd)), Some((ck, cd))) => {
            if rd <= cd {
                Some(rk)
            } else {
                Some(ck)
            }
        }
        (Some((rk, _)), None) => Some(rk),
        (None, Some((ck, _))) => Some(ck),
        (None, None) => None,
    }
}

pub(super) fn point_in_rect(pt: (f64, f64), rect: kurbo::Rect) -> bool {
    pt.0 >= rect.x0 && pt.0 <= rect.x1 && pt.1 >= rect.y0 && pt.1 <= rect.y1
}

pub(super) fn point_in_inflated_rect(pt: (f64, f64), rect: kurbo::Rect, pad: f64) -> bool {
    pt.0 >= rect.x0 - pad && pt.0 <= rect.x1 + pad && pt.1 >= rect.y0 - pad && pt.1 <= rect.y1 + pad
}

pub(super) fn rects_overlap_with_margin(a: kurbo::Rect, b: kurbo::Rect, margin: f64) -> bool {
    a.x0 - margin <= b.x1 && a.x1 + margin >= b.x0 && a.y0 - margin <= b.y1 && a.y1 + margin >= b.y0
}
