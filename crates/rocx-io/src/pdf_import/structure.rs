//! Reading-order, column, paragraph, heading, and image reconstruction from extracted PDF primitives.

use std::collections::BTreeMap;

use rocx_contracts::{ImportWarning, ImportWarningKind};
use rocx_paint_ir::Rgba8;

use crate::pdf_import::collector::{ExtractedGlyphSpan, ExtractedPage};
use crate::pdf_import::tables::{
    BORDERLESS_ALIGN_TOL_PT, detect_ruled_tables, detect_whitespace_tables_in_lines,
};
use crate::{CancellationToken, IoError};

const MAX_XY_CUT_DEPTH: usize = 16;
const MIN_COLUMN_GUTTER_PT: f64 = 14.0;
const BASELINE_CLUSTER_RATIO: f64 = 0.35;
const WORD_SPACE_GAP_RATIO: f64 = 0.22;
const MAX_HEADING_CHARS: usize = 240;
const MAX_HEADING_LINES: usize = 3;

/// Styled inline text run inside a reconstructed paragraph.
#[derive(Debug, Clone, PartialEq)]
pub struct DocRun {
    /// UTF-8 run text.
    pub text: String,
    /// Normalized font family name.
    pub font_family: String,
    /// Font size in points.
    pub font_size_pt: f64,
    /// Bold flag.
    pub bold: bool,
    /// Italic flag.
    pub italic: bool,
    /// sRGB color.
    pub color: Rgba8,
}

/// Reconstructed logical paragraph block.
#[derive(Debug, Clone, PartialEq)]
pub struct DocParagraph {
    /// Word heading level (`1..=6`) when classified as a heading.
    pub heading_level: Option<u8>,
    /// Ordered inline runs.
    pub runs: Vec<DocRun>,
    /// Optional paragraph alignment (`"center"` or `"right"`).
    pub align: Option<&'static str>,
    /// Left indent in points relative to page margin.
    pub indent_left_pt: f64,
    /// Approximate spacing after paragraph in points.
    pub space_after_pt: f64,
}

/// Reconstructed embedded raster image block.
#[derive(Debug, Clone, PartialEq)]
pub struct DocImage {
    /// Placed width on page in points.
    pub width_pt: f64,
    /// Placed height on page in points.
    pub height_pt: f64,
    /// Decoded pixel width.
    pub width_px: u32,
    /// Decoded pixel height.
    pub height_px: u32,
    /// Encoded PNG bytes.
    pub png_bytes: Vec<u8>,
}

/// Vertical merge role of a reconstructed table cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocTableVMerge {
    /// First row of a vertical merge (`<w:vMerge w:val="restart"/>`).
    Restart,
    /// Continuation row of a vertical merge (`<w:vMerge/>`).
    Continue,
}

/// Reconstructed cell inside a [`DocTableRow`].
#[derive(Debug, Clone, PartialEq)]
pub struct DocTableCell {
    /// Horizontal span in grid columns (`>= 1`).
    pub col_span: usize,
    /// Vertical merge role when part of a vertical span.
    pub v_merge: Option<DocTableVMerge>,
    /// Ordered paragraphs inside the cell (empty for `Continue` cells).
    pub paragraphs: Vec<DocParagraph>,
}

/// Reconstructed row inside a [`DocTable`].
#[derive(Debug, Clone, PartialEq)]
pub struct DocTableRow {
    /// Ordered cells covering every grid column.
    pub cells: Vec<DocTableCell>,
}

/// Reconstructed line-ruled or whitespace-aligned table block.
#[derive(Debug, Clone, PartialEq)]
pub struct DocTable {
    /// `true` when reconstructed from intersecting PDF rules (`single` borders).
    pub ruled: bool,
    /// Dominant border color when `ruled` is `true`.
    pub border_color: Rgba8,
    /// Ordered column widths in page points.
    pub col_widths_pt: Vec<f64>,
    /// Ordered rows.
    pub rows: Vec<DocTableRow>,
}

/// Logical document block emitted by structural reconstruction.
#[derive(Debug, Clone, PartialEq)]
pub enum DocBlock {
    /// Text paragraph or heading.
    Paragraph(DocParagraph),
    /// Embedded raster image.
    Image(DocImage),
    /// Reconstructed table.
    Table(DocTable),
}

/// Reconstructed document model ready for OOXML packaging.
#[derive(Debug, Clone)]
pub struct StructuredDocument {
    /// First page width in points (fallback US Letter `612.0`).
    pub page_width_pt: f64,
    /// First page height in points (fallback US Letter `792.0`).
    pub page_height_pt: f64,
    /// Ordered blocks across all pages.
    pub blocks: Vec<DocBlock>,
    /// Non-fatal diagnostics (including no-OCR warnings on scanned/image-only pages).
    pub warnings: Vec<ImportWarning>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct IndexedSpan<'a> {
    pub(crate) orig_idx: usize,
    pub(crate) span: &'a ExtractedGlyphSpan,
}

#[derive(Debug, Clone)]
pub(crate) struct LineChunk {
    pub(crate) x0: f64,
    pub(crate) y0: f64,
    pub(crate) x1: f64,
    pub(crate) y1: f64,
    pub(crate) baseline_y: f64,
    pub(crate) dominant_font_size: f64,
    pub(crate) runs: Vec<DocRun>,
    pub(crate) orig_indices: Vec<usize>,
}

#[derive(Debug, Clone)]
pub(crate) struct BaselineLine {
    pub(crate) x0: f64,
    pub(crate) y0: f64,
    pub(crate) x1: f64,
    pub(crate) y1: f64,
    pub(crate) baseline_y: f64,
    pub(crate) dominant_font_size: f64,
    pub(crate) chunks: Vec<LineChunk>,
}

#[derive(Debug, Clone)]
struct RegionBox {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

#[derive(Debug, Clone)]
enum PageRegionKind {
    Lines(RegionLines),
    Table(DocTable),
}

#[derive(Debug, Clone)]
struct PageRegionOutput {
    bounds: RegionBox,
    kind: PageRegionKind,
}

#[derive(Debug, Clone)]
struct TextLine {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    baseline_y: f64,
    dominant_font_size: f64,
    first_word_width: f64,
    all_bold: bool,
    char_count: usize,
    runs: Vec<DocRun>,
}

#[derive(Debug, Clone)]
struct RegionLines {
    x0: f64,
    x1: f64,
    lines: Vec<TextLine>,
}

#[derive(Debug, Clone)]
struct PendingParagraph {
    y0: f64,
    x0: f64,
    x1: f64,
    line_count: usize,
    dominant_font_size: f64,
    char_count: usize,
    all_bold: bool,
    text_preview: String,
    runs: Vec<DocRun>,
    align: Option<&'static str>,
    space_after_pt: f64,
}

#[derive(Debug, Clone)]
struct PositionedBlock {
    page_index: usize,
    region_idx: usize,
    y0: f64,
    x0: f64,
    block: PendingBlockKind,
}

#[derive(Debug, Clone)]
enum PendingBlockKind {
    Paragraph(PendingParagraph),
    Image(DocImage),
    Table(DocTable),
}

/// Reconstructs reading-order paragraphs, headings, and image blocks from extracted PDF pages.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] if `cancel` is triggered during processing.
pub fn reconstruct_document(
    pages: &[ExtractedPage],
    cancel: &CancellationToken,
) -> Result<StructuredDocument, IoError> {
    let page_width_pt = pages.first().map_or(612.0, |p| p.width_pt);
    let page_height_pt = pages.first().map_or(792.0, |p| p.height_pt);
    let body_font_size = compute_body_font_size(pages);
    let mut warnings = Vec::new();
    let mut positioned = Vec::new();

    for page in pages {
        cancel.check()?;
        collect_page_blocks(page, body_font_size, cancel, &mut warnings, &mut positioned)?;
    }

    positioned.sort_by(|a, b| {
        a.page_index
            .cmp(&b.page_index)
            .then_with(|| a.region_idx.cmp(&b.region_idx))
            .then_with(|| a.y0.total_cmp(&b.y0))
            .then_with(|| a.x0.total_cmp(&b.x0))
    });

    let heading_tiers = collect_heading_tiers(&positioned, body_font_size);
    let mut blocks = Vec::with_capacity(positioned.len());
    for item in positioned {
        cancel.check()?;
        match item.block {
            PendingBlockKind::Paragraph(para) => {
                let heading_level = classify_heading(&para, body_font_size, &heading_tiers);
                blocks.push(DocBlock::Paragraph(DocParagraph {
                    heading_level,
                    runs: para.runs,
                    align: para.align,
                    indent_left_pt: 0.0,
                    space_after_pt: para.space_after_pt,
                }));
            }
            PendingBlockKind::Image(img) => {
                blocks.push(DocBlock::Image(img));
            }
            PendingBlockKind::Table(table) => {
                blocks.push(DocBlock::Table(table));
            }
        }
    }

    Ok(StructuredDocument {
        page_width_pt,
        page_height_pt,
        blocks,
        warnings,
    })
}

fn collect_page_blocks(
    page: &ExtractedPage,
    body_font_size: f64,
    cancel: &CancellationToken,
    warnings: &mut Vec<ImportWarning>,
    out: &mut Vec<PositionedBlock>,
) -> Result<(), IoError> {
    let has_text = page
        .spans
        .iter()
        .any(|s| s.text.chars().any(|c| !c.is_whitespace()));

    if !page.images.is_empty() && !has_text {
        warnings.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: Some("word/document.xml".to_owned()),
            message: format!(
                "page {}: OCR is disabled; scanned/image-only page preserved as embedded image",
                page.page_index + 1
            ),
        });
    }

    let (ruled_tables, consumed_spans) = detect_ruled_tables(page, cancel, warnings)?;
    let remaining_spans: Vec<IndexedSpan<'_>> = page
        .spans
        .iter()
        .enumerate()
        .filter(|(idx, s)| {
            !consumed_spans.get(*idx).copied().unwrap_or(false)
                && s.text.chars().any(|c| !c.is_whitespace())
        })
        .map(|(orig_idx, span)| IndexedSpan { orig_idx, span })
        .collect();

    let regions = build_page_regions(
        &remaining_spans,
        page.width_pt,
        page.height_pt,
        body_font_size,
        cancel,
        warnings,
    )?;

    let region_boxes: Vec<RegionBox> = regions.iter().map(|r| r.bounds.clone()).collect();
    for (region_idx, region) in regions.into_iter().enumerate() {
        match region.kind {
            PageRegionKind::Lines(line_reg) => {
                let mut paras = merge_region_lines_into_paragraphs(page.width_pt, &line_reg);
                for para in paras.drain(..) {
                    let y0 = para.y0;
                    let x0 = para.x0;
                    out.push(PositionedBlock {
                        page_index: page.page_index,
                        region_idx,
                        y0,
                        x0,
                        block: PendingBlockKind::Paragraph(para),
                    });
                }
            }
            PageRegionKind::Table(table) => {
                out.push(PositionedBlock {
                    page_index: page.page_index,
                    region_idx,
                    y0: region.bounds.y0,
                    x0: region.bounds.x0,
                    block: PendingBlockKind::Table(table),
                });
            }
        }
    }

    for rt in ruled_tables {
        let region_idx = assign_box_region(rt.x0, rt.y0, rt.x1, rt.y1, &region_boxes);
        out.push(PositionedBlock {
            page_index: page.page_index,
            region_idx,
            y0: rt.y0,
            x0: rt.x0,
            block: PendingBlockKind::Table(rt.table),
        });
    }

    for img in &page.images {
        let region_idx = assign_box_region(img.x0, img.y0, img.x1, img.y1, &region_boxes);
        out.push(PositionedBlock {
            page_index: page.page_index,
            region_idx,
            y0: img.y0,
            x0: img.x0,
            block: PendingBlockKind::Image(DocImage {
                width_pt: (img.x1 - img.x0).max(1.0),
                height_pt: (img.y1 - img.y0).max(1.0),
                width_px: img.width_px,
                height_px: img.height_px,
                png_bytes: img.png_bytes.clone(),
            }),
        });
    }

    Ok(())
}

fn assign_box_region(x0: f64, y0: f64, x1: f64, y1: f64, regions: &[RegionBox]) -> usize {
    if regions.is_empty() {
        return 0;
    }
    let cx = 0.5 * (x0 + x1);

    // 1. Prefer a horizontally aligned region with strict vertical overlap (largest overlap wins).
    let mut best_overlap: Option<(usize, f64)> = None;
    for (idx, r) in regions.iter().enumerate() {
        let in_x = cx >= r.x0 - 24.0 && cx <= r.x1 + 24.0;
        if in_x && y0 <= r.y1 + 2.0 && y1 >= r.y0 - 2.0 {
            let ov = (y1.min(r.y1) - y0.max(r.y0)).max(0.0);
            if best_overlap.is_none_or(|(_, best_ov)| ov > best_ov) {
                best_overlap = Some((idx, ov));
            }
        }
    }
    if let Some((idx, _)) = best_overlap {
        return idx;
    }

    // 2. Otherwise allow up to 36pt vertical proximity only if no intervening region sits between
    //    `r` and the box, picking the vertically closest region.
    let mut best_near: Option<(usize, f64)> = None;
    for (idx, r) in regions.iter().enumerate() {
        let in_x = cx >= r.x0 - 24.0 && cx <= r.x1 + 24.0;
        let in_y = y0 <= r.y1 + 36.0 && y1 >= r.y0 - 36.0;
        if !in_x || !in_y {
            continue;
        }
        let blocked_below = y0 > r.y1 + 2.0
            && regions[idx + 1..]
                .iter()
                .any(|rm| rm.y0 >= r.y1 - 2.0 && rm.y0 < y0);
        if blocked_below {
            continue;
        }
        let gap = (y0 - r.y1).max(r.y0 - y1).max(0.0);
        if best_near.is_none_or(|(_, best_gap)| gap < best_gap) {
            best_near = Some((idx, gap));
        }
    }
    if let Some((idx, _)) = best_near {
        return idx;
    }

    let mut saw_x_overlap = false;
    for (idx, r) in regions.iter().enumerate() {
        let overlaps_x = x1 >= r.x0 - 24.0 && x0 <= r.x1 + 24.0;
        if overlaps_x {
            saw_x_overlap = true;
            if y0 < r.y0 {
                return idx;
            }
        }
    }
    if saw_x_overlap {
        return regions
            .iter()
            .rposition(|r| x1 >= r.x0 - 24.0 && x0 <= r.x1 + 24.0)
            .unwrap_or(regions.len().saturating_sub(1));
    }
    for (idx, r) in regions.iter().enumerate() {
        if y0 < r.y0 {
            return idx;
        }
    }
    regions.len().saturating_sub(1)
}

fn compute_body_font_size(pages: &[ExtractedPage]) -> f64 {
    let mut bucket_weights: BTreeMap<u32, usize> = BTreeMap::new();
    let mut total_chars = 0_usize;

    for page in pages {
        for span in &page.spans {
            let chars = span.text.chars().filter(|c| !c.is_whitespace()).count();
            if chars == 0 || !span.font_size_pt.is_finite() || span.font_size_pt <= 0.5 {
                continue;
            }
            let half_pt = (span.font_size_pt * 2.0).round().clamp(2.0, 400.0) as u32;
            *bucket_weights.entry(half_pt).or_insert(0) += chars;
            total_chars = total_chars.saturating_add(chars);
        }
    }

    if total_chars == 0 {
        return 11.0;
    }

    let half = total_chars / 2;
    let mut acc = 0_usize;
    for (bucket_hp, weight) in bucket_weights {
        acc = acc.saturating_add(weight);
        if acc >= half {
            return f64::from(bucket_hp) / 2.0;
        }
    }

    11.0
}

struct RegionSplitCtx<'a> {
    page_width_pt: f64,
    page_height_pt: f64,
    body_font_size: f64,
    allow_whitespace_tables: bool,
    cancel: &'a CancellationToken,
}

fn build_page_regions(
    spans: &[IndexedSpan<'_>],
    page_width_pt: f64,
    page_height_pt: f64,
    body_font_size: f64,
    cancel: &CancellationToken,
    warnings: &mut Vec<ImportWarning>,
) -> Result<Vec<PageRegionOutput>, IoError> {
    if spans.is_empty() {
        return Ok(Vec::new());
    }
    let ctx = RegionSplitCtx {
        page_width_pt,
        page_height_pt,
        body_font_size,
        allow_whitespace_tables: true,
        cancel,
    };
    let mut out = Vec::new();
    split_xy_regions(spans, &ctx, 0, warnings, &mut out)?;
    Ok(out)
}

fn split_xy_regions<'a>(
    spans: &[IndexedSpan<'a>],
    ctx: &RegionSplitCtx<'_>,
    depth: usize,
    warnings: &mut Vec<ImportWarning>,
    out: &mut Vec<PageRegionOutput>,
) -> Result<(), IoError> {
    ctx.cancel.check()?;
    if spans.is_empty() {
        return Ok(());
    }
    if depth >= MAX_XY_CUT_DEPTH || spans.len() <= 2 {
        push_lines_region(spans, out);
        return Ok(());
    }

    let wide_gap = (ctx.body_font_size * 1.6).max(16.0);
    if let Some(y_groups) = try_horizontal_y_cut(spans, wide_gap) {
        for group in y_groups {
            split_xy_regions(&group, ctx, depth + 1, warnings, out)?;
        }
        return Ok(());
    }

    let tight_gap = (ctx.body_font_size * 0.75).max(6.0);
    if let Some((top, bottom)) = try_header_before_columns(spans, tight_gap) {
        split_xy_regions(&top, ctx, depth + 1, warnings, out)?;
        split_xy_regions(&bottom, ctx, depth + 1, warnings, out)?;
        return Ok(());
    }

    let vert_cut = try_vertical_x_cut(spans);
    let split_prose_cols_first = vert_cut
        .as_ref()
        .is_some_and(|(left, right)| is_prose_column_split_with_subcontent(left, right));

    if split_prose_cols_first && let Some((left, right)) = vert_cut {
        split_xy_regions(&left, ctx, depth + 1, warnings, out)?;
        split_xy_regions(&right, ctx, depth + 1, warnings, out)?;
        return Ok(());
    }

    if ctx.allow_whitespace_tables
        && try_extract_whitespace_tables_from_group(spans, ctx, depth, warnings, out)?
    {
        return Ok(());
    }

    if let Some((left, right)) = vert_cut {
        split_xy_regions(&left, ctx, depth + 1, warnings, out)?;
        split_xy_regions(&right, ctx, depth + 1, warnings, out)?;
        return Ok(());
    }

    if let Some((top, bottom)) = try_widest_horizontal_y_cut(spans, tight_gap, ctx.body_font_size) {
        split_xy_regions(&top, ctx, depth + 1, warnings, out)?;
        split_xy_regions(&bottom, ctx, depth + 1, warnings, out)?;
        return Ok(());
    }

    push_lines_region(spans, out);
    Ok(())
}

fn push_lines_region(spans: &[IndexedSpan<'_>], out: &mut Vec<PageRegionOutput>) {
    let raw: Vec<&ExtractedGlyphSpan> = spans.iter().map(|s| s.span).collect();
    let lines = cluster_spans_into_lines(&raw);
    if lines.is_empty() {
        return;
    }
    let x0 = lines.iter().map(|l| l.x0).fold(f64::INFINITY, f64::min);
    let y0 = lines.iter().map(|l| l.y0).fold(f64::INFINITY, f64::min);
    let x1 = lines.iter().map(|l| l.x1).fold(f64::NEG_INFINITY, f64::max);
    let y1 = lines.iter().map(|l| l.y1).fold(f64::NEG_INFINITY, f64::max);
    out.push(PageRegionOutput {
        bounds: RegionBox { x0, y0, x1, y1 },
        kind: PageRegionKind::Lines(RegionLines { x0, x1, lines }),
    });
}

fn is_prose_column_split_with_subcontent(
    left: &[IndexedSpan<'_>],
    right: &[IndexedSpan<'_>],
) -> bool {
    let left_has_sub = try_vertical_x_cut(left).is_some() && has_wide_single_column_lines(left);
    let right_has_sub = try_vertical_x_cut(right).is_some() && has_wide_single_column_lines(right);
    (left_has_sub && try_vertical_x_cut(right).is_none())
        || (right_has_sub && try_vertical_x_cut(left).is_none())
}

fn has_wide_single_column_lines(spans: &[IndexedSpan<'_>]) -> bool {
    if spans.is_empty() {
        return false;
    }
    let min_x = spans
        .iter()
        .map(|s| s.span.x0)
        .fold(f64::INFINITY, f64::min);
    let max_x = spans
        .iter()
        .map(|s| s.span.x1)
        .fold(f64::NEG_INFINITY, f64::max);
    let width = (max_x - min_x).max(1.0);
    let lines = cluster_indexed_spans_into_baseline_lines(spans);
    lines
        .iter()
        .any(|line| line.chunks.len() == 1 && (line.x1 - line.x0) >= width * 0.65)
}

fn try_extract_whitespace_tables_from_group<'a>(
    spans: &[IndexedSpan<'a>],
    ctx: &RegionSplitCtx<'_>,
    depth: usize,
    warnings: &mut Vec<ImportWarning>,
    out: &mut Vec<PageRegionOutput>,
) -> Result<bool, IoError> {
    let lines = cluster_indexed_spans_into_baseline_lines(spans);
    let prior_warnings = warnings.len();
    let tables = detect_whitespace_tables_in_lines(
        &lines,
        ctx.page_width_pt,
        ctx.page_height_pt,
        ctx.cancel,
        warnings,
    )?;
    let hit_grid_cap = warnings[prior_warnings..]
        .iter()
        .any(|w| w.kind == ImportWarningKind::Loss);
    if tables.is_empty() {
        if hit_grid_cap {
            let no_table_ctx = RegionSplitCtx {
                allow_whitespace_tables: false,
                ..*ctx
            };
            split_xy_regions(spans, &no_table_ctx, depth + 1, warnings, out)?;
            return Ok(true);
        }
        return Ok(false);
    }

    let mut consumed = std::collections::BTreeSet::new();
    for t in &tables {
        for &idx in &t.consumed_orig_indices {
            consumed.insert(idx);
        }
    }

    let mut remaining: Vec<IndexedSpan<'a>> = spans
        .iter()
        .copied()
        .filter(|s| !consumed.contains(&s.orig_idx))
        .collect();
    remaining.sort_by(|a, b| {
        let a_cy = 0.5 * (a.span.y0 + a.span.y1);
        let b_cy = 0.5 * (b.span.y0 + b.span.y1);
        a_cy.total_cmp(&b_cy)
            .then_with(|| a.span.x0.total_cmp(&b.span.x0))
    });

    let mut cursor = 0_usize;
    for tbl in tables {
        let mut before = Vec::new();
        while cursor < remaining.len() {
            let cy = 0.5 * (remaining[cursor].span.y0 + remaining[cursor].span.y1);
            if cy < tbl.y0 {
                before.push(remaining[cursor]);
                cursor += 1;
            } else {
                break;
            }
        }
        if !before.is_empty() {
            split_xy_regions(&before, ctx, depth + 1, warnings, out)?;
        }
        out.push(PageRegionOutput {
            bounds: RegionBox {
                x0: tbl.x0,
                y0: tbl.y0,
                x1: tbl.x1,
                y1: tbl.y1,
            },
            kind: PageRegionKind::Table(tbl.table),
        });
    }

    if cursor < remaining.len() {
        split_xy_regions(&remaining[cursor..], ctx, depth + 1, warnings, out)?;
    }

    Ok(true)
}

fn try_header_before_columns<'a>(
    spans: &[IndexedSpan<'a>],
    min_gap: f64,
) -> Option<(Vec<IndexedSpan<'a>>, Vec<IndexedSpan<'a>>)> {
    let mut sorted = spans.to_vec();
    sorted.sort_by(|a, b| {
        a.span
            .y0
            .total_cmp(&b.span.y0)
            .then_with(|| a.span.x0.total_cmp(&b.span.x0))
    });

    let mut max_y1 = sorted[0].span.y1;
    for (split_idx, item) in sorted.iter().enumerate().skip(1) {
        let gap = item.span.y0 - max_y1;
        max_y1 = max_y1.max(item.span.y1);
        if gap <= min_gap {
            continue;
        }
        let top = &sorted[..split_idx];
        let bottom = &sorted[split_idx..];
        if let Some((b_left, b_right)) = try_vertical_x_cut(bottom) {
            let b_left_x1 = b_left
                .iter()
                .map(|s| s.span.x1)
                .fold(f64::NEG_INFINITY, f64::max);
            let b_right_x0 = b_right
                .iter()
                .map(|s| s.span.x0)
                .fold(f64::INFINITY, f64::min);
            let right_edge = b_right
                .iter()
                .map(|s| s.span.x1)
                .fold(f64::NEG_INFINITY, f64::max);
            let intrudes = top.iter().any(|s| {
                // A wider heading can extend just past the left edge of an
                // otherwise right-aligned column. Keep the gutter clear.
                let aligned = b_right.len() >= 2
                    && b_right_x0 - s.span.x0 <= BORDERLESS_ALIGN_TOL_PT
                    && (s.span.x1 - right_edge).abs() <= BORDERLESS_ALIGN_TOL_PT
                    && s.span.x0 - b_left_x1 >= MIN_COLUMN_GUTTER_PT;
                s.span.x1 > b_left_x1
                    && s.span.x0 < b_right_x0
                    && (s.span.x0 > b_left_x1 || s.span.x1 >= b_right_x0)
                    && !aligned
            });
            if intrudes {
                return Some((top.to_vec(), bottom.to_vec()));
            }
        }
    }
    None
}

fn try_widest_horizontal_y_cut<'a>(
    spans: &[IndexedSpan<'a>],
    min_gap: f64,
    body_font_size: f64,
) -> Option<(Vec<IndexedSpan<'a>>, Vec<IndexedSpan<'a>>)> {
    let mut sorted = spans.to_vec();
    sorted.sort_by(|a, b| {
        a.span
            .y0
            .total_cmp(&b.span.y0)
            .then_with(|| a.span.x0.total_cmp(&b.span.x0))
    });

    let mut gaps: Vec<(f64, usize)> = Vec::new();
    let mut max_y1 = sorted[0].span.y1;
    for (idx, item) in sorted.iter().enumerate().skip(1) {
        let gap = item.span.y0 - max_y1;
        if gap > min_gap {
            gaps.push((gap, idx));
        }
        max_y1 = max_y1.max(item.span.y1);
    }
    if gaps.is_empty() {
        return None;
    }
    gaps.sort_by(|a, b| b.0.total_cmp(&a.0));

    for &(_, split_idx) in &gaps {
        let top = &sorted[..split_idx];
        let bottom = &sorted[split_idx..];
        if try_vertical_x_cut(top).is_some() || try_vertical_x_cut(bottom).is_some() {
            return Some((top.to_vec(), bottom.to_vec()));
        }
    }

    let para_gap = (body_font_size * 1.25).max(12.0);
    let (widest_gap, split_idx) = gaps[0];
    if widest_gap > para_gap {
        return Some((sorted[..split_idx].to_vec(), sorted[split_idx..].to_vec()));
    }

    None
}

fn try_horizontal_y_cut<'a>(
    spans: &[IndexedSpan<'a>],
    min_gap: f64,
) -> Option<Vec<Vec<IndexedSpan<'a>>>> {
    let mut sorted = spans.to_vec();
    sorted.sort_by(|a, b| {
        a.span
            .y0
            .total_cmp(&b.span.y0)
            .then_with(|| a.span.x0.total_cmp(&b.span.x0))
    });

    let mut groups = Vec::new();
    let mut cur_group: Vec<IndexedSpan<'a>> = Vec::new();
    let mut max_y1 = f64::NEG_INFINITY;

    for item in sorted {
        if !cur_group.is_empty() && item.span.y0 > max_y1 + min_gap {
            groups.push(std::mem::take(&mut cur_group));
        }
        max_y1 = max_y1.max(item.span.y1);
        cur_group.push(item);
    }
    if !cur_group.is_empty() {
        groups.push(cur_group);
    }

    (groups.len() > 1).then_some(groups)
}

fn try_vertical_x_cut<'a>(
    spans: &[IndexedSpan<'a>],
) -> Option<(Vec<IndexedSpan<'a>>, Vec<IndexedSpan<'a>>)> {
    if spans.is_empty() {
        return None;
    }
    let mut sorted = spans.to_vec();
    sorted.sort_by(|a, b| {
        a.span
            .x0
            .total_cmp(&b.span.x0)
            .then_with(|| a.span.x1.total_cmp(&b.span.x1))
    });

    let mut candidate_gutters: Vec<(f64, f64, f64)> = Vec::new();
    let mut max_x1 = sorted[0].span.x1;
    for item in sorted.iter().skip(1) {
        let gap = item.span.x0 - max_x1;
        if gap >= MIN_COLUMN_GUTTER_PT {
            candidate_gutters.push((gap, max_x1, item.span.x0));
        }
        max_x1 = max_x1.max(item.span.x1);
    }

    candidate_gutters.sort_by(|a, b| b.0.total_cmp(&a.0));

    for (_, gx0, gx1) in candidate_gutters {
        let mid_x = 0.5 * (gx0 + gx1);
        let mut left = Vec::new();
        let mut right = Vec::new();
        let mut crosses = false;

        for &item in spans {
            if item.span.x1 <= mid_x {
                left.push(item);
            } else if item.span.x0 >= mid_x {
                right.push(item);
            } else {
                crosses = true;
                break;
            }
        }
        if crosses || left.is_empty() || right.is_empty() {
            continue;
        }
        if columns_overlap_vertically(&left, &right) {
            return Some((left, right));
        }
    }

    None
}

fn columns_overlap_vertically(left: &[IndexedSpan<'_>], right: &[IndexedSpan<'_>]) -> bool {
    if count_distinct_baselines(left) < 2 || count_distinct_baselines(right) < 2 {
        return false;
    }
    let (ly0, ly1) = span_y_extent(left);
    let (ry0, ry1) = span_y_extent(right);
    let overlap = ly1.min(ry1) - ly0.max(ry0);
    let min_height = (ly1 - ly0).min(ry1 - ry0).max(1.0);
    overlap >= 12.0 && (overlap / min_height) >= 0.25
}

fn count_distinct_baselines(spans: &[IndexedSpan<'_>]) -> usize {
    let mut ys: Vec<f64> = spans.iter().map(|s| s.span.baseline_y).collect();
    ys.sort_by(f64::total_cmp);
    let mut count = 0_usize;
    let mut last_y = f64::NEG_INFINITY;
    for y in ys {
        if count == 0 || (y - last_y).abs() > 4.0 {
            count += 1;
            last_y = y;
        }
    }
    count
}

fn span_y_extent(spans: &[IndexedSpan<'_>]) -> (f64, f64) {
    let y0 = spans
        .iter()
        .map(|s| s.span.y0)
        .fold(f64::INFINITY, f64::min);
    let y1 = spans
        .iter()
        .map(|s| s.span.y1)
        .fold(f64::NEG_INFINITY, f64::max);
    (y0, y1)
}

pub(crate) fn cluster_indexed_spans_into_baseline_lines(
    spans: &[IndexedSpan<'_>],
) -> Vec<BaselineLine> {
    let mut sorted = spans.to_vec();
    sorted.sort_by(|a, b| {
        a.span
            .baseline_y
            .total_cmp(&b.span.baseline_y)
            .then_with(|| a.span.x0.total_cmp(&b.span.x0))
    });

    let mut groups: Vec<Vec<IndexedSpan<'_>>> = Vec::new();
    let mut group_baselines: Vec<(f64, f64)> = Vec::new();

    for item in sorted {
        let mut target_idx: Option<usize> = None;
        for (idx, &(base_y, max_fs)) in group_baselines.iter().enumerate().rev() {
            let tol = BASELINE_CLUSTER_RATIO * max_fs.max(item.span.font_size_pt).max(4.0);
            if (item.span.baseline_y - base_y).abs() <= tol {
                target_idx = Some(idx);
                break;
            }
            if base_y < item.span.baseline_y - tol * 2.0 {
                break;
            }
        }
        if let Some(idx) = target_idx {
            groups[idx].push(item);
            let n = groups[idx].len() as f64;
            let (cur_y, cur_fs) = group_baselines[idx];
            group_baselines[idx] = (
                (cur_y * (n - 1.0) + item.span.baseline_y) / n,
                cur_fs.max(item.span.font_size_pt),
            );
        } else {
            group_baselines.push((item.span.baseline_y, item.span.font_size_pt));
            groups.push(vec![item]);
        }
    }

    let mut lines: Vec<BaselineLine> = groups.into_iter().filter_map(build_baseline_line).collect();
    lines.sort_by(|a, b| {
        a.baseline_y
            .total_cmp(&b.baseline_y)
            .then_with(|| a.x0.total_cmp(&b.x0))
    });
    lines
}

fn build_baseline_line(mut spans: Vec<IndexedSpan<'_>>) -> Option<BaselineLine> {
    spans.sort_by(|a, b| {
        a.span
            .x0
            .total_cmp(&b.span.x0)
            .then_with(|| a.span.baseline_y.total_cmp(&b.span.baseline_y))
    });

    let mut chunk_groups: Vec<Vec<IndexedSpan<'_>>> = Vec::new();
    for item in spans {
        let start_new = chunk_groups
            .last()
            .and_then(|grp| grp.last())
            .is_some_and(|prev| {
                let eff_fs = prev.span.font_size_pt.max(item.span.font_size_pt).max(1.0);
                let gap = item.span.x0 - prev.span.x1;
                gap >= (1.5 * eff_fs).max(10.0)
            });
        if start_new || chunk_groups.is_empty() {
            chunk_groups.push(vec![item]);
        } else if let Some(last_grp) = chunk_groups.last_mut() {
            last_grp.push(item);
        }
    }

    let chunks: Vec<LineChunk> = chunk_groups
        .into_iter()
        .filter_map(build_line_chunk)
        .collect();
    if chunks.is_empty() {
        return None;
    }

    let x0 = chunks.iter().map(|c| c.x0).fold(f64::INFINITY, f64::min);
    let y0 = chunks.iter().map(|c| c.y0).fold(f64::INFINITY, f64::min);
    let x1 = chunks
        .iter()
        .map(|c| c.x1)
        .fold(f64::NEG_INFINITY, f64::max);
    let y1 = chunks
        .iter()
        .map(|c| c.y1)
        .fold(f64::NEG_INFINITY, f64::max);
    let baseline_y = chunks.iter().map(|c| c.baseline_y).sum::<f64>() / chunks.len() as f64;
    let dominant_font_size = chunks
        .iter()
        .map(|c| c.dominant_font_size)
        .fold(0.0_f64, f64::max)
        .max(1.0);

    Some(BaselineLine {
        x0,
        y0,
        x1,
        y1,
        baseline_y,
        dominant_font_size,
        chunks,
    })
}

fn build_line_chunk(spans: Vec<IndexedSpan<'_>>) -> Option<LineChunk> {
    let raw: Vec<&ExtractedGlyphSpan> = spans.iter().map(|s| s.span).collect();
    let runs = build_runs_from_sorted_spans(&raw);
    if runs.is_empty() {
        return None;
    }
    let x0 = raw.iter().map(|s| s.x0).fold(f64::INFINITY, f64::min);
    let y0 = raw.iter().map(|s| s.y0).fold(f64::INFINITY, f64::min);
    let x1 = raw.iter().map(|s| s.x1).fold(f64::NEG_INFINITY, f64::max);
    let y1 = raw.iter().map(|s| s.y1).fold(f64::NEG_INFINITY, f64::max);
    let baseline_y = raw.iter().map(|s| s.baseline_y).sum::<f64>() / raw.len() as f64;
    let (dominant_font_size, _, _) = summarize_line_runs(&runs);
    let orig_indices = spans.into_iter().map(|s| s.orig_idx).collect();

    Some(LineChunk {
        x0,
        y0,
        x1,
        y1,
        baseline_y,
        dominant_font_size,
        runs,
        orig_indices,
    })
}

fn build_runs_from_sorted_spans(spans: &[&ExtractedGlyphSpan]) -> Vec<DocRun> {
    let mut runs: Vec<DocRun> = Vec::new();
    let mut prev_span: Option<&ExtractedGlyphSpan> = None;

    for &span in spans {
        let mut prefix_space = false;
        if let Some(prev) = prev_span {
            let gap = span.x0 - prev.x1;
            let eff_fs = prev.font_size_pt.max(span.font_size_pt).max(1.0);
            let min_fs = prev.font_size_pt.min(span.font_size_pt).max(1.0);
            let prev_ends_ws = runs
                .last()
                .is_some_and(|r| r.text.chars().last().is_some_and(char::is_whitespace));
            let next_starts_ws = span.text.chars().next().is_some_and(char::is_whitespace);
            if !prev_ends_ws
                && !next_starts_ws
                && (gap > WORD_SPACE_GAP_RATIO * eff_fs
                    || (span.preceded_by_space && gap > -0.15 * min_fs))
            {
                prefix_space = true;
            }
        }
        append_span_to_runs(&mut runs, span, prefix_space);
        prev_span = Some(span);
    }

    runs
}

fn cluster_spans_into_lines(spans: &[&ExtractedGlyphSpan]) -> Vec<TextLine> {
    let mut sorted = spans.to_vec();
    sorted.sort_by(|a, b| {
        a.baseline_y
            .total_cmp(&b.baseline_y)
            .then_with(|| a.x0.total_cmp(&b.x0))
    });

    let mut groups: Vec<Vec<&ExtractedGlyphSpan>> = Vec::new();
    let mut group_baselines: Vec<(f64, f64)> = Vec::new();

    for span in sorted {
        let mut target_idx: Option<usize> = None;
        for (idx, &(base_y, max_fs)) in group_baselines.iter().enumerate().rev() {
            let tol = BASELINE_CLUSTER_RATIO * max_fs.max(span.font_size_pt).max(4.0);
            if (span.baseline_y - base_y).abs() <= tol {
                target_idx = Some(idx);
                break;
            }
            if base_y < span.baseline_y - tol * 2.0 {
                break;
            }
        }
        if let Some(idx) = target_idx {
            groups[idx].push(span);
            let n = groups[idx].len() as f64;
            let (cur_y, cur_fs) = group_baselines[idx];
            group_baselines[idx] = (
                (cur_y * (n - 1.0) + span.baseline_y) / n,
                cur_fs.max(span.font_size_pt),
            );
        } else {
            group_baselines.push((span.baseline_y, span.font_size_pt));
            groups.push(vec![span]);
        }
    }

    let mut lines: Vec<TextLine> = groups
        .into_iter()
        .filter_map(|group| build_text_line(group))
        .collect();
    lines.sort_by(|a, b| {
        a.baseline_y
            .total_cmp(&b.baseline_y)
            .then_with(|| a.x0.total_cmp(&b.x0))
    });
    lines
}

fn build_text_line(mut spans: Vec<&ExtractedGlyphSpan>) -> Option<TextLine> {
    spans.sort_by(|a, b| {
        a.x0.total_cmp(&b.x0)
            .then_with(|| a.baseline_y.total_cmp(&b.baseline_y))
    });

    let runs = build_runs_from_sorted_spans(&spans);
    if runs.is_empty() {
        return None;
    }

    let x0 = spans.iter().map(|s| s.x0).fold(f64::INFINITY, f64::min);
    let y0 = spans.iter().map(|s| s.y0).fold(f64::INFINITY, f64::min);
    let x1 = spans.iter().map(|s| s.x1).fold(f64::NEG_INFINITY, f64::max);
    let y1 = spans.iter().map(|s| s.y1).fold(f64::NEG_INFINITY, f64::max);
    let baseline_y = spans.iter().map(|s| s.baseline_y).sum::<f64>() / spans.len() as f64;
    let first_word_width = (spans[0].x1 - spans[0].x0).max(0.0);
    let (dominant_font_size, all_bold, char_count) = summarize_line_runs(&runs);

    Some(TextLine {
        x0,
        y0,
        x1,
        y1,
        baseline_y,
        dominant_font_size,
        first_word_width,
        all_bold,
        char_count,
        runs,
    })
}

fn append_span_to_runs(runs: &mut Vec<DocRun>, span: &ExtractedGlyphSpan, prefix_space: bool) {
    if let Some(last) = runs.last_mut() {
        if runs_style_match(last, span) {
            if prefix_space {
                last.text.push(' ');
            }
            last.text.push_str(&span.text);
            return;
        }
        if prefix_space {
            last.text.push(' ');
        }
    }
    runs.push(DocRun {
        text: span.text.clone(),
        font_family: span.font_family.clone(),
        font_size_pt: span.font_size_pt,
        bold: span.bold,
        italic: span.italic,
        color: span.color,
    });
}

fn runs_style_match(run: &DocRun, span: &ExtractedGlyphSpan) -> bool {
    run.bold == span.bold
        && run.italic == span.italic
        && run.color == span.color
        && run.font_family == span.font_family
        && (run.font_size_pt - span.font_size_pt).abs() <= 0.4
}

fn summarize_line_runs(runs: &[DocRun]) -> (f64, bool, usize) {
    let mut size_weights: BTreeMap<u32, usize> = BTreeMap::new();
    let mut all_bold = true;
    let mut char_count = 0_usize;

    for run in runs {
        let non_ws = run.text.chars().filter(|c| !c.is_whitespace()).count();
        if non_ws == 0 {
            continue;
        }
        char_count = char_count.saturating_add(non_ws);
        if !run.bold {
            all_bold = false;
        }
        let hp = (run.font_size_pt * 2.0).round().clamp(2.0, 400.0) as u32;
        *size_weights.entry(hp).or_insert(0) += non_ws;
    }

    let dominant_hp = size_weights
        .into_iter()
        .max_by_key(|(_, weight)| *weight)
        .map_or(22, |(hp, _)| hp);
    (
        f64::from(dominant_hp) / 2.0,
        all_bold && char_count > 0,
        char_count,
    )
}

pub(crate) fn empty_doc_paragraph() -> DocParagraph {
    DocParagraph {
        heading_level: None,
        runs: Vec::new(),
        align: None,
        indent_left_pt: 0.0,
        space_after_pt: 0.0,
    }
}

pub(crate) fn reconstruct_cell_paragraphs(
    cell_x0: f64,
    cell_x1: f64,
    spans: &[&ExtractedGlyphSpan],
) -> Vec<DocParagraph> {
    let refs: Vec<&ExtractedGlyphSpan> = spans
        .iter()
        .copied()
        .filter(|s| s.text.chars().any(|c| !c.is_whitespace()))
        .collect();
    if refs.is_empty() {
        return vec![empty_doc_paragraph()];
    }
    let lines = cluster_spans_into_lines(&refs);
    if lines.is_empty() {
        return vec![empty_doc_paragraph()];
    }
    let x0 = lines.iter().map(|l| l.x0).fold(f64::INFINITY, f64::min);
    let x1 = lines.iter().map(|l| l.x1).fold(f64::NEG_INFINITY, f64::max);
    let cell_w = (cell_x1 - cell_x0).max(1.0);
    let region = RegionLines { x0, x1, lines };
    let pending = merge_region_lines_into_paragraphs(cell_w, &region);
    let mut out = Vec::with_capacity(pending.len());
    for p in pending {
        let align = detect_cell_paragraph_align(cell_x0, cell_x1, p.x0, p.x1, p.line_count);
        out.push(DocParagraph {
            heading_level: None,
            runs: p.runs,
            align,
            indent_left_pt: 0.0,
            space_after_pt: 0.0,
        });
    }
    if out.is_empty() {
        out.push(empty_doc_paragraph());
    }
    out
}

fn detect_cell_paragraph_align(
    cell_x0: f64,
    cell_x1: f64,
    para_x0: f64,
    para_x1: f64,
    line_count: usize,
) -> Option<&'static str> {
    if line_count != 1 || (cell_x1 - cell_x0) <= 24.0 {
        return None;
    }
    let left_pad = para_x0 - cell_x0;
    let right_pad = cell_x1 - para_x1;
    if left_pad > 6.0 && right_pad > 6.0 && (left_pad - right_pad).abs() <= 4.5 {
        Some("center")
    } else if left_pad > 12.0 && right_pad <= 8.0 && right_pad < left_pad * 0.4 {
        Some("right")
    } else {
        None
    }
}

fn merge_region_lines_into_paragraphs(
    page_width_pt: f64,
    region: &RegionLines,
) -> Vec<PendingParagraph> {
    if region.lines.is_empty() {
        return Vec::new();
    }

    let typical_pitch = estimate_typical_line_pitch(&region.lines);
    let col_x0 = region.x0;
    let col_x1 = region.x1;

    let mut out = Vec::new();
    let mut cur_lines: Vec<&TextLine> = vec![&region.lines[0]];

    for pair in region.lines.windows(2) {
        let prev = &pair[0];
        let next = &pair[1];
        if should_break_paragraph(prev, next, col_x0, col_x1, typical_pitch) {
            let gap = (next.baseline_y - prev.baseline_y - prev.dominant_font_size).max(0.0);
            out.push(finalize_paragraph(page_width_pt, &cur_lines, gap));
            cur_lines.clear();
        }
        cur_lines.push(next);
    }

    if !cur_lines.is_empty() {
        out.push(finalize_paragraph(page_width_pt, &cur_lines, 6.0));
    }

    out
}

fn estimate_typical_line_pitch(lines: &[TextLine]) -> f64 {
    let mut pitches = Vec::new();
    for pair in lines.windows(2) {
        let prev = &pair[0];
        let next = &pair[1];
        if (prev.dominant_font_size - next.dominant_font_size).abs() <= 1.0 {
            let delta = next.baseline_y - prev.baseline_y;
            if delta > 0.5 * prev.dominant_font_size && delta < 2.2 * prev.dominant_font_size {
                pitches.push(delta);
            }
        }
    }
    if pitches.is_empty() {
        let base_fs = lines.first().map_or(11.0, |l| l.dominant_font_size);
        return base_fs * 1.3;
    }
    pitches.sort_by(f64::total_cmp);
    pitches[pitches.len() / 2]
}

fn should_break_paragraph(
    prev: &TextLine,
    next: &TextLine,
    col_x0: f64,
    col_x1: f64,
    typical_pitch: f64,
) -> bool {
    if (prev.dominant_font_size - next.dominant_font_size).abs() > 1.2 {
        return true;
    }
    if prev.all_bold
        && !next.all_bold
        && prev.char_count <= 100
        && prev.dominant_font_size >= next.dominant_font_size + 0.5
    {
        return true;
    }

    let max_fs = prev
        .dominant_font_size
        .max(next.dominant_font_size)
        .max(1.0);
    let delta = next.baseline_y - prev.baseline_y;
    if delta < -0.5 * max_fs || delta > (typical_pitch * 1.35).max(max_fs * 1.65) {
        return true;
    }

    if (next.x0 - prev.x0) > 0.8 * max_fs && (prev.x0 - col_x0).abs() <= 0.6 * max_fs {
        return true;
    }

    let col_w = (col_x1 - col_x0).max(1.0);
    let trailing_gap = col_x1 - prev.x1;
    if col_w > 120.0
        && trailing_gap > 0.25 * col_w
        && next.first_word_width > 0.0
        && trailing_gap > next.first_word_width + 1.5 * max_fs
    {
        return true;
    }

    starts_with_list_marker(next)
}

fn starts_with_list_marker(line: &TextLine) -> bool {
    let text = line.runs.first().map_or("", |r| r.text.trim_start());
    text.starts_with("• ")
        || text.starts_with("- ")
        || text.starts_with("* ")
        || text.starts_with("\u{25AA} ")
        || text.starts_with("\u{25E6} ")
}

fn ends_without_join_space(text: &str) -> bool {
    if text.ends_with(char::is_whitespace) {
        return true;
    }
    // Line breaks after hyphenated words or `/` in URLs/compounds (`and/or`) omit the join space,
    // while standalone spaced punctuation (`foo -`, `foo /`) keeps the space.
    (text.ends_with('-') || text.ends_with('\u{00AD}') || text.ends_with('/'))
        && text
            .chars()
            .rev()
            .nth(1)
            .is_some_and(|prev| !prev.is_whitespace())
}

fn finalize_paragraph(
    page_width_pt: f64,
    lines: &[&TextLine],
    space_after_pt: f64,
) -> PendingParagraph {
    let mut runs: Vec<DocRun> = Vec::new();
    let mut text_preview = String::new();

    for (line_idx, line) in lines.iter().enumerate() {
        if line_idx > 0 {
            let needs_space = runs
                .last()
                .is_some_and(|r| !ends_without_join_space(&r.text));
            if needs_space && let Some(last) = runs.last_mut() {
                last.text.push(' ');
                text_preview.push(' ');
            }
        }
        for run in &line.runs {
            text_preview.push_str(&run.text);
            if let Some(last) = runs.last_mut()
                && last.bold == run.bold
                && last.italic == run.italic
                && last.color == run.color
                && last.font_family == run.font_family
                && (last.font_size_pt - run.font_size_pt).abs() <= 0.4
            {
                last.text.push_str(&run.text);
            } else {
                runs.push(run.clone());
            }
        }
    }

    let (dominant_font_size, all_bold, char_count) = summarize_line_runs(&runs);
    let x0 = lines.iter().map(|l| l.x0).fold(f64::INFINITY, f64::min);
    let y0 = lines.iter().map(|l| l.y0).fold(f64::INFINITY, f64::min);
    let x1 = lines.iter().map(|l| l.x1).fold(f64::NEG_INFINITY, f64::max);

    let align = if lines.len() == 1 && page_width_pt > 200.0 {
        let mid_para = 0.5 * (x0 + x1);
        let mid_page = 0.5 * page_width_pt;
        if x0 > 96.0 && (page_width_pt - x1) > 96.0 && (mid_para - mid_page).abs() <= 10.0 {
            Some("center")
        } else {
            None
        }
    } else {
        None
    };

    PendingParagraph {
        y0,
        x0,
        x1,
        line_count: lines.len(),
        dominant_font_size,
        char_count,
        all_bold,
        text_preview,
        runs,
        align,
        space_after_pt: space_after_pt.clamp(0.0, 24.0),
    }
}

fn is_heading_candidate(para: &PendingParagraph, body_font_size: f64) -> bool {
    if para.char_count == 0
        || para.char_count > MAX_HEADING_CHARS
        || para.line_count > MAX_HEADING_LINES
    {
        return false;
    }
    let larger = para.dominant_font_size >= body_font_size + 0.9;
    let bold_larger = para.all_bold && para.dominant_font_size >= body_font_size * 1.08;
    if !larger && !bold_larger {
        return false;
    }
    let trimmed = para.text_preview.trim();
    !(para.char_count > 120 && trimmed.ends_with('.'))
}

fn collect_heading_tiers(positioned: &[PositionedBlock], body_font_size: f64) -> Vec<u32> {
    let mut tier_buckets = Vec::new();
    for item in positioned {
        if let PendingBlockKind::Paragraph(para) = &item.block
            && is_heading_candidate(para, body_font_size)
        {
            let hp = (para.dominant_font_size * 2.0).round() as u32;
            if !tier_buckets.contains(&hp) {
                tier_buckets.push(hp);
            }
        }
    }
    tier_buckets.sort_by(|a, b| b.cmp(a));
    tier_buckets
}

fn classify_heading(
    para: &PendingParagraph,
    body_font_size: f64,
    heading_tiers: &[u32],
) -> Option<u8> {
    if !is_heading_candidate(para, body_font_size) {
        return None;
    }
    let hp = (para.dominant_font_size * 2.0).round() as u32;
    let rank = heading_tiers
        .iter()
        .position(|&tier| tier == hp)
        .unwrap_or(0);
    let ratio = para.dominant_font_size / body_font_size.max(1.0);
    let min_level = if ratio >= 1.40 {
        1
    } else if ratio >= 1.15 {
        2
    } else if ratio >= 1.08 {
        3
    } else {
        4
    };
    let level = (rank + 1).max(min_level).clamp(1, 6);
    u8::try_from(level).ok()
}

#[cfg(test)]
mod tests {
    use rocx_paint_ir::Rgba8;

    use super::{DocBlock, reconstruct_document};
    use crate::CancellationToken;
    use crate::pdf_import::collector::{ExtractedGlyphSpan, ExtractedPage};

    fn make_span(text: &str, x0: f64, x1: f64, y: f64, fs: f64, bold: bool) -> ExtractedGlyphSpan {
        ExtractedGlyphSpan {
            text: text.to_owned(),
            x0,
            y0: y - fs * 0.8,
            x1,
            y1: y + fs * 0.2,
            baseline_y: y,
            font_size_pt: fs,
            font_family: "Carlito".to_owned(),
            bold,
            italic: false,
            color: Rgba8::BLACK,
            preceded_by_space: false,
        }
    }

    #[test]
    fn preserves_two_column_reading_order_and_reconstructs_word_spaces() {
        let page = ExtractedPage {
            page_index: 0,
            width_pt: 612.0,
            height_pt: 792.0,
            spans: vec![
                // Full-width H1 title across both columns
                make_span("Document", 180.0, 270.0, 72.0, 18.0, true),
                make_span("Title", 275.0, 320.0, 72.0, 18.0, true),
                // Left column (x: 50..260)
                make_span("Left", 50.0, 75.0, 120.0, 11.0, false),
                make_span("one", 79.0, 102.0, 120.0, 11.0, false),
                make_span("Left", 50.0, 75.0, 136.0, 11.0, false),
                make_span("two", 79.0, 102.0, 136.0, 11.0, false),
                // Right column (x: 330..540) separated by 70pt gutter
                make_span("Right", 330.0, 365.0, 120.0, 11.0, false),
                make_span("one", 369.0, 392.0, 120.0, 11.0, false),
                make_span("Right", 330.0, 365.0, 136.0, 11.0, false),
                make_span("two", 369.0, 392.0, 136.0, 11.0, false),
            ],
            rules: Vec::new(),
            images: Vec::new(),
        };

        let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
        let texts: Vec<String> = doc
            .blocks
            .iter()
            .filter_map(|b| match b {
                DocBlock::Paragraph(p) => Some(
                    p.runs
                        .iter()
                        .map(|r| r.text.as_str())
                        .collect::<Vec<_>>()
                        .join(""),
                ),
                DocBlock::Image(_) | DocBlock::Table(_) => None,
            })
            .collect();

        assert_eq!(
            texts,
            vec!["Document Title", "Left one Left two", "Right one Right two"]
        );
        match &doc.blocks[0] {
            DocBlock::Paragraph(p) => assert_eq!(p.heading_level, Some(1)),
            DocBlock::Image(_) | DocBlock::Table(_) => panic!("expected heading paragraph"),
        }
    }

    #[test]
    fn preserves_double_spaced_two_column_order_under_full_width_heading() {
        // Double-spaced 11pt columns (22pt pitch => 11pt vertical gap > 0.75*11) under a
        // full-width heading separated by 14.6pt (< 1.6*11) must still yield column-major order.
        let page = ExtractedPage {
            page_index: 0,
            width_pt: 612.0,
            height_pt: 792.0,
            spans: vec![
                make_span("Full", 180.0, 240.0, 85.0, 18.0, true),
                make_span("Heading", 245.0, 380.0, 85.0, 18.0, true),
                // Left column double-spaced lines at y = 112, 134, 156 (pitch = 22pt, gap = 11pt).
                make_span("L1", 50.0, 90.0, 112.0, 11.0, false),
                make_span("L2", 50.0, 90.0, 134.0, 11.0, false),
                make_span("L3", 50.0, 90.0, 156.0, 11.0, false),
                // Right column double-spaced lines aligned at the exact same baselines.
                make_span("R1", 340.0, 380.0, 112.0, 11.0, false),
                make_span("R2", 340.0, 380.0, 134.0, 11.0, false),
                make_span("R3", 340.0, 380.0, 156.0, 11.0, false),
            ],
            rules: Vec::new(),
            images: Vec::new(),
        };

        let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
        let texts: Vec<String> = doc
            .blocks
            .iter()
            .filter_map(|b| match b {
                DocBlock::Paragraph(p) => Some(
                    p.runs
                        .iter()
                        .map(|r| r.text.as_str())
                        .collect::<Vec<_>>()
                        .join(""),
                ),
                DocBlock::Image(_) | DocBlock::Table(_) => None,
            })
            .collect();

        assert_eq!(texts, vec!["Full Heading", "L1 L2 L3", "R1 R2 R3"]);
        match &doc.blocks[0] {
            DocBlock::Paragraph(p) => assert_eq!(p.heading_level, Some(1)),
            DocBlock::Image(_) | DocBlock::Table(_) => panic!("expected heading paragraph"),
        }
    }

    #[test]
    fn assign_box_region_places_image_after_intervening_stacked_region() {
        // Stacked regions mimicking 143879.pdf: R0 (top text), R1 (narrow centered text),
        // image below R1 at left margin within 36pt of R0, and R2 below the image.
        let page = ExtractedPage {
            page_index: 0,
            width_pt: 612.0,
            height_pt: 792.0,
            spans: vec![
                make_span("For reporting on", 72.0, 400.0, 262.0, 12.0, false),
                make_span("School Year 2005-2006", 230.0, 380.0, 289.0, 14.0, false),
                make_span("PART I DUE", 72.0, 300.0, 440.0, 12.0, false),
            ],
            rules: Vec::new(),
            images: vec![crate::pdf_import::collector::ExtractedImage {
                x0: 72.0,
                y0: 297.0,
                x1: 195.0,
                y1: 420.0,
                width_px: 100,
                height_px: 100,
                png_bytes: vec![1, 2, 3],
            }],
        };

        let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
        let kinds: Vec<String> = doc
            .blocks
            .iter()
            .map(|b| match b {
                DocBlock::Paragraph(p) => p.runs.iter().map(|r| r.text.as_str()).collect(),
                DocBlock::Image(_) => "<IMG>".to_owned(),
                DocBlock::Table(_) => "<TBL>".to_owned(),
            })
            .collect();
        assert_eq!(
            kinds,
            vec![
                "For reporting on",
                "School Year 2005-2006",
                "<IMG>",
                "PART I DUE"
            ]
        );

        // Verify two-column bottom image still remains with column 0 rather than jumping past column 1.
        let regions = vec![
            super::RegionBox {
                x0: 72.0,
                y0: 100.0,
                x1: 280.0,
                y1: 500.0,
            },
            super::RegionBox {
                x0: 320.0,
                y0: 100.0,
                x1: 540.0,
                y1: 600.0,
            },
            super::RegionBox {
                x0: 72.0,
                y0: 700.0,
                x1: 540.0,
                y1: 720.0,
            },
        ];
        assert_eq!(
            super::assign_box_region(72.0, 510.0, 250.0, 580.0, &regions),
            0
        );
    }

    #[test]
    fn reconstruct_document_joins_slash_lines_without_space_and_keeps_cross_size_space() {
        let mut hook = make_span("HOOK", 130.0, 210.0, 100.0, 24.0, true);
        hook.preceded_by_space = true;
        let page = ExtractedPage {
            page_index: 0,
            width_pt: 612.0,
            height_pt: 792.0,
            spans: vec![
                make_span("Nimmerland", 72.0, 130.0, 100.0, 12.0, false),
                hook,
                make_span("and/", 72.0, 95.0, 140.0, 11.0, false),
                make_span("or", 72.0, 84.0, 154.0, 11.0, false),
                make_span("http://", 72.0, 105.0, 168.0, 11.0, false),
                make_span("example.org", 72.0, 135.0, 182.0, 11.0, false),
                make_span("foo /", 72.0, 96.0, 196.0, 11.0, false),
                make_span("bar", 72.0, 89.0, 210.0, 11.0, false),
                make_span("re-released -", 72.0, 130.0, 224.0, 11.0, false),
                make_span("soon", 72.0, 96.0, 238.0, 11.0, false),
            ],
            rules: Vec::new(),
            images: Vec::new(),
        };

        let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
        let texts: Vec<String> = doc
            .blocks
            .iter()
            .filter_map(|b| match b {
                DocBlock::Paragraph(p) => Some(p.runs.iter().map(|r| r.text.as_str()).collect()),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            vec![
                "Nimmerland HOOK",
                "and/or http://example.org foo / bar re-released - soon"
            ]
        );
    }
}
