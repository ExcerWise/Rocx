use super::{
    Arc, MAX_PARAGRAPH_SPACING_PT, MIN_COLUMN_PT, MarkupViewMode, NodeKind, OoxmlElement,
    OoxmlNode, ParsedCell, ParsedRow, ParsedTable, RowHeightSpec, TableAlign, TblWidth, Twips,
    VMergeKind, attr_twips_f64, effective_tbl_grid_for_mode, find_wml_child, on_off_str,
    parse_twips_measure, wml_attr,
};

pub(in super::super) fn resolve_vmerge_groups(
    rows: &mut [ParsedRow],
    col_count: usize,
) -> Vec<Vec<Option<(usize, usize)>>> {
    let mut slot_map: Vec<Vec<Option<(usize, usize)>>> = vec![vec![None; col_count]; rows.len()];

    for r in 0..rows.len() {
        for ci in 0..rows[r].cells.len() {
            let col_start = rows[r].cells[ci].col_start;
            let grid_span = rows[r].cells[ci].grid_span;
            let vm = rows[r].cells[ci].vmerge_kind;

            let mut merged_anchor: Option<(usize, usize)> = None;
            if vm == Some(VMergeKind::Continue)
                && r > 0
                && let Some((ar, ac)) = slot_map[r - 1].get(col_start).copied().flatten()
            {
                let anchor = &rows[ar].cells[ac];
                if anchor.col_start == col_start && anchor.grid_span == grid_span {
                    merged_anchor = Some((ar, ac));
                }
            }

            if let Some((ar, ac)) = merged_anchor {
                rows[r].cells[ci].is_vmerge_continue = true;
                rows[r].cells[ci].vmerge_anchor = Some((ar, ac));
                rows[ar].cells[ac].vmerge_end_row = r;
                rows[ar].cells[ac].row_span = r - ar + 1;
                for slot in slot_map[r].iter_mut().skip(col_start).take(grid_span) {
                    *slot = Some((ar, ac));
                }
            } else {
                for slot in slot_map[r].iter_mut().skip(col_start).take(grid_span) {
                    *slot = Some((r, ci));
                }
            }
        }
    }

    slot_map
}

pub(super) fn resolve_all_cell_borders(
    rows: &mut [ParsedRow],
    slot_map: &[Vec<Option<(usize, usize)>>],
    col_count: usize,
    style_chain: &[(
        &rocx_store::StyleDefinition,
        &crate::cascade::StyleTableMargins,
    )],
    theme: &crate::theme::ThemeCatalog,
) {
    let row_count = rows.len();
    for r_idx in 0..row_count {
        let cell_count = rows[r_idx].cells.len();
        for c_idx in 0..cell_count {
            let tc_pr = rows[r_idx].cells[c_idx].tc_pr.clone();
            let regions = rows[r_idx].cells[c_idx].regions.clone();
            let col_start = rows[r_idx].cells[c_idx].col_start;
            let grid_span = rows[r_idx].cells[c_idx].grid_span;
            let vmerge_end_row = rows[r_idx].cells[c_idx].vmerge_end_row;
            let mut bounds_by_reg = Vec::with_capacity(regions.len());
            for &reg in &regions {
                let bounds = compute_region_bounds(
                    rows,
                    slot_map,
                    col_count,
                    (r_idx, vmerge_end_row, col_start, grid_span),
                    reg,
                );
                bounds_by_reg.push((reg, bounds));
            }
            let resolved = super::super::cell_style::resolve_cell_border_box(
                tc_pr.as_deref(),
                &bounds_by_reg,
                style_chain,
                theme,
            );
            rows[r_idx].cells[c_idx].borders = resolved;
        }
    }
}

pub(super) fn compute_region_bounds(
    rows: &[ParsedRow],
    slot_map: &[Vec<Option<(usize, usize)>>],
    col_count: usize,
    span: (usize, usize, usize, usize),
    reg: rocx_store::TableStyleRegion,
) -> super::super::cell_style::RegionBoundaryFlags {
    let (r_idx, end_r, col_start, grid_span) = span;
    let col_end = col_start + grid_span;
    let top_outer = r_idx == 0
        || !(col_start..col_end).all(|c| slot_has_region(rows, slot_map, r_idx - 1, c, reg));
    let bottom_outer = end_r + 1 >= rows.len()
        || !(col_start..col_end).all(|c| slot_has_region(rows, slot_map, end_r + 1, c, reg));
    let left_outer = col_start == 0
        || !(r_idx..=end_r).all(|r| slot_has_region(rows, slot_map, r, col_start - 1, reg));
    let right_outer = col_end >= col_count
        || !(r_idx..=end_r).all(|r| slot_has_region(rows, slot_map, r, col_end, reg));
    super::super::cell_style::RegionBoundaryFlags {
        top_outer,
        bottom_outer,
        left_outer,
        right_outer,
    }
}

pub(super) fn slot_has_region(
    rows: &[ParsedRow],
    slot_map: &[Vec<Option<(usize, usize)>>],
    r: usize,
    c: usize,
    reg: rocx_store::TableStyleRegion,
) -> bool {
    let Some((ar, ac)) = slot_map
        .get(r)
        .and_then(|row| row.get(c))
        .copied()
        .flatten()
    else {
        return false;
    };
    rows[ar].cells[ac].regions.contains(&reg)
}

pub(super) fn propagate_vmerge_bottom_borders(rows: &mut [ParsedRow]) {
    // Propagate explicit bottom border from final vMerge continue cell onto anchor's bottom.
    for r in 0..rows.len() {
        for ci in 0..rows[r].cells.len() {
            if rows[r].cells[ci].is_vmerge_continue {
                continue;
            }
            let end_r = rows[r].cells[ci].vmerge_end_row;
            if end_r > r {
                let col_start = rows[r].cells[ci].col_start;
                let tail_bottom = rows[end_r]
                    .cells
                    .iter()
                    .find(|c| c.col_start == col_start && c.vmerge_anchor == Some((r, ci)))
                    .map(|c| c.borders.bottom.clone());
                if let Some(bot) = tail_bottom
                    && let Some(tail_owner) = bot.owner()
                    && rows[r].cells[ci]
                        .borders
                        .bottom
                        .owner()
                        .is_none_or(|ao| tail_owner >= ao)
                {
                    rows[r].cells[ci].borders.bottom = bot;
                }
            }
        }
    }
}

pub(in super::super) fn solve_column_widths(
    parsed: &ParsedTable,
    cell_min_max: &[Vec<(f64, f64)>],
    container_width: f64,
    compat: &crate::compat::CompatibilityProfile,
) -> (Vec<f64>, f64) {
    let col_count = parsed.col_count.max(1);
    let avail_after_indent = match parsed.align {
        TableAlign::Left => {
            (container_width - parsed.indent_pt.max(0.0)).max(MIN_COLUMN_PT * col_count as f64)
        }
        TableAlign::Center | TableAlign::Right => container_width,
    };
    let target_w = match parsed.tbl_w {
        TblWidth::Dxa(pt) if pt > 0.0 => Some(pt),
        TblWidth::Pct(frac) if frac > 0.0 => Some(container_width * frac),
        _ => None,
    };

    let mut base_widths = Vec::with_capacity(col_count);
    for c in 0..col_count {
        let gw = parsed.grid_cols_pt.get(c).copied().unwrap_or(0.0);
        base_widths.push(gw);
    }

    let autofit_first_fixed =
        compat.applies(crate::compat::CompatibilityRule::AutofitToFirstFixedWidthCell);
    let do_not_autofit_constrained =
        compat.applies(crate::compat::CompatibilityRule::DoNotAutofitConstrainedTables);
    let pref_cols = collect_preferred_column_widths(
        parsed,
        target_w.unwrap_or(container_width),
        &base_widths,
        autofit_first_fixed,
    );

    let widths = if parsed.is_fixed_layout {
        solve_fixed_widths(&base_widths, &pref_cols, target_w, avail_after_indent)
    } else {
        solve_autofit_widths(
            parsed,
            cell_min_max,
            &base_widths,
            &pref_cols,
            target_w,
            avail_after_indent,
            (autofit_first_fixed, do_not_autofit_constrained),
        )
    };

    let total_w: f64 = widths.iter().sum();
    let x0_offset = match (parsed.bidi_visual, parsed.align) {
        (false, TableAlign::Left) => parsed.indent_pt,
        (true, TableAlign::Left) => container_width - total_w - parsed.indent_pt,
        (_, TableAlign::Center) => (container_width - total_w) * 0.5,
        (false, TableAlign::Right) => container_width - total_w,
        (true, TableAlign::Right) => 0.0,
    };
    (widths, x0_offset)
}

pub(in super::super) fn resolve_width_against(w: TblWidth, basis_w: f64) -> Option<f64> {
    match w {
        TblWidth::Dxa(pt) if pt > 0.0 => Some(pt),
        TblWidth::Pct(frac) if frac > 0.0 => Some(basis_w * frac),
        _ => None,
    }
}

pub(super) fn cell_preferred_width_pt(cell: &ParsedCell, basis_w: f64) -> Option<f64> {
    resolve_width_against(cell.preferred_w, basis_w)
}

pub(super) fn deduce_single_unknown_spans(
    spanned: &[(usize, usize, f64)],
    prefs: &mut [Option<f64>],
) {
    for _ in 0..prefs.len() {
        let mut round_updates: Vec<Option<f64>> = vec![None; prefs.len()];
        for &(start, end, span_w) in spanned {
            let mut unknown_col = None;
            let mut unknown_count = 0usize;
            let mut known_sum = 0.0;
            for (c, pref) in prefs.iter().enumerate().take(end).skip(start) {
                match pref {
                    Some(v) => known_sum += *v,
                    None => {
                        unknown_col = Some(c);
                        unknown_count += 1;
                    }
                }
            }
            if unknown_count == 1
                && let Some(u) = unknown_col
                && span_w > known_sum + 0.5
            {
                let rem = (span_w - known_sum).max(MIN_COLUMN_PT);
                let cur: f64 = round_updates[u].unwrap_or(0.0);
                round_updates[u] = Some(cur.max(rem));
            }
        }
        let mut changed = false;
        for (c, upd) in round_updates.into_iter().enumerate() {
            if let Some(v) = upd {
                prefs[c] = Some(v);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
}

pub(super) fn resolve_spanned_preferred_widths(
    parsed: &ParsedTable,
    basis_w: f64,
    grid_cols: &[f64],
    prefs: &mut [Option<f64>],
) {
    let mut spanned: Vec<(usize, usize, f64)> = Vec::new();
    for row in &parsed.rows {
        if row.grid_before > 0
            && let Some(wb) = resolve_width_against(row.w_before, basis_w)
        {
            let end = row.grid_before.min(prefs.len());
            if end > 0 {
                spanned.push((0, end, wb));
            }
        }
        if row.grid_after > 0
            && let Some(wa) = resolve_width_against(row.w_after, basis_w)
        {
            let start = prefs.len().saturating_sub(row.grid_after);
            if start < prefs.len() {
                spanned.push((start, prefs.len(), wa));
            }
        }
        for cell in &row.cells {
            if cell.is_vmerge_continue || cell.grid_span <= 1 {
                continue;
            }
            let end = (cell.col_start + cell.grid_span).min(prefs.len());
            if end > cell.col_start + 1
                && let Some(span_w) = cell_preferred_width_pt(cell, basis_w)
            {
                spanned.push((cell.col_start, end, span_w));
            }
        }
    }
    if spanned.is_empty() {
        return;
    }
    spanned.sort_by_key(|&(s, e, _)| (e - s, s));
    deduce_single_unknown_spans(&spanned, prefs);
    if !prefs.iter().any(Option::is_none) {
        return;
    }
    for &(start, end, span_w) in &spanned {
        let unknowns: Vec<usize> = (start..end).filter(|&c| prefs[c].is_none()).collect();
        if unknowns.is_empty() {
            continue;
        }
        let known_sum: f64 = (start..end).filter_map(|c| prefs[c]).sum();
        let rem = span_w - known_sum;
        if rem <= 0.5 {
            continue;
        }
        let grid_sum: f64 = unknowns
            .iter()
            .map(|&c| grid_cols.get(c).copied().unwrap_or(0.0).max(0.0))
            .sum();
        for &u in &unknowns {
            let share = if grid_sum > 0.001 {
                rem * (grid_cols.get(u).copied().unwrap_or(0.0).max(0.0) / grid_sum)
            } else {
                rem / unknowns.len() as f64
            };
            prefs[u] = Some(share.max(MIN_COLUMN_PT));
        }
    }
}

pub(super) fn collect_preferred_column_widths(
    parsed: &ParsedTable,
    basis_w: f64,
    grid_cols: &[f64],
    autofit_first_fixed: bool,
) -> Vec<Option<f64>> {
    let mut prefs = vec![None; parsed.col_count];
    for row in &parsed.rows {
        for cell in &row.cells {
            if cell.is_vmerge_continue || cell.grid_span != 1 {
                continue;
            }
            if let Some(val) = cell_preferred_width_pt(cell, basis_w) {
                if autofit_first_fixed && matches!(cell.preferred_w, TblWidth::Dxa(_)) {
                    if prefs[cell.col_start].is_none() {
                        prefs[cell.col_start] = Some(val);
                    }
                } else {
                    let cur: f64 = prefs[cell.col_start].unwrap_or(0.0);
                    prefs[cell.col_start] = Some(cur.max(val));
                }
            }
        }
    }
    if prefs.iter().any(Option::is_none) {
        resolve_spanned_preferred_widths(parsed, basis_w, grid_cols, &mut prefs);
    }
    prefs
}

pub(super) fn solve_fixed_widths(
    grid_cols: &[f64],
    pref_cols: &[Option<f64>],
    target_w: Option<f64>,
    fallback_total: f64,
) -> Vec<f64> {
    let n = grid_cols.len().max(1);
    let mut widths = Vec::with_capacity(n);
    let fallback_col = (target_w.unwrap_or(fallback_total) / n as f64).max(MIN_COLUMN_PT);
    for c in 0..n {
        let w = if grid_cols[c] > 0.0 {
            grid_cols[c]
        } else {
            pref_cols[c].unwrap_or(fallback_col)
        };
        widths.push(w.max(MIN_COLUMN_PT));
    }
    if let Some(tw) = target_w {
        let sum: f64 = widths.iter().sum();
        let grid_missing = grid_cols.iter().any(|&w| w <= 0.0);
        if sum > 0.0 && (grid_missing || (sum - tw).abs() > 0.5) {
            let scale = tw / sum;
            for w in &mut widths {
                *w = (*w * scale).max(MIN_COLUMN_PT);
            }
        }
    }
    widths
}

pub(super) fn solve_autofit_widths(
    parsed: &ParsedTable,
    cell_min_max: &[Vec<(f64, f64)>],
    grid_cols: &[f64],
    pref_cols: &[Option<f64>],
    target_w: Option<f64>,
    avail_w: f64,
    compat_flags: (bool, bool),
) -> Vec<f64> {
    let (autofit_first_fixed, do_not_autofit_constrained) = compat_flags;
    let n = parsed.col_count.max(1);
    let mut mins = vec![MIN_COLUMN_PT; n];
    let mut maxs = vec![MIN_COLUMN_PT; n];
    let mut spans: Vec<(usize, usize, f64, f64)> = Vec::new();

    for (r_idx, row) in parsed.rows.iter().enumerate() {
        for (c_idx, cell) in row.cells.iter().enumerate() {
            if cell.is_vmerge_continue {
                continue;
            }
            let (c_min, c_max) = cell_min_max
                .get(r_idx)
                .and_then(|rv| rv.get(c_idx))
                .copied()
                .unwrap_or((MIN_COLUMN_PT, MIN_COLUMN_PT));
            if cell.grid_span == 1 {
                mins[cell.col_start] = mins[cell.col_start].max(c_min);
                maxs[cell.col_start] = maxs[cell.col_start].max(c_max);
            } else {
                spans.push((cell.col_start, cell.grid_span, c_min, c_max));
            }
        }
    }

    for (start, span, s_min, s_max) in spans {
        let end = (start + span).min(n);
        distribute_span_deficit(
            &mut mins[start..end],
            &pref_cols[start..end],
            &grid_cols[start..end],
            s_min,
        );
        distribute_span_deficit(
            &mut maxs[start..end],
            &pref_cols[start..end],
            &grid_cols[start..end],
            s_max,
        );
    }

    let mut desired = Vec::with_capacity(n);
    let mut sized_by_content = Vec::with_capacity(n);
    for c in 0..n {
        maxs[c] = maxs[c].max(mins[c]);
        if let Some(pw) = pref_cols[c] {
            if do_not_autofit_constrained {
                mins[c] = mins[c].max(pw);
            }
            desired.push(pw.max(mins[c]));
            sized_by_content.push(autofit_first_fixed);
        } else {
            let fallback_grid = if target_w.is_none() && maxs[c] <= MIN_COLUMN_PT + 1.0 {
                grid_cols[c].max(mins[c])
            } else {
                maxs[c]
            };
            desired.push(fallback_grid.max(mins[c]));
            sized_by_content.push(true);
        }
    }

    let sum_min: f64 = mins.iter().sum();
    let sum_des: f64 = desired.iter().sum();
    let grid_sum: f64 = grid_cols.iter().copied().filter(|&w| w > 0.0).sum();
    let max_min_cap = avail_w.max(grid_sum).max(target_w.unwrap_or(0.0));
    let capped_min = if do_not_autofit_constrained {
        sum_min
    } else {
        sum_min.min(max_min_cap)
    };
    let effective_target = match target_w {
        Some(tw) => tw.max(capped_min),
        None => sum_des.min(avail_w).max(capped_min),
    };

    if sum_des <= effective_target + 0.01 {
        if target_w.is_some() {
            let extra = effective_target - sum_des;
            expand_widths(&mut desired, &sized_by_content, extra);
        }
        return desired;
    }

    // Need to compress desired widths toward mins to reach effective_target.
    if sum_min >= effective_target {
        if !do_not_autofit_constrained
            && sum_min > max_min_cap
            && max_min_cap > n as f64 * MIN_COLUMN_PT
        {
            let scale = max_min_cap / sum_min;
            return mins
                .iter()
                .map(|m| (m * scale).max(MIN_COLUMN_PT))
                .collect();
        }
        return mins;
    }

    let need = sum_des - effective_target;
    let total_slack: f64 = desired
        .iter()
        .zip(mins.iter())
        .map(|(d, m)| (d - m).max(0.0))
        .sum();
    if total_slack > 0.001 {
        let ratio = (need / total_slack).min(1.0);
        for c in 0..n {
            let slack = (desired[c] - mins[c]).max(0.0);
            desired[c] -= slack * ratio;
        }
    }
    desired
}

pub(super) fn distribute_span_deficit(
    slice: &mut [f64],
    pref: &[Option<f64>],
    grid: &[f64],
    needed: f64,
) {
    if slice.is_empty() {
        return;
    }
    let cur: f64 = slice.iter().sum();
    if needed <= cur {
        return;
    }
    let mut deficit = needed - cur;
    let mut targets = Vec::with_capacity(slice.len());
    let mut headroom = Vec::with_capacity(slice.len());
    for i in 0..slice.len() {
        let target_c = pref[i].unwrap_or(grid[i]).max(slice[i]);
        headroom.push((target_c - slice[i]).max(0.0));
        targets.push(target_c);
    }
    let total_headroom: f64 = headroom.iter().sum();
    if total_headroom > 0.001 {
        let fill = deficit.min(total_headroom);
        for (w, &h) in slice.iter_mut().zip(headroom.iter()) {
            *w += fill * (h / total_headroom);
        }
        deficit -= fill;
    }
    if deficit > 0.001 {
        let target_sum: f64 = targets.iter().sum();
        if target_sum > 0.001 {
            for (w, &t) in slice.iter_mut().zip(targets.iter()) {
                *w += deficit * (t / target_sum);
            }
        } else {
            let extra = deficit / slice.len() as f64;
            for w in slice.iter_mut() {
                *w += extra;
            }
        }
    }
}

pub(super) fn expand_widths(desired: &mut [f64], sized_by_content: &[bool], extra: f64) {
    if extra <= 0.001 || desired.is_empty() {
        return;
    }
    let content_sum: f64 = desired
        .iter()
        .zip(sized_by_content.iter())
        .filter(|&(_, &c)| c)
        .map(|(w, _)| *w)
        .sum();
    if content_sum > 0.001 {
        for (w, &is_content) in desired.iter_mut().zip(sized_by_content.iter()) {
            if is_content {
                *w += extra * (*w / content_sum);
            }
        }
        return;
    }
    let total: f64 = desired.iter().sum();
    if total > 0.001 {
        for w in desired.iter_mut() {
            *w += extra * (*w / total);
        }
    }
}

pub(super) fn find_tbl_pr(tbl: &OoxmlElement) -> Option<&OoxmlElement> {
    tbl.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::TableProperties || e.is_wml("tblPr"))
        .map(Arc::as_ref)
}

pub(super) fn find_tbl_grid(tbl: &OoxmlElement) -> Option<&OoxmlElement> {
    tbl.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::TableGrid || e.is_wml("tblGrid"))
        .map(Arc::as_ref)
}

pub(super) fn find_wml_child_arc(elem: &OoxmlElement, local: &str) -> Option<Arc<OoxmlElement>> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
        .cloned()
}

pub(super) fn read_tbl_grid(raw_grid: Option<&OoxmlElement>, mode: MarkupViewMode) -> Vec<f64> {
    let Some(grid) = effective_tbl_grid_for_mode(raw_grid, mode) else {
        return Vec::new();
    };
    grid.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("gridCol"))
        .map(|col| {
            attr_twips_f64(col, "w")
                .filter(|&w| w > 0.0)
                .unwrap_or(120.0)
        })
        .collect()
}

pub(super) fn read_raw_grid_span(tc_pr: Option<&OoxmlElement>) -> usize {
    tc_pr
        .and_then(|p| find_wml_child(p, "gridSpan"))
        .and_then(|g| wml_attr(g, "val"))
        .and_then(|v| v.trim().parse::<i64>().ok())
        .map_or(1, |n| usize::try_from(n.clamp(1, 1024)).unwrap_or(1))
}

pub(super) fn read_grid_skip(tr_pr: Option<&OoxmlElement>, name: &str) -> usize {
    tr_pr
        .and_then(|p| find_wml_child(p, name))
        .and_then(|g| wml_attr(g, "val"))
        .and_then(|v| v.trim().parse::<i64>().ok())
        .map_or(0, |n| usize::try_from(n.clamp(0, 1024)).unwrap_or(0))
}

pub(super) fn read_vmerge(tc_pr: Option<&OoxmlElement>) -> Option<VMergeKind> {
    let vm = find_wml_child(tc_pr?, "vMerge")?;
    match wml_attr(vm, "val") {
        Some("restart") => Some(VMergeKind::Restart),
        _ => Some(VMergeKind::Continue),
    }
}

pub(super) fn read_tr_flag(tr_pr: Option<&OoxmlElement>, name: &str) -> bool {
    tr_pr
        .and_then(|p| find_wml_child(p, name))
        .is_some_and(|el| wml_attr(el, "val").is_none_or(on_off_str))
}

pub(super) fn read_row_height(tr_pr: Option<&OoxmlElement>) -> RowHeightSpec {
    let Some(th) = tr_pr.and_then(|p| find_wml_child(p, "trHeight")) else {
        return RowHeightSpec::Auto;
    };
    let Some(val_pt) = attr_twips_f64(th, "val").filter(|&v| v > 0.0) else {
        return RowHeightSpec::Auto;
    };
    let clamped = val_pt.min(MAX_PARAGRAPH_SPACING_PT);
    match wml_attr(th, "hRule") {
        Some("exact") => RowHeightSpec::Exact(clamped),
        Some("auto") => RowHeightSpec::Auto,
        _ => RowHeightSpec::AtLeast(clamped),
    }
}

pub(super) fn parse_pct_width(raw: &str) -> TblWidth {
    let frac = if let Some(pct_s) = raw.trim().strip_suffix('%') {
        pct_s.trim().parse::<f64>().ok().map(|p| p / 100.0)
    } else {
        raw.trim().parse::<f64>().ok().map(|p| p / 5000.0)
    };
    match frac.filter(|f| f.is_finite() && *f > 0.0) {
        Some(f) => TblWidth::Pct(f.clamp(0.0, 5.0)),
        None => TblWidth::Auto,
    }
}

pub(super) fn parse_width_elem(el: &OoxmlElement) -> TblWidth {
    let ty = wml_attr(el, "type").unwrap_or("dxa");
    let raw = wml_attr(el, "w").unwrap_or("");
    parse_width_attrs(ty, raw)
}

pub(super) fn read_table_width(
    tbl_pr: Option<&OoxmlElement>,
    style_chain: &[(
        &rocx_store::StyleDefinition,
        &crate::cascade::StyleTableMargins,
    )],
) -> TblWidth {
    if let Some(el) = tbl_pr.and_then(|p| find_wml_child(p, "tblW")) {
        return parse_width_elem(el);
    }
    let mut from_style = TblWidth::Auto;
    for (def, _) in style_chain {
        for prop in &def.tbl_pr {
            if prop.local_name == "tblW" {
                let ty = prop
                    .attributes
                    .get("type")
                    .map(String::as_str)
                    .unwrap_or("dxa");
                let raw = prop.attributes.get("w").map(String::as_str).unwrap_or("");
                from_style = parse_width_attrs(ty, raw);
            }
        }
    }
    from_style
}

pub(super) fn parse_width_attrs(ty: &str, raw: &str) -> TblWidth {
    match ty {
        "nil" | "auto" => TblWidth::Auto,
        "pct" => parse_pct_width(raw),
        _ => parse_twips_measure(raw)
            .filter(|&tw| tw > 0)
            .map_or(TblWidth::Auto, |tw| {
                TblWidth::Dxa(Twips(tw).to_points().value().min(MAX_PARAGRAPH_SPACING_PT))
            }),
    }
}
