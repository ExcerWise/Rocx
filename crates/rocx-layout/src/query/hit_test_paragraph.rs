use super::{
    BTreeMap, BlockBox, CaretPosition, DocumentLayout, HitTargetKind, HitTestResult,
    InlineSpacerBox, InlineSpacerKind, LineBox, NodeId, PageLayout, ParagraphBox, PartId, Point,
    PositionedRun, PositionedRunKind, RawStoryPara, ReadingParaEntry, Rect, SelectionRect,
    StoryZone, caret_x_in_run, caret_y_in_vertical_run, collect_run_clusters,
    collect_vertical_run_clusters, is_editable_run, is_visible_spacer, line_has_editable_content,
};

pub(super) fn collect_all_paragraphs_from_blocks<'a>(
    blocks: &'a [BlockBox],
    out: &mut Vec<&'a ParagraphBox>,
) {
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => out.push(p.as_ref()),
            BlockBox::Table(t) => {
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_all_paragraphs_from_blocks(&cell.blocks, out);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn pick_nearest_paragraph<'a>(
    paras: &[&'a ParagraphBox],
    point: Point,
) -> Option<&'a ParagraphBox> {
    paras.iter().copied().min_by(|a, b| {
        let da = rect_distance_sq(a.content_rect, point);
        let db = rect_distance_sq(b.content_rect, point);
        da.total_cmp(&db)
    })
}

pub(super) fn rect_distance_sq(r: Rect, pt: Point) -> f64 {
    let dx = if pt.x < r.x0 {
        r.x0 - pt.x
    } else if pt.x > r.x1 {
        pt.x - r.x1
    } else {
        0.0
    };
    let dy = if pt.y < r.y0 {
        r.y0 - pt.y
    } else if pt.y > r.y1 {
        pt.y - r.y1
    } else {
        0.0
    };
    dx * dx + dy * dy
}

pub(super) fn hit_test_vertical_run(
    p: &ParagraphBox,
    run: &PositionedRun,
    y: f64,
    btt: bool,
) -> HitTestResult {
    let clusters = collect_vertical_run_clusters(run, btt);
    let (utf16_offset, trailing) = if !clusters.is_empty() {
        let chosen = clusters
            .iter()
            .find(|c| y >= c.x0 && y <= c.x1)
            .or_else(|| {
                clusters.iter().min_by(|a, b| {
                    horizontal_dist(a.x0, a.x1, y).total_cmp(&horizontal_dist(b.x0, b.x1, y))
                })
            })
            .expect("clusters non-empty");
        let mid = (chosen.x0 + chosen.x1) * 0.5;
        let is_trailing = if btt { y < mid } else { y >= mid };
        let off = if is_trailing {
            chosen.utf16_start.saturating_add(chosen.utf16_len)
        } else {
            chosen.utf16_start
        };
        (off, is_trailing)
    } else if run.width_pt <= 1e-6 {
        (run.utf16_start, false)
    } else {
        let (y0, y1) = if btt {
            (run.baseline_y_pt - run.width_pt, run.baseline_y_pt)
        } else {
            (run.baseline_y_pt, run.baseline_y_pt + run.width_pt)
        };
        let raw_t = ((y - y0) / (y1 - y0).max(1e-6)).clamp(0.0, 1.0);
        let logical_t = if btt { 1.0 - raw_t } else { raw_t };
        let is_trailing = logical_t >= 0.5;
        let off = run
            .utf16_start
            .saturating_add((logical_t * f64::from(run.utf16_len)).round() as u32);
        (off, is_trailing)
    };
    HitTestResult {
        position: CaretPosition {
            part_id: p.part_id.clone(),
            paragraph_id: p.paragraph_id,
            utf16_offset,
        },
        trailing,
        target_kind: HitTargetKind::Text,
    }
}

pub(super) fn vertical_run_y_span(run: &PositionedRun, btt: bool) -> (f64, f64) {
    if btt {
        (run.baseline_y_pt - run.width_pt, run.baseline_y_pt)
    } else {
        (run.baseline_y_pt, run.baseline_y_pt + run.width_pt)
    }
}

pub(super) fn direct_hit_spacer(
    spacers: &[InlineSpacerBox],
    coord: f64,
    is_vertical: bool,
) -> Option<&InlineSpacerBox> {
    spacers.iter().find(|sp| {
        !matches!(
            sp.kind,
            InlineSpacerKind::Hidden
                | InlineSpacerKind::LineBreak
                | InlineSpacerKind::PageBreak
                | InlineSpacerKind::ColumnBreak
        ) && sp.width_pt > 0.0
            && {
                let start = if is_vertical { sp.y_pt } else { sp.x_pt };
                if matches!(sp.kind, InlineSpacerKind::Tab) {
                    coord >= start && coord < start + sp.width_pt
                } else {
                    coord >= start - 0.5 && coord <= start + sp.width_pt + 0.5
                }
            }
    })
}

pub(super) fn hit_test_vertical_line(
    p: &ParagraphBox,
    line: &LineBox,
    point: Point,
) -> HitTestResult {
    let btt = line.vertical_mode.flows_bottom_to_top();
    if !line_has_editable_content(line) {
        return HitTestResult {
            position: CaretPosition {
                part_id: p.part_id.clone(),
                paragraph_id: p.paragraph_id,
                utf16_offset: line.utf16_start,
            },
            trailing: false,
            target_kind: HitTargetKind::Text,
        };
    }
    if let Some(sp) = direct_hit_spacer(&line.spacers, point.y, true) {
        return hit_test_spacer_on_axis(p, sp, point.y, true, btt);
    }
    if let Some(exact) = line.runs.iter().filter(|r| is_editable_run(r)).find(|r| {
        let (y0, y1) = vertical_run_y_span(r, btt);
        point.y >= y0 && point.y <= y1
    }) {
        return hit_test_vertical_run(p, exact, point.y, btt);
    }
    let nearest_run = line
        .runs
        .iter()
        .filter(|r| is_editable_run(r))
        .min_by(|a, b| {
            let (ay0, ay1) = vertical_run_y_span(a, btt);
            let (by0, by1) = vertical_run_y_span(b, btt);
            horizontal_dist(ay0, ay1, point.y).total_cmp(&horizontal_dist(by0, by1, point.y))
        });
    let nearest_spacer = line
        .spacers
        .iter()
        .filter(|s| is_visible_spacer(s))
        .min_by(|a, b| {
            let da = horizontal_dist(a.y_pt, a.y_pt + a.width_pt, point.y);
            let db = horizontal_dist(b.y_pt, b.y_pt + b.width_pt, point.y);
            da.total_cmp(&db)
        });
    match (nearest_run, nearest_spacer) {
        (Some(run), Some(sp)) => {
            let (ry0, ry1) = vertical_run_y_span(run, btt);
            let r_dist = horizontal_dist(ry0, ry1, point.y);
            let s_dist = horizontal_dist(sp.y_pt, sp.y_pt + sp.width_pt, point.y);
            if s_dist < r_dist {
                hit_test_spacer_on_axis(p, sp, point.y, true, btt)
            } else {
                hit_test_vertical_run(p, run, point.y, btt)
            }
        }
        (Some(run), None) => hit_test_vertical_run(p, run, point.y, btt),
        (None, Some(sp)) => hit_test_spacer_on_axis(p, sp, point.y, true, btt),
        (None, None) => HitTestResult {
            position: CaretPosition {
                part_id: p.part_id.clone(),
                paragraph_id: p.paragraph_id,
                utf16_offset: line.utf16_start,
            },
            trailing: false,
            target_kind: HitTargetKind::Text,
        },
    }
}

pub(super) fn hit_test_paragraph(p: &ParagraphBox, point: Point) -> HitTestResult {
    let is_vert = p
        .lines
        .first()
        .is_some_and(|l| l.vertical_mode.is_vertical_flow());
    let mut best_line: Option<&LineBox> = None;
    let mut best_score = f64::INFINITY;
    for line in p.lines.iter() {
        let dy = if point.y < line.rect.y0 {
            line.rect.y0 - point.y
        } else if point.y > line.rect.y1 {
            point.y - line.rect.y1
        } else {
            0.0
        };
        let dx = if point.x < line.rect.x0 {
            line.rect.x0 - point.x
        } else if point.x > line.rect.x1 {
            point.x - line.rect.x1
        } else {
            0.0
        };
        let score = if is_vert {
            dx * 1_000_000.0 + dy
        } else {
            dy * 1_000_000.0 + dx
        };
        if score < best_score {
            best_score = score;
            best_line = Some(line);
        }
    }

    let Some(line) = best_line else {
        return HitTestResult {
            position: CaretPosition {
                part_id: p.part_id.clone(),
                paragraph_id: p.paragraph_id,
                utf16_offset: 0,
            },
            trailing: false,
            target_kind: HitTargetKind::Text,
        };
    };

    if line.vertical_mode.is_vertical_flow() {
        return hit_test_vertical_line(p, line, point);
    }

    if !line_has_editable_content(line) {
        return HitTestResult {
            position: CaretPosition {
                part_id: p.part_id.clone(),
                paragraph_id: p.paragraph_id,
                utf16_offset: line.utf16_start,
            },
            trailing: false,
            target_kind: HitTargetKind::Text,
        };
    }

    // 1. Direct horizontal hit on a non-hidden, positive-width inline spacer (NoteRef / InlineDrawing / Equation / Tab).
    if let Some(sp) = direct_hit_spacer(&line.spacers, point.x, false) {
        return hit_test_spacer(p, sp, point.x);
    }

    // 2. Hit on an editable PositionedRun (containing or nearest horizontally).
    if let Some(run) = pick_run_on_line(line, point.x) {
        return hit_test_run(p, run, point.x);
    }

    // 3. Fallback to nearest visible spacer.
    if let Some(sp) = line
        .spacers
        .iter()
        .filter(|s| is_visible_spacer(s))
        .min_by(|a, b| {
            let da = horizontal_dist(a.x_pt, a.x_pt + a.width_pt, point.x);
            let db = horizontal_dist(b.x_pt, b.x_pt + b.width_pt, point.x);
            da.total_cmp(&db)
        })
    {
        return hit_test_spacer(p, sp, point.x);
    }

    HitTestResult {
        position: CaretPosition {
            part_id: p.part_id.clone(),
            paragraph_id: p.paragraph_id,
            utf16_offset: line.utf16_start,
        },
        trailing: false,
        target_kind: HitTargetKind::Text,
    }
}

pub(super) fn horizontal_dist(x0: f64, x1: f64, x: f64) -> f64 {
    if x < x0 {
        x0 - x
    } else if x > x1 {
        x - x1
    } else {
        0.0
    }
}

pub(super) fn pick_run_on_line(line: &LineBox, x: f64) -> Option<&PositionedRun> {
    if let Some(exact) = line
        .runs
        .iter()
        .filter(|r| is_editable_run(r))
        .find(|r| x >= r.x_pt && x <= r.x_pt + r.width_pt)
    {
        return Some(exact);
    }
    line.runs
        .iter()
        .filter(|r| is_editable_run(r))
        .min_by(|a, b| {
            let da = horizontal_dist(a.x_pt, a.x_pt + a.width_pt, x);
            let db = horizontal_dist(b.x_pt, b.x_pt + b.width_pt, x);
            da.total_cmp(&db)
        })
}

pub(super) fn hit_test_spacer(p: &ParagraphBox, sp: &InlineSpacerBox, x: f64) -> HitTestResult {
    hit_test_spacer_on_axis(p, sp, x, false, false)
}

pub(super) fn hit_test_spacer_on_axis(
    p: &ParagraphBox,
    sp: &InlineSpacerBox,
    coord: f64,
    is_vertical: bool,
    btt: bool,
) -> HitTestResult {
    let origin = if is_vertical { sp.y_pt } else { sp.x_pt };
    let mid = origin + sp.width_pt * 0.5;
    let invert = (is_vertical && btt) != sp.is_rtl;
    let trailing = if invert { coord < mid } else { coord >= mid };
    let utf16_offset = if trailing {
        sp.utf16_start.saturating_add(sp.utf16_len)
    } else {
        sp.utf16_start
    };
    let target_kind = match sp.kind {
        InlineSpacerKind::InlineDrawing(_)
        | InlineSpacerKind::Equation(_)
        | InlineSpacerKind::Ruby(_)
        | InlineSpacerKind::AttachmentCard(_) => HitTargetKind::InlineDrawing,
        InlineSpacerKind::NoteReference { .. } => HitTargetKind::NoteReference,
        _ => HitTargetKind::Text,
    };
    HitTestResult {
        position: CaretPosition {
            part_id: p.part_id.clone(),
            paragraph_id: p.paragraph_id,
            utf16_offset,
        },
        trailing,
        target_kind,
    }
}

pub(super) fn run_target_kind(p: &ParagraphBox, run: &PositionedRun, offset: u32) -> HitTargetKind {
    if run.kind == PositionedRunKind::SdtControl {
        return HitTargetKind::ContentControl;
    }
    let run_end = run.utf16_start.saturating_add(run.utf16_len);
    let in_inline_sdt = p.sdt_controls.iter().any(|ctrl| {
        ctrl.utf16_range.is_some_and(|(s, e)| {
            (offset >= s && offset <= e && s < e) || (run.utf16_start < e && run_end > s)
        })
    });
    if in_inline_sdt {
        HitTargetKind::ContentControl
    } else {
        HitTargetKind::Text
    }
}

pub(super) fn hit_test_run(p: &ParagraphBox, run: &PositionedRun, x: f64) -> HitTestResult {
    let clusters = collect_run_clusters(run);
    let (utf16_offset, trailing) = if !clusters.is_empty() {
        let chosen = clusters
            .iter()
            .find(|c| x >= c.x0 && x <= c.x1)
            .or_else(|| {
                clusters.iter().min_by(|a, b| {
                    horizontal_dist(a.x0, a.x1, x).total_cmp(&horizontal_dist(b.x0, b.x1, x))
                })
            })
            .expect("clusters non-empty");
        let mid = (chosen.x0 + chosen.x1) * 0.5;
        let is_trailing = if run.is_rtl { x < mid } else { x >= mid };
        let off = if is_trailing {
            chosen.utf16_start.saturating_add(chosen.utf16_len)
        } else {
            chosen.utf16_start
        };
        (off, is_trailing)
    } else if run.width_pt <= 1e-6 {
        (run.utf16_start, false)
    } else {
        let raw_t = ((x - run.x_pt) / run.width_pt).clamp(0.0, 1.0);
        let logical_t = if run.is_rtl { 1.0 - raw_t } else { raw_t };
        let is_trailing = logical_t >= 0.5;
        let off = run
            .utf16_start
            .saturating_add((logical_t * f64::from(run.utf16_len)).round() as u32);
        (off, is_trailing)
    };

    let target_kind = run_target_kind(p, run, utf16_offset);
    HitTestResult {
        position: CaretPosition {
            part_id: p.part_id.clone(),
            paragraph_id: p.paragraph_id,
            utf16_offset: utf16_offset.min(p.utf16_len),
        },
        trailing,
        target_kind,
    }
}

pub(super) fn collect_reading_order_paragraphs<'a>(
    layout: &'a DocumentLayout,
) -> Vec<ReadingParaEntry<'a>> {
    let mut raw: Vec<RawStoryPara<'a>> = Vec::new();

    for (p_idx, page) in layout.pages.iter().enumerate() {
        for col in page.columns.iter() {
            collect_story_paragraphs(&col.blocks, StoryZone::Body, 0, p_idx, &mut raw);
        }
    }
    for (p_idx, page) in layout.pages.iter().enumerate() {
        collect_story_paragraphs(&page.footnotes, StoryZone::Footnotes, 1, p_idx, &mut raw);
    }
    for (p_idx, page) in layout.pages.iter().enumerate() {
        collect_story_paragraphs(&page.endnotes, StoryZone::Endnotes, 2, p_idx, &mut raw);
    }
    for (p_idx, page) in layout.pages.iter().enumerate() {
        for hf in page.headers.iter().chain(page.footers.iter()) {
            collect_story_paragraphs(&hf.blocks, StoryZone::HeaderFooter, 3, p_idx, &mut raw);
        }
    }
    let mut next_textbox_group = 100usize;
    for (p_idx, page) in layout.pages.iter().enumerate() {
        collect_page_textbox_paragraphs(page, p_idx, &mut next_textbox_group, &mut raw);
    }

    let mut id_to_order: BTreeMap<(PartId, NodeId), usize> = BTreeMap::new();
    let mut last_idx_by_order: BTreeMap<usize, usize> = BTreeMap::new();
    let mut next_order = 0usize;
    let mut out = Vec::with_capacity(raw.len());
    for item in raw {
        let key = (item.para.part_id.clone(), item.para.paragraph_id);
        let order = *id_to_order.entry(key).or_insert_with(|| {
            let assigned = next_order;
            next_order += 1;
            assigned
        });
        let idx = out.len();
        last_idx_by_order.insert(order, idx);
        out.push(ReadingParaEntry {
            zone: item.zone,
            story_group: item.story_group,
            order,
            page_index: item.page_index,
            is_final_frag: false,
            para: item.para,
        });
    }
    for idx in last_idx_by_order.into_values() {
        if let Some(entry) = out.get_mut(idx) {
            entry.is_final_frag = true;
        }
    }
    out
}

pub(super) fn collect_story_paragraphs<'a>(
    blocks: &'a [BlockBox],
    zone: StoryZone,
    story_group: usize,
    page_index: usize,
    out: &mut Vec<RawStoryPara<'a>>,
) {
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                out.push(RawStoryPara {
                    zone,
                    story_group,
                    page_index,
                    para: p.as_ref(),
                });
            }
            BlockBox::Table(t) => {
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_story_paragraphs(&cell.blocks, zone, story_group, page_index, out);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn collect_page_textbox_paragraphs<'a>(
    page: &'a PageLayout,
    page_index: usize,
    next_group: &mut usize,
    out: &mut Vec<RawStoryPara<'a>>,
) {
    for col in page.columns.iter() {
        collect_inline_textboxes(&col.blocks, page_index, next_group, out);
    }
    for blk in page.footnotes.iter().chain(page.endnotes.iter()) {
        if let BlockBox::Paragraph(p) = blk {
            collect_para_inline_textboxes(p.as_ref(), page_index, next_group, out);
        }
    }
    for hf in page.headers.iter().chain(page.footers.iter()) {
        collect_inline_textboxes(&hf.blocks, page_index, next_group, out);
    }
    for anc in page.floating_anchors.iter() {
        if let Some(d) = anc.drawing.as_deref()
            && !d.textbox_blocks.is_empty()
        {
            let grp = *next_group;
            *next_group += 1;
            collect_story_paragraphs(
                &d.textbox_blocks,
                StoryZone::FloatingTextbox,
                grp,
                page_index,
                out,
            );
            collect_inline_textboxes(&d.textbox_blocks, page_index, next_group, out);
        }
    }
}

pub(super) fn collect_inline_textboxes<'a>(
    blocks: &'a [BlockBox],
    page_index: usize,
    next_group: &mut usize,
    out: &mut Vec<RawStoryPara<'a>>,
) {
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                collect_para_inline_textboxes(p.as_ref(), page_index, next_group, out);
            }
            BlockBox::Table(t) => {
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_inline_textboxes(&cell.blocks, page_index, next_group, out);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn collect_para_inline_textboxes<'a>(
    p: &'a ParagraphBox,
    page_index: usize,
    next_group: &mut usize,
    out: &mut Vec<RawStoryPara<'a>>,
) {
    for line in p.lines.iter() {
        for sp in line.spacers.iter() {
            if let InlineSpacerKind::InlineDrawing(Some(d)) = &sp.kind
                && !d.textbox_blocks.is_empty()
            {
                let grp = *next_group;
                *next_group += 1;
                collect_story_paragraphs(
                    &d.textbox_blocks,
                    StoryZone::FloatingTextbox,
                    grp,
                    page_index,
                    out,
                );
                collect_inline_textboxes(&d.textbox_blocks, page_index, next_group, out);
            }
        }
    }
}

pub(super) fn find_para_order(
    entries: &[ReadingParaEntry<'_>],
    pos: &CaretPosition,
) -> Option<(usize, u32, StoryZone, usize)> {
    entries
        .iter()
        .find(|e| e.para.part_id == pos.part_id && e.para.paragraph_id == pos.paragraph_id)
        .map(|e| (e.order, e.para.utf16_len, e.zone, e.story_group))
}

pub(super) fn append_para_selection_rects(
    page_index: usize,
    p: &ParagraphBox,
    sel_s: u32,
    sel_e: u32,
    emit_para_break_mark: bool,
    out: &mut Vec<SelectionRect>,
) {
    if p.lines.is_empty() {
        if emit_para_break_mark || sel_s < sel_e {
            let h = p.empty_line_height_pt.max(1.0);
            if p.vertical_mode.is_vertical_flow() {
                let y = p.empty_baseline_y_pt;
                let (y0, y1) = if p.vertical_mode.flows_bottom_to_top() {
                    (
                        (y - 4.0).max(p.content_rect.y0),
                        y.max(p.content_rect.y0 + 4.0),
                    )
                } else {
                    (y, y + 4.0)
                };
                out.push(SelectionRect {
                    page_index,
                    rect: Rect::new(p.content_rect.x0, y0, p.content_rect.x0 + h, y1),
                });
            } else {
                let x0 = p.empty_caret_x_pt;
                out.push(SelectionRect {
                    page_index,
                    rect: Rect::new(x0, p.content_rect.y0, x0 + 4.0, p.content_rect.y0 + h),
                });
            }
        }
        return;
    }

    let line_count = p.lines.len();
    for (line_idx, line) in p.lines.iter().enumerate() {
        if line.vertical_mode.is_vertical_flow() {
            append_vertical_line_selection_rects(
                page_index,
                p,
                line,
                sel_s,
                sel_e,
                emit_para_break_mark && line_idx + 1 == line_count,
                out,
            );
            continue;
        }
        let mut x_intervals = collect_line_raw_x_intervals(line, sel_s, sel_e);

        if x_intervals.is_empty()
            && emit_para_break_mark
            && line_idx + 1 == line_count
            && line.utf16_end >= sel_s
            && line.utf16_start <= sel_e
        {
            let x0 = if line.runs.is_empty() && line.spacers.is_empty() {
                p.empty_caret_x_pt
            } else if p.is_rtl {
                line.rect.x0 - 4.0
            } else {
                line.rect.x1
            };
            x_intervals.push((x0, x0 + 4.0));
        }

        if x_intervals.is_empty() {
            continue;
        }
        for (x0, x1) in merge_x_intervals(x_intervals) {
            out.push(SelectionRect {
                page_index,
                rect: Rect::new(x0, line.rect.y0, x1, line.rect.y1),
            });
        }
    }
}

/// Computes merged visual `[x0, x1]` intervals covering `[sel_s, sel_e)` on `line`.
pub(crate) fn line_x_intervals_for_utf16_range(
    line: &LineBox,
    sel_s: u32,
    sel_e: u32,
) -> Vec<(f64, f64)> {
    if sel_s >= sel_e {
        return Vec::new();
    }
    let x_intervals = collect_line_raw_x_intervals(line, sel_s, sel_e);
    if x_intervals.is_empty() {
        return Vec::new();
    }
    merge_x_intervals(x_intervals)
}

pub(super) fn collect_line_raw_x_intervals(
    line: &LineBox,
    sel_s: u32,
    sel_e: u32,
) -> Vec<(f64, f64)> {
    let mut x_intervals: Vec<(f64, f64)> = Vec::new();
    for sp in line.spacers.iter().filter(|s| is_visible_spacer(s)) {
        let sp_end = sp.utf16_start.saturating_add(sp.utf16_len);
        let ov_s = sel_s.max(sp.utf16_start);
        let ov_e = sel_e.min(sp_end);
        if ov_s < ov_e && sp.width_pt > 0.0 {
            x_intervals.push((sp.x_pt, sp.x_pt + sp.width_pt));
        }
    }
    for run in line.runs.iter().filter(|r| is_editable_run(r)) {
        let r_end = run.utf16_start.saturating_add(run.utf16_len);
        let ov_s = sel_s.max(run.utf16_start);
        let ov_e = sel_e.min(r_end);
        if ov_s < ov_e {
            let xa = caret_x_in_run(run, ov_s);
            let xb = caret_x_in_run(run, ov_e);
            let lo = xa.min(xb);
            let hi = xa.max(xb);
            if hi > lo + 1e-6 {
                x_intervals.push((lo, hi));
            }
        }
    }
    x_intervals
}

pub(super) fn append_vertical_line_selection_rects(
    page_index: usize,
    p: &ParagraphBox,
    line: &LineBox,
    sel_s: u32,
    sel_e: u32,
    emit_para_break_mark: bool,
    out: &mut Vec<SelectionRect>,
) {
    let btt = line.vertical_mode.flows_bottom_to_top();
    let mut y_intervals: Vec<(f64, f64)> = Vec::new();
    for sp in line.spacers.iter().filter(|s| is_visible_spacer(s)) {
        let sp_end = sp.utf16_start.saturating_add(sp.utf16_len);
        let ov_s = sel_s.max(sp.utf16_start);
        let ov_e = sel_e.min(sp_end);
        if ov_s < ov_e && sp.width_pt > 0.0 {
            y_intervals.push((sp.y_pt, sp.y_pt + sp.width_pt));
        }
    }
    for run in line.runs.iter().filter(|r| is_editable_run(r)) {
        let r_end = run.utf16_start.saturating_add(run.utf16_len);
        let ov_s = sel_s.max(run.utf16_start);
        let ov_e = sel_e.min(r_end);
        if ov_s < ov_e {
            let ya = caret_y_in_vertical_run(run, ov_s, btt);
            let yb = caret_y_in_vertical_run(run, ov_e, btt);
            let lo = ya.min(yb);
            let hi = ya.max(yb);
            if hi > lo + 1e-6 {
                y_intervals.push((lo, hi));
            }
        }
    }
    if y_intervals.is_empty()
        && emit_para_break_mark
        && line.utf16_end >= sel_s
        && line.utf16_start <= sel_e
    {
        let y0 = if line.runs.is_empty() && line.spacers.is_empty() {
            p.empty_baseline_y_pt
        } else if btt {
            (line.rect.y0 - 4.0).max(0.0)
        } else {
            line.rect.y1
        };
        y_intervals.push((y0, y0 + 4.0));
    }
    for (y0, y1) in merge_x_intervals(y_intervals) {
        out.push(SelectionRect {
            page_index,
            rect: Rect::new(line.rect.x0, y0, line.rect.x1, y1),
        });
    }
}

pub(super) fn merge_x_intervals(mut x_intervals: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    x_intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged: Vec<(f64, f64)> = Vec::with_capacity(x_intervals.len());
    for (lo, hi) in x_intervals {
        if let Some(last) = merged.last_mut()
            && lo <= last.1 + 0.5
        {
            last.1 = last.1.max(hi);
        } else {
            merged.push((lo, hi));
        }
    }
    merged
}
