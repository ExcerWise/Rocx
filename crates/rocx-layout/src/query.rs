//! Hit-testing, caret geometry, and selection rectangle queries over laid-out pages.

use std::collections::BTreeMap;

use kurbo::{Point, Rect};
use rocx_contracts::{NodeId, PartId};

use crate::model::{
    BlockBox, DocumentLayout, InlineSpacerBox, InlineSpacerKind, LineBox, PageLayout, ParagraphBox,
    PositionedRun, PositionedRunKind,
};

/// Logical caret location inside an OOXML story part and paragraph (`UTF-16` code-unit offset).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaretPosition {
    /// Owning OPC part (`word/document.xml`, `word/header1.xml`, `word/footnotes.xml`, ...).
    pub part_id: PartId,
    /// Canonical `NodeId` of the target `<w:p>` element.
    pub paragraph_id: NodeId,
    /// Logical UTF-16 code-unit offset inside the final-markup projection (`0..=utf16_len`).
    pub utf16_offset: u32,
}

/// Visual caret geometry in page-point coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaretRect {
    /// Zero-based page index inside [`DocumentLayout::pages`].
    pub page_index: usize,
    /// Horizontal caret origin in page points.
    pub x_pt: f64,
    /// Top Y coordinate of the caret line in page points.
    pub top_pt: f64,
    /// Convenience alias preserved for callers reading `y_pt` (equals `top_pt`).
    pub y_pt: f64,
    /// Vertical caret height in page points (`1.0` for horizontal bars on vertical lines).
    pub height_pt: f64,
    /// Horizontal caret width in page points (`1.0` for vertical bars, column width for horizontal bars on vertical lines).
    pub width_pt: f64,
    /// Effective BiDi visual direction at the caret (`true` = RTL).
    pub is_rtl: bool,
    /// True when the caret renders horizontally across a vertical text column.
    pub is_vertical: bool,
}

impl CaretRect {
    const fn new(page_index: usize, x_pt: f64, y_pt: f64, height_pt: f64, is_rtl: bool) -> Self {
        Self {
            page_index,
            x_pt,
            top_pt: y_pt,
            y_pt,
            height_pt,
            width_pt: 1.0,
            is_rtl,
            is_vertical: false,
        }
    }

    const fn new_vertical(
        page_index: usize,
        x_pt: f64,
        y_pt: f64,
        col_width_pt: f64,
        is_rtl: bool,
    ) -> Self {
        Self {
            page_index,
            x_pt,
            top_pt: y_pt,
            y_pt,
            height_pt: 1.0,
            width_pt: if col_width_pt > 1.0 { col_width_pt } else { 1.0 },
            is_rtl,
            is_vertical: true,
        }
    }
}

/// Semantic kind of target hit by a pointer coordinate query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitTargetKind {
    /// Ordinary text or field result run.
    Text,
    /// Inline DrawingML picture/shape or OMML equation spacer.
    InlineDrawing,
    /// Footnote or endnote reference mark spacer.
    NoteReference,
    /// Inline or legacy Structured Document Tag control (`w:sdt` / `w:ffData`).
    ContentControl,
}

/// Page-layer filter controlling which furniture/body zones [`hit_test`] inspects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HitTestScope {
    /// Body flow columns (including nested tables and body textboxes), skipping header/footer/note furniture.
    #[default]
    Body,
    /// Page headers and footers only.
    HeaderFooter,
    /// Page footnotes and endnotes only.
    Notes,
    /// All page layers (Body, then Notes, then HeaderFooter).
    All,
}

/// Pointer hit-test resolution result.
#[derive(Debug, Clone, PartialEq)]
pub struct HitTestResult {
    /// Resolved logical caret position (`UTF-16` code-unit offset).
    pub position: CaretPosition,
    /// `true` when the pointer fell on the trailing half of the hit glyph or inline spacer.
    pub trailing: bool,
    /// Semantic kind of inline target at the pointer location.
    pub target_kind: HitTargetKind,
}

/// Single contiguous selection highlight rectangle on a page in page-point coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SelectionRect {
    /// Zero-based page index.
    pub page_index: usize,
    /// Selection rectangle in page points.
    pub rect: Rect,
}

#[derive(Clone, Copy)]
struct FragRef<'a> {
    page_index: usize,
    para: &'a ParagraphBox,
}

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

fn collect_matching_frags_in_page<'a>(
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

fn collect_matching_frags_in_blocks<'a>(
    blocks: &'a [BlockBox],
    page_index: usize,
    pos: &CaretPosition,
    out: &mut Vec<FragRef<'a>>,
) {
    for blk in blocks {
        collect_matching_frags_in_block(blk, page_index, pos, out);
    }
}

fn collect_matching_frags_in_block<'a>(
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

fn select_line_for_offset<'a>(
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

fn line_has_editable_content(line: &LineBox) -> bool {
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

fn line_has_non_note_run_at_start(line: &LineBox, offset: u32) -> bool {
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

fn nearest_line_caret(line: &LineBox, offset: u32, default_rtl: bool) -> (f64, bool) {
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

const fn logical_dist(offset: u32, start: u32, end: u32) -> u32 {
    if offset < start {
        start - offset
    } else {
        offset.saturating_sub(end)
    }
}

const fn is_editable_run(run: &PositionedRun) -> bool {
    !matches!(
        run.kind,
        PositionedRunKind::ListMarker
            | PositionedRunKind::Hidden
            | PositionedRunKind::SyntheticHyphen
    ) && run.utf16_len > 0
}

const fn is_visible_spacer(sp: &InlineSpacerBox) -> bool {
    !matches!(sp.kind, InlineSpacerKind::Hidden) && sp.utf16_len > 0
}

fn caret_x_in_spacer(sp: &InlineSpacerBox, offset: u32) -> f64 {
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

struct VisualCluster {
    utf16_start: u32,
    utf16_len: u32,
    x0: f64,
    x1: f64,
}

fn collect_run_clusters(run: &PositionedRun) -> Vec<VisualCluster> {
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

fn collect_vertical_run_clusters(run: &PositionedRun, btt: bool) -> Vec<VisualCluster> {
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

fn caret_y_in_vertical_run(run: &PositionedRun, offset: u32, btt: bool) -> f64 {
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
            let t =
                ((offset - cl.utf16_start) as f64 / cl.utf16_len.max(1) as f64).clamp(0.0, 1.0);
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

fn caret_y_and_dir_on_vertical_line(p: &ParagraphBox, line: &LineBox, offset: u32) -> (f64, bool) {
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
            let t = ((offset - sp.utf16_start) as f64 / sp.utf16_len.max(1) as f64)
                .clamp(0.0, 1.0);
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

fn caret_x_in_run(run: &PositionedRun, offset: u32) -> f64 {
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

fn hit_test_body_exact(page: &PageLayout, point: Point) -> Option<HitTestResult> {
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

fn point_in_hf_or_notes_furniture(page: &PageLayout, point: Point) -> bool {
    page.headers.iter().any(|h| h.rect.contains(point))
        || page.footers.iter().any(|f| f.rect.contains(point))
        || page.footnotes.iter().any(|n| n.rect().contains(point))
        || page.endnotes.iter().any(|n| n.rect().contains(point))
}

fn hit_test_body(page: &PageLayout, point: Point) -> Option<HitTestResult> {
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

fn hit_test_hf(page: &PageLayout, point: Point) -> Option<HitTestResult> {
    for hf in page.headers.iter().chain(page.footers.iter()) {
        if hf.rect.contains(point)
            && let Some(res) = hit_test_block_slice_exact_or_nearest(&hf.blocks, point)
        {
            return Some(res);
        }
    }
    None
}

fn hit_test_notes(page: &PageLayout, point: Point) -> Option<HitTestResult> {
    for blk in page.footnotes.iter().chain(page.endnotes.iter()) {
        if blk.rect().contains(point)
            && let Some(res) = hit_test_block_exact(blk, point)
        {
            return Some(res);
        }
    }
    None
}

fn hit_test_nearest_in_page(page: &PageLayout, point: Point) -> Option<HitTestResult> {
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

fn hit_test_block_slice_exact(blocks: &[BlockBox], point: Point) -> Option<HitTestResult> {
    for blk in blocks {
        if blk.rect().contains(point)
            && let Some(res) = hit_test_block_exact(blk, point)
        {
            return Some(res);
        }
    }
    None
}

fn hit_test_block_slice_exact_or_nearest(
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

fn hit_test_block_exact(blk: &BlockBox, point: Point) -> Option<HitTestResult> {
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

fn collect_all_paragraphs_from_blocks<'a>(blocks: &'a [BlockBox], out: &mut Vec<&'a ParagraphBox>) {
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

fn pick_nearest_paragraph<'a>(
    paras: &[&'a ParagraphBox],
    point: Point,
) -> Option<&'a ParagraphBox> {
    paras.iter().copied().min_by(|a, b| {
        let da = rect_distance_sq(a.content_rect, point);
        let db = rect_distance_sq(b.content_rect, point);
        da.total_cmp(&db)
    })
}

fn rect_distance_sq(r: Rect, pt: Point) -> f64 {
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

fn hit_test_vertical_run(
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

fn vertical_run_y_span(run: &PositionedRun, btt: bool) -> (f64, f64) {
    if btt {
        (run.baseline_y_pt - run.width_pt, run.baseline_y_pt)
    } else {
        (run.baseline_y_pt, run.baseline_y_pt + run.width_pt)
    }
}

fn direct_hit_spacer(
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

fn hit_test_vertical_line(p: &ParagraphBox, line: &LineBox, point: Point) -> HitTestResult {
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
    if let Some(exact) = line
        .runs
        .iter()
        .filter(|r| is_editable_run(r))
        .find(|r| {
            let (y0, y1) = vertical_run_y_span(r, btt);
            point.y >= y0 && point.y <= y1
        })
    {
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

fn hit_test_paragraph(p: &ParagraphBox, point: Point) -> HitTestResult {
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

fn horizontal_dist(x0: f64, x1: f64, x: f64) -> f64 {
    if x < x0 {
        x0 - x
    } else if x > x1 {
        x - x1
    } else {
        0.0
    }
}

fn pick_run_on_line(line: &LineBox, x: f64) -> Option<&PositionedRun> {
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

fn hit_test_spacer(p: &ParagraphBox, sp: &InlineSpacerBox, x: f64) -> HitTestResult {
    hit_test_spacer_on_axis(p, sp, x, false, false)
}

fn hit_test_spacer_on_axis(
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

fn run_target_kind(p: &ParagraphBox, run: &PositionedRun, offset: u32) -> HitTargetKind {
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

fn hit_test_run(p: &ParagraphBox, run: &PositionedRun, x: f64) -> HitTestResult {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StoryZone {
    Body,
    Footnotes,
    Endnotes,
    HeaderFooter,
    FloatingTextbox,
}

struct ReadingParaEntry<'a> {
    zone: StoryZone,
    story_group: usize,
    order: usize,
    page_index: usize,
    is_final_frag: bool,
    para: &'a ParagraphBox,
}

struct RawStoryPara<'a> {
    zone: StoryZone,
    story_group: usize,
    page_index: usize,
    para: &'a ParagraphBox,
}

fn collect_reading_order_paragraphs<'a>(layout: &'a DocumentLayout) -> Vec<ReadingParaEntry<'a>> {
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

fn collect_story_paragraphs<'a>(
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

fn collect_page_textbox_paragraphs<'a>(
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

fn collect_inline_textboxes<'a>(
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

fn collect_para_inline_textboxes<'a>(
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

fn find_para_order(
    entries: &[ReadingParaEntry<'_>],
    pos: &CaretPosition,
) -> Option<(usize, u32, StoryZone, usize)> {
    entries
        .iter()
        .find(|e| e.para.part_id == pos.part_id && e.para.paragraph_id == pos.paragraph_id)
        .map(|e| (e.order, e.para.utf16_len, e.zone, e.story_group))
}

fn append_para_selection_rects(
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
                    ((y - 4.0).max(p.content_rect.y0), y.max(p.content_rect.y0 + 4.0))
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

fn collect_line_raw_x_intervals(line: &LineBox, sel_s: u32, sel_e: u32) -> Vec<(f64, f64)> {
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

fn append_vertical_line_selection_rects(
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

fn merge_x_intervals(mut x_intervals: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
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

#[cfg(test)]
mod tests {
    use kurbo::Point;
    use rocx_contracts::{NodeId, PartId};
    use rocx_store::{
        CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, WML_NS,
    };

    use super::{CaretPosition, HitTestScope, caret_at, hit_test, selection_rects};
    use crate::line_break::{LayoutOptions, layout_document_full};
    use crate::tests::{ExtraTestPart, build_test_pkg_extra, bundled_measurer, collect_paragraphs};

    #[test]
    fn hit_test_caret_and_selection_cover_zones_tables_rtl_and_edge_clamping() {
        let header_xml = format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>HdrTitle</w:t></w:r></w:p></w:hdr>"#
        );
        let footnotes_xml = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>FootNoteBody</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
                <w:p><w:r><w:t>First line</w:t></w:r></w:p>
                <w:p><w:pPr><w:bidi/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>שלום</w:t></w:r></w:p>
                <w:p/>
                <w:tbl><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>CellText</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:sectPr><w:headerReference w:type="default" r:id="rIdHdr"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg_extra(
            &doc,
            &styles,
            &settings,
            None,
            None,
            &[
                ExtraTestPart {
                    part_path: "word/header1.xml",
                    content_type: CONTENT_TYPE_HEADER,
                    rel_id: "rIdHdr",
                    rel_type: REL_TYPE_HEADER,
                    target: "header1.xml",
                    xml: &header_xml,
                },
                ExtraTestPart {
                    part_path: "word/footnotes.xml",
                    content_type: CONTENT_TYPE_FOOTNOTES,
                    rel_id: "rIdFn",
                    rel_type: REL_TYPE_FOOTNOTES,
                    target: "footnotes.xml",
                    xml: &footnotes_xml,
                },
            ],
        );
        let measurer = bundled_measurer();
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        let paras = collect_paragraphs(&layout, 0);
        let p0 = paras[0];
        let p_rtl = paras[1];
        let p_empty = paras[2];

        let pos_start = CaretPosition {
            part_id: p0.part_id.clone(),
            paragraph_id: p0.paragraph_id,
            utf16_offset: 0,
        };
        let pos_clamped = CaretPosition {
            part_id: p0.part_id.clone(),
            paragraph_id: p0.paragraph_id,
            utf16_offset: 999,
        };
        let c0 = caret_at(&layout, &pos_start).expect("start caret");
        let c1 = caret_at(&layout, &pos_clamped).expect("clamped end caret");
        assert!(c1.x_pt > c0.x_pt);

        let c_empty = caret_at(
            &layout,
            &CaretPosition {
                part_id: p_empty.part_id.clone(),
                paragraph_id: p_empty.paragraph_id,
                utf16_offset: 0,
            },
        )
        .expect("empty para caret");
        assert!(c_empty.height_pt > 0.0);

        let c_rtl = caret_at(
            &layout,
            &CaretPosition {
                part_id: p_rtl.part_id.clone(),
                paragraph_id: p_rtl.paragraph_id,
                utf16_offset: 1,
            },
        )
        .expect("rtl caret");
        assert!(c_rtl.is_rtl);

        assert!(
            caret_at(
                &layout,
                &CaretPosition {
                    part_id: PartId::new("word/document.xml").expect("part"),
                    paragraph_id: NodeId(999_999),
                    utf16_offset: 0,
                }
            )
            .is_none()
        );

        assert!(hit_test(&layout, 99, Point::new(100.0, 100.0), HitTestScope::Body).is_none());
        let hdr = &layout.pages[0].headers[0];
        let hit_hdr = hit_test(&layout, 0, hdr.rect.center(), HitTestScope::HeaderFooter)
            .expect("header hit");
        assert_eq!(hit_hdr.position.part_id, hdr.part_id);
        assert!(hit_test(&layout, 0, hdr.rect.center(), HitTestScope::Notes).is_none());
        let fn_blk = match &layout.pages[0].footnotes[0] {
            crate::model::BlockBox::Paragraph(p) => p,
            _ => panic!("expected fn para"),
        };
        let hit_fn =
            hit_test(&layout, 0, fn_blk.rect.center(), HitTestScope::Notes).expect("footnote hit");
        assert_eq!(hit_fn.position.paragraph_id, fn_blk.paragraph_id);
        assert!(hit_test(&layout, 0, Point::new(10.0, 10.0), HitTestScope::All).is_some());

        let fwd = selection_rects(&layout, &pos_start, &pos_clamped);
        let rev = selection_rects(&layout, &pos_clamped, &pos_start);
        assert_eq!(fwd, rev);
        assert!(!fwd.is_empty());
        assert!(selection_rects(&layout, &pos_start, &pos_start).is_empty());

        let hdr_pos = CaretPosition {
            part_id: hdr.part_id.clone(),
            paragraph_id: hit_hdr.position.paragraph_id,
            utf16_offset: 0,
        };
        assert!(selection_rects(&layout, &pos_start, &hdr_pos).is_empty());
        assert!(layout.has_tables());
        assert_eq!(
            layout.page_indices_for_paragraph(pos_start.paragraph_id),
            &[0]
        );
        assert!(
            layout
                .page_indices_for_paragraph(NodeId(999_999))
                .is_empty()
        );
    }
}
