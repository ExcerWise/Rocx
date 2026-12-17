use super::{
    BlockBox, CaretPosition, CaretRect, DocumentLayout, FragRef, HitTestResult, HitTestScope,
    InlineSpacerBox, InlineSpacerKind, LineBox, PageLayout, ParagraphBox, Point, PositionedRun,
    PositionedRunKind, SelectionRect, VisualCluster, append_para_selection_rects,
    collect_all_paragraphs_from_blocks, collect_reading_order_paragraphs, find_para_order,
    hit_test_paragraph, pick_nearest_paragraph,
};

/// Resolves exact visual caret geometry for `pos` across body, tables, notes, headers, and footers.
#[must_use]
pub fn caret_at(layout: &DocumentLayout, pos: &CaretPosition) -> Option<CaretRect> {
    let mut frags: Vec<FragRef<'_>> = Vec::new();
    for &p_idx in layout.page_indices_for_paragraph(pos.paragraph_id) {
        if let Some(page) = layout.pages.get(p_idx) {
            collect_matching_frags_in_page(page, p_idx, pos, &mut frags);
        }
    }
    let first_frag = frags.first()?;
    let clamped = pos.utf16_offset.min(first_frag.para.utf16_len);

    if let Some((line_frag, line)) = select_line_for_offset(&frags, clamped) {
        if line.vertical_mode.is_vertical_flow() {
            let (caret_y, is_rtl) = caret_y_and_dir_on_vertical_line(line_frag.para, line, clamped);
            let col_w = if line.rect.width() > 0.1 {
                line.rect.width()
            } else {
                line_frag.para.empty_line_height_pt.max(1.0)
            };
            return Some(CaretRect::new_vertical(
                line_frag.page_index,
                line.rect.x0,
                caret_y,
                col_w,
                is_rtl,
            ));
        }
        let (x_pt, is_rtl) = caret_x_and_dir_on_line(line_frag.para, line, clamped);
        let y_pt = line.rect.y0;
        let height_pt = if line.rect.height() > 0.1 {
            line.rect.height()
        } else {
            line_frag.para.empty_line_height_pt.max(1.0)
        };
        return Some(CaretRect::new(
            line_frag.page_index,
            x_pt,
            y_pt,
            height_pt,
            is_rtl,
        ));
    }

    let p = first_frag.para;
    if p.vertical_mode.is_vertical_flow() {
        return Some(CaretRect::new_vertical(
            first_frag.page_index,
            p.content_rect.x0,
            p.empty_baseline_y_pt,
            p.empty_line_height_pt.max(1.0),
            p.is_rtl,
        ));
    }
    Some(CaretRect::new(
        first_frag.page_index,
        p.empty_caret_x_pt,
        p.content_rect.y0,
        p.empty_line_height_pt.max(1.0),
        p.is_rtl,
    ))
}

/// Hit-tests `point` on `page_index` under `scope`, returning logical caret position and target kind.
#[must_use]
pub fn hit_test(
    layout: &DocumentLayout,
    page_index: usize,
    point: Point,
    scope: HitTestScope,
) -> Option<HitTestResult> {
    let page = layout.pages.get(page_index)?;
    match scope {
        HitTestScope::Body => hit_test_body(page, point),
        HitTestScope::HeaderFooter => hit_test_hf(page, point),
        HitTestScope::Notes => hit_test_notes(page, point),
        HitTestScope::All => hit_test_body_exact(page, point)
            .or_else(|| hit_test_notes(page, point))
            .or_else(|| hit_test_hf(page, point))
            .or_else(|| hit_test_nearest_in_page(page, point)),
    }
}

/// Computes visual selection highlight rectangles between `anchor` and `focus` (either direction).
#[must_use]
pub fn selection_rects(
    layout: &DocumentLayout,
    anchor: &CaretPosition,
    focus: &CaretPosition,
) -> Vec<SelectionRect> {
    if anchor == focus {
        return Vec::new();
    }
    let entries = collect_reading_order_paragraphs(layout);
    let Some((anchor_ord, anchor_len, anchor_zone, anchor_grp)) = find_para_order(&entries, anchor)
    else {
        return Vec::new();
    };
    let Some((focus_ord, focus_len, focus_zone, focus_grp)) = find_para_order(&entries, focus)
    else {
        return Vec::new();
    };
    if anchor_zone != focus_zone || anchor_grp != focus_grp || anchor.part_id != focus.part_id {
        return Vec::new();
    }
    let anchor_off = anchor.utf16_offset.min(anchor_len);
    let focus_off = focus.utf16_offset.min(focus_len);

    let (start_ord, start_off, end_ord, end_off) =
        if (anchor_ord, anchor_off) <= (focus_ord, focus_off) {
            (anchor_ord, anchor_off, focus_ord, focus_off)
        } else {
            (focus_ord, focus_off, anchor_ord, anchor_off)
        };

    if start_ord == end_ord && start_off == end_off {
        return Vec::new();
    }

    let mut out = Vec::new();
    for entry in entries.iter().filter(|e| {
        e.zone == anchor_zone
            && e.story_group == anchor_grp
            && e.para.part_id == anchor.part_id
            && e.order >= start_ord
            && e.order <= end_ord
    }) {
        let sel_s = if entry.order == start_ord {
            start_off.min(entry.para.utf16_len)
        } else {
            0
        };
        let sel_e = if entry.order == end_ord {
            end_off.min(entry.para.utf16_len)
        } else {
            entry.para.utf16_len
        };
        let emit_para_break_mark = entry.order < end_ord && entry.is_final_frag;
        append_para_selection_rects(
            entry.page_index,
            entry.para,
            sel_s,
            sel_e,
            emit_para_break_mark,
            &mut out,
        );
    }
    out
}

pub(super) fn collect_matching_frags_in_page<'a>(
    page: &'a PageLayout,
    page_index: usize,
    pos: &CaretPosition,
    out: &mut Vec<FragRef<'a>>,
) {
    for col in page.columns.iter() {
        collect_matching_frags_in_blocks(&col.blocks, page_index, pos, out);
    }
    for blk in page.footnotes.iter().chain(page.endnotes.iter()) {
        collect_matching_frags_in_block(blk, page_index, pos, out);
    }
    for hf in page.headers.iter().chain(page.footers.iter()) {
        collect_matching_frags_in_blocks(&hf.blocks, page_index, pos, out);
    }
    for anc in page.floating_anchors.iter() {
        if let Some(d) = anc.drawing.as_deref() {
            collect_matching_frags_in_blocks(&d.textbox_blocks, page_index, pos, out);
        }
    }
}

pub(super) fn collect_matching_frags_in_blocks<'a>(
    blocks: &'a [BlockBox],
    page_index: usize,
    pos: &CaretPosition,
    out: &mut Vec<FragRef<'a>>,
) {
    for blk in blocks {
        collect_matching_frags_in_block(blk, page_index, pos, out);
    }
}

pub(super) fn collect_matching_frags_in_block<'a>(
    blk: &'a BlockBox,
    page_index: usize,
    pos: &CaretPosition,
    out: &mut Vec<FragRef<'a>>,
) {
    match blk {
        BlockBox::Paragraph(p) => {
            if p.part_id == pos.part_id && p.paragraph_id == pos.paragraph_id {
                out.push(FragRef {
                    page_index,
                    para: p,
                });
            }
            for line in p.lines.iter() {
                for sp in line.spacers.iter() {
                    if let InlineSpacerKind::InlineDrawing(Some(d)) = &sp.kind {
                        collect_matching_frags_in_blocks(&d.textbox_blocks, page_index, pos, out);
                    }
                }
            }
        }
        BlockBox::Table(t) => {
            for row in t.rows.iter() {
                for cell in row.cells.iter() {
                    collect_matching_frags_in_blocks(&cell.blocks, page_index, pos, out);
                }
            }
        }
        BlockBox::SubDocument(_) => {}
    }
}

pub(super) fn select_line_for_offset<'a>(
    frags: &[FragRef<'a>],
    offset: u32,
) -> Option<(FragRef<'a>, &'a LineBox)> {
    let mut all_lines: Vec<(FragRef<'a>, &'a LineBox)> = Vec::new();
    for frag in frags {
        for line in frag.para.lines.iter() {
            all_lines.push((*frag, line));
        }
    }
    if all_lines.is_empty() {
        return None;
    }

    if let Some(&hit) = all_lines
        .iter()
        .find(|(_, l)| l.utf16_start <= offset && offset < l.utf16_end)
    {
        return Some(hit);
    }

    if let Some(&hit) = all_lines
        .iter()
        .rev()
        .find(|(_, l)| l.utf16_start <= offset && offset <= l.utf16_end)
    {
        return Some(hit);
    }

    all_lines.into_iter().min_by_key(|(_, l)| {
        if offset < l.utf16_start {
            l.utf16_start - offset
        } else {
            offset.saturating_sub(l.utf16_end)
        }
    })
}

pub(super) fn line_has_editable_content(line: &LineBox) -> bool {
    let has_run = line.runs.iter().any(|r| {
        !matches!(
            r.kind,
            PositionedRunKind::ListMarker
                | PositionedRunKind::Hidden
                | PositionedRunKind::SyntheticHyphen
        ) && r.utf16_len > 0
    });
    let has_spacer = line
        .spacers
        .iter()
        .any(|s| !matches!(s.kind, InlineSpacerKind::Hidden) && s.utf16_len > 0);
    has_run || has_spacer
}

pub(crate) fn caret_x_and_dir_on_line(
    p: &ParagraphBox,
    line: &LineBox,
    offset: u32,
) -> (f64, bool) {
    if !line_has_editable_content(line) {
        return (p.empty_caret_x_pt, p.is_rtl);
    }

    // 1. Offset strictly inside a run or spacer.
    for run in line.runs.iter().filter(|r| is_editable_run(r)) {
        let r_end = run.utf16_start.saturating_add(run.utf16_len);
        if run.utf16_start < offset && offset < r_end {
            return (caret_x_in_run(run, offset), run.is_rtl);
        }
    }
    for sp in line.spacers.iter().filter(|s| is_visible_spacer(s)) {
        let sp_end = sp.utf16_start.saturating_add(sp.utf16_len);
        if sp.utf16_start < offset && offset < sp_end {
            return (caret_x_in_spacer(sp, offset), sp.is_rtl);
        }
    }

    // 2. Offset at the leading edge of a run or spacer.
    for sp in line.spacers.iter().filter(|s| is_visible_spacer(s)) {
        if sp.utf16_start == offset && !line_has_non_note_run_at_start(line, offset) {
            return (caret_x_in_spacer(sp, offset), sp.is_rtl);
        }
    }
    for run in line.runs.iter().filter(|r| is_editable_run(r)) {
        if run.utf16_start == offset {
            return (caret_x_in_run(run, offset), run.is_rtl);
        }
    }
    for sp in line.spacers.iter().filter(|s| is_visible_spacer(s)) {
        if sp.utf16_start == offset {
            return (caret_x_in_spacer(sp, offset), sp.is_rtl);
        }
    }

    // 3. Offset at the trailing edge of a run or spacer.
    for run in line.runs.iter().filter(|r| is_editable_run(r)) {
        let r_end = run.utf16_start.saturating_add(run.utf16_len);
        if r_end == offset {
            return (caret_x_in_run(run, offset), run.is_rtl);
        }
    }
    for sp in line.spacers.iter().filter(|s| is_visible_spacer(s)) {
        let sp_end = sp.utf16_start.saturating_add(sp.utf16_len);
        if sp_end == offset {
            return (caret_x_in_spacer(sp, offset), sp.is_rtl);
        }
    }

    // 4. Nearest editable item on the line (handles hidden gaps or boundary breaks).
    nearest_line_caret(line, offset, p.is_rtl)
}

pub(super) fn line_has_non_note_run_at_start(line: &LineBox, offset: u32) -> bool {
    line.runs.iter().any(|r| {
        is_editable_run(r)
            && r.utf16_start == offset
            && !line.spacers.iter().any(|sp| {
                matches!(sp.kind, InlineSpacerKind::NoteReference { .. })
                    && sp.utf16_start == r.utf16_start
                    && sp.utf16_len == r.utf16_len
            })
    })
}

pub(super) fn nearest_line_caret(line: &LineBox, offset: u32, default_rtl: bool) -> (f64, bool) {
    let mut best: Option<(u32, f64, bool)> = None;
    for run in line.runs.iter().filter(|r| is_editable_run(r)) {
        let r_end = run.utf16_start.saturating_add(run.utf16_len);
        let dist = logical_dist(offset, run.utf16_start, r_end);
        let x = caret_x_in_run(run, offset);
        if best.is_none_or(|(bd, _, _)| dist < bd) {
            best = Some((dist, x, run.is_rtl));
        }
    }
    for sp in line.spacers.iter().filter(|s| is_visible_spacer(s)) {
        let sp_end = sp.utf16_start.saturating_add(sp.utf16_len);
        let dist = logical_dist(offset, sp.utf16_start, sp_end);
        let x = caret_x_in_spacer(sp, offset);
        if best.is_none_or(|(bd, _, _)| dist < bd) {
            best = Some((dist, x, sp.is_rtl));
        }
    }
    best.map_or((line.rect.x0, default_rtl), |(_, x, rtl)| (x, rtl))
}

pub(super) const fn logical_dist(offset: u32, start: u32, end: u32) -> u32 {
    if offset < start {
        start - offset
    } else {
        offset.saturating_sub(end)
    }
}

pub(super) const fn is_editable_run(run: &PositionedRun) -> bool {
    !matches!(
        run.kind,
        PositionedRunKind::ListMarker
            | PositionedRunKind::Hidden
            | PositionedRunKind::SyntheticHyphen
    ) && run.utf16_len > 0
}

pub(super) const fn is_visible_spacer(sp: &InlineSpacerBox) -> bool {
    !matches!(sp.kind, InlineSpacerKind::Hidden) && sp.utf16_len > 0
}

pub(super) fn caret_x_in_spacer(sp: &InlineSpacerBox, offset: u32) -> f64 {
    let sp_end = sp.utf16_start.saturating_add(sp.utf16_len);
    if offset <= sp.utf16_start {
        if sp.is_rtl {
            sp.x_pt + sp.width_pt
        } else {
            sp.x_pt
        }
    } else if offset >= sp_end {
        if sp.is_rtl {
            sp.x_pt
        } else {
            sp.x_pt + sp.width_pt
        }
    } else {
        let t = (offset - sp.utf16_start) as f64 / sp.utf16_len.max(1) as f64;
        if sp.is_rtl {
            sp.x_pt + sp.width_pt * (1.0 - t)
        } else {
            sp.x_pt + sp.width_pt * t
        }
    }
}

pub(super) fn collect_run_clusters(run: &PositionedRun) -> Vec<VisualCluster> {
    let mut clusters: Vec<VisualCluster> = Vec::new();
    for g in run.glyphs.iter() {
        let gx0 = f64::from(g.x_pt);
        let gx1 = gx0 + f64::from(g.advance_pt).max(0.0);
        if let Some(last) = clusters.last_mut()
            && last.utf16_start == g.cluster_utf16
        {
            last.utf16_len = last.utf16_len.max(u32::from(g.utf16_len));
            last.x0 = last.x0.min(gx0);
            last.x1 = last.x1.max(gx1);
        } else {
            clusters.push(VisualCluster {
                utf16_start: g.cluster_utf16,
                utf16_len: u32::from(g.utf16_len.max(1)),
                x0: gx0,
                x1: gx1,
            });
        }
    }
    clusters
}

pub(super) fn collect_vertical_run_clusters(run: &PositionedRun, btt: bool) -> Vec<VisualCluster> {
    let mut clusters: Vec<VisualCluster> = Vec::new();
    let mut cur_y = run.baseline_y_pt;
    for g in run.glyphs.iter() {
        let adv = f64::from(g.advance_pt).max(0.0);
        let (gy0, gy1) = if btt {
            (cur_y - adv, cur_y)
        } else {
            (cur_y, cur_y + adv)
        };
        cur_y = if btt { cur_y - adv } else { cur_y + adv };
        if let Some(last) = clusters.last_mut()
            && last.utf16_start == g.cluster_utf16
        {
            last.utf16_len = last.utf16_len.max(u32::from(g.utf16_len));
            last.x0 = last.x0.min(gy0);
            last.x1 = last.x1.max(gy1);
        } else {
            clusters.push(VisualCluster {
                utf16_start: g.cluster_utf16,
                utf16_len: u32::from(g.utf16_len.max(1)),
                x0: gy0,
                x1: gy1,
            });
        }
    }
    clusters
}

pub(super) fn caret_y_in_vertical_run(run: &PositionedRun, offset: u32, btt: bool) -> f64 {
    let r_end = run.utf16_start.saturating_add(run.utf16_len);
    let (start_y, end_y) = if btt {
        (run.baseline_y_pt, run.baseline_y_pt - run.width_pt)
    } else {
        (run.baseline_y_pt, run.baseline_y_pt + run.width_pt)
    };
    if offset <= run.utf16_start {
        return start_y;
    }
    if offset >= r_end {
        return end_y;
    }
    let clusters = collect_vertical_run_clusters(run, btt);
    for cl in &clusters {
        let c_end = cl.utf16_start.saturating_add(cl.utf16_len);
        if cl.utf16_start <= offset && offset < c_end {
            let t = ((offset - cl.utf16_start) as f64 / cl.utf16_len.max(1) as f64).clamp(0.0, 1.0);
            return if btt {
                cl.x1 - t * (cl.x1 - cl.x0)
            } else {
                cl.x0 + t * (cl.x1 - cl.x0)
            };
        }
    }
    let raw_t = ((offset - run.utf16_start) as f64 / run.utf16_len.max(1) as f64).clamp(0.0, 1.0);
    if btt {
        start_y - raw_t * run.width_pt
    } else {
        start_y + raw_t * run.width_pt
    }
}

pub(super) fn caret_y_and_dir_on_vertical_line(
    p: &ParagraphBox,
    line: &LineBox,
    offset: u32,
) -> (f64, bool) {
    let btt = line.vertical_mode.flows_bottom_to_top();
    if !line_has_editable_content(line) {
        return (p.empty_baseline_y_pt, p.is_rtl);
    }
    for run in line.runs.iter().filter(|r| is_editable_run(r)) {
        let r_end = run.utf16_start.saturating_add(run.utf16_len);
        if run.utf16_start <= offset && offset < r_end {
            return (caret_y_in_vertical_run(run, offset, btt), run.is_rtl);
        }
    }
    for sp in line.spacers.iter().filter(|s| is_visible_spacer(s)) {
        let sp_end = sp.utf16_start.saturating_add(sp.utf16_len);
        if sp.utf16_start <= offset && offset < sp_end {
            let t = ((offset - sp.utf16_start) as f64 / sp.utf16_len.max(1) as f64).clamp(0.0, 1.0);
            let y = if btt {
                sp.y_pt + sp.width_pt - t * sp.width_pt
            } else {
                sp.y_pt + t * sp.width_pt
            };
            return (y, sp.is_rtl);
        }
    }
    for run in line.runs.iter().rev().filter(|r| is_editable_run(r)) {
        if offset >= run.utf16_start.saturating_add(run.utf16_len) {
            return (caret_y_in_vertical_run(run, offset, btt), run.is_rtl);
        }
    }
    if btt {
        (line.rect.y1, p.is_rtl)
    } else {
        (line.rect.y0, p.is_rtl)
    }
}

pub(super) fn caret_x_in_run(run: &PositionedRun, offset: u32) -> f64 {
    let r_end = run.utf16_start.saturating_add(run.utf16_len);
    if offset <= run.utf16_start {
        return if run.is_rtl {
            run.x_pt + run.width_pt
        } else {
            run.x_pt
        };
    }
    if offset >= r_end {
        return if run.is_rtl {
            run.x_pt
        } else {
            run.x_pt + run.width_pt
        };
    }

    let clusters = collect_run_clusters(run);
    if !clusters.is_empty() {
        for cl in &clusters {
            let c_end = cl.utf16_start.saturating_add(cl.utf16_len);
            if cl.utf16_start <= offset && offset < c_end {
                let t =
                    ((offset - cl.utf16_start) as f64 / cl.utf16_len.max(1) as f64).clamp(0.0, 1.0);
                return if run.is_rtl {
                    cl.x1 - t * (cl.x1 - cl.x0)
                } else {
                    cl.x0 + t * (cl.x1 - cl.x0)
                };
            }
        }
        if let Some(next_cl) = clusters
            .iter()
            .filter(|c| c.utf16_start >= offset)
            .min_by_key(|c| c.utf16_start)
        {
            return if run.is_rtl { next_cl.x1 } else { next_cl.x0 };
        }
        if let Some(prev_cl) = clusters
            .iter()
            .filter(|c| c.utf16_start.saturating_add(c.utf16_len) <= offset)
            .max_by_key(|c| c.utf16_start.saturating_add(c.utf16_len))
        {
            return if run.is_rtl { prev_cl.x0 } else { prev_cl.x1 };
        }
    }

    let t = (offset - run.utf16_start) as f64 / run.utf16_len.max(1) as f64;
    if run.is_rtl {
        run.x_pt + run.width_pt * (1.0 - t)
    } else {
        run.x_pt + run.width_pt * t
    }
}

pub(super) fn hit_test_body_exact(page: &PageLayout, point: Point) -> Option<HitTestResult> {
    for col in page.columns.iter() {
        if col.rect.contains(point)
            && let Some(res) = hit_test_block_slice_exact(&col.blocks, point)
        {
            return Some(res);
        }
        for blk in col.blocks.iter() {
            if blk.rect().contains(point)
                && let Some(res) = hit_test_block_exact(blk, point)
            {
                return Some(res);
            }
        }
    }
    for anc in page.floating_anchors.iter() {
        if anc.rect.contains(point)
            && let Some(d) = anc.drawing.as_deref()
            && !d.textbox_blocks.is_empty()
            && let Some(res) = hit_test_block_slice_exact(&d.textbox_blocks, point)
        {
            return Some(res);
        }
    }
    None
}

pub(super) fn point_in_hf_or_notes_furniture(page: &PageLayout, point: Point) -> bool {
    page.headers.iter().any(|h| h.rect.contains(point))
        || page.footers.iter().any(|f| f.rect.contains(point))
        || page.footnotes.iter().any(|n| n.rect().contains(point))
        || page.endnotes.iter().any(|n| n.rect().contains(point))
}

pub(super) fn hit_test_body(page: &PageLayout, point: Point) -> Option<HitTestResult> {
    if let Some(exact) = hit_test_body_exact(page, point) {
        return Some(exact);
    }
    if point_in_hf_or_notes_furniture(page, point) {
        return None;
    }
    let mut paras: Vec<&ParagraphBox> = Vec::new();
    for col in page.columns.iter() {
        collect_all_paragraphs_from_blocks(&col.blocks, &mut paras);
    }
    let nearest = pick_nearest_paragraph(&paras, point)?;
    Some(hit_test_paragraph(nearest, point))
}

pub(super) fn hit_test_hf(page: &PageLayout, point: Point) -> Option<HitTestResult> {
    for hf in page.headers.iter().chain(page.footers.iter()) {
        if hf.rect.contains(point)
            && let Some(res) = hit_test_block_slice_exact_or_nearest(&hf.blocks, point)
        {
            return Some(res);
        }
    }
    None
}

pub(super) fn hit_test_notes(page: &PageLayout, point: Point) -> Option<HitTestResult> {
    for blk in page.footnotes.iter().chain(page.endnotes.iter()) {
        if blk.rect().contains(point)
            && let Some(res) = hit_test_block_exact(blk, point)
        {
            return Some(res);
        }
    }
    None
}

pub(super) fn hit_test_nearest_in_page(page: &PageLayout, point: Point) -> Option<HitTestResult> {
    let mut paras: Vec<&ParagraphBox> = Vec::new();
    for col in page.columns.iter() {
        collect_all_paragraphs_from_blocks(&col.blocks, &mut paras);
    }
    collect_all_paragraphs_from_blocks(&page.footnotes, &mut paras);
    collect_all_paragraphs_from_blocks(&page.endnotes, &mut paras);
    for hf in page.headers.iter().chain(page.footers.iter()) {
        collect_all_paragraphs_from_blocks(&hf.blocks, &mut paras);
    }
    let nearest = pick_nearest_paragraph(&paras, point)?;
    Some(hit_test_paragraph(nearest, point))
}

pub(super) fn hit_test_block_slice_exact(
    blocks: &[BlockBox],
    point: Point,
) -> Option<HitTestResult> {
    for blk in blocks {
        if blk.rect().contains(point)
            && let Some(res) = hit_test_block_exact(blk, point)
        {
            return Some(res);
        }
    }
    None
}

pub(super) fn hit_test_block_slice_exact_or_nearest(
    blocks: &[BlockBox],
    point: Point,
) -> Option<HitTestResult> {
    if let Some(exact) = hit_test_block_slice_exact(blocks, point) {
        return Some(exact);
    }
    let mut paras = Vec::new();
    collect_all_paragraphs_from_blocks(blocks, &mut paras);
    let nearest = pick_nearest_paragraph(&paras, point)?;
    Some(hit_test_paragraph(nearest, point))
}

pub(super) fn hit_test_block_exact(blk: &BlockBox, point: Point) -> Option<HitTestResult> {
    match blk {
        BlockBox::Paragraph(p) => {
            for line in p.lines.iter() {
                for sp in line.spacers.iter() {
                    if let InlineSpacerKind::InlineDrawing(Some(d)) = &sp.kind
                        && d.rect.contains(point)
                        && !d.textbox_blocks.is_empty()
                        && let Some(res) = hit_test_block_slice_exact(&d.textbox_blocks, point)
                    {
                        return Some(res);
                    }
                }
            }
            if p.rect.contains(point) || p.content_rect.contains(point) {
                Some(hit_test_paragraph(p, point))
            } else {
                None
            }
        }
        BlockBox::Table(t) => {
            if !t.rect.contains(point) {
                return None;
            }
            for row in t.rows.iter() {
                for cell in row.cells.iter() {
                    if cell.rect.contains(point)
                        && let Some(res) =
                            hit_test_block_slice_exact_or_nearest(&cell.blocks, point)
                    {
                        return Some(res);
                    }
                }
            }
            let mut paras = Vec::new();
            for row in t.rows.iter() {
                for cell in row.cells.iter() {
                    collect_all_paragraphs_from_blocks(&cell.blocks, &mut paras);
                }
            }
            pick_nearest_paragraph(&paras, point).map(|p| hit_test_paragraph(p, point))
        }
        BlockBox::SubDocument(_) => None,
    }
}
