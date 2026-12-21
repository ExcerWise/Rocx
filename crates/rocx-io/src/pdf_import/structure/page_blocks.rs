use super::{
    BORDERLESS_ALIGN_TOL_PT, BTreeMap, CancellationToken, DocBlock, DocImage, DocParagraph,
    ExtractedGlyphSpan, ExtractedPage, ImportWarning, ImportWarningKind, IndexedSpan, IoError,
    MAX_XY_CUT_DEPTH, MIN_COLUMN_GUTTER_PT, PageRegionKind, PageRegionOutput, PendingBlockKind,
    PositionedBlock, RegionBox, RegionLines, RegionSplitCtx, StructuredDocument, classify_heading,
    cluster_indexed_spans_into_baseline_lines, cluster_spans_into_lines, collect_heading_tiers,
    detect_ruled_tables, detect_whitespace_tables_in_lines, merge_region_lines_into_paragraphs,
};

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

pub(super) fn collect_page_blocks(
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

pub(super) fn assign_box_region(
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    regions: &[RegionBox],
) -> usize {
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

pub(super) fn compute_body_font_size(pages: &[ExtractedPage]) -> f64 {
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

pub(super) fn build_page_regions(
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

pub(super) fn split_xy_regions<'a>(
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

pub(super) fn push_lines_region(spans: &[IndexedSpan<'_>], out: &mut Vec<PageRegionOutput>) {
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

pub(super) fn is_prose_column_split_with_subcontent(
    left: &[IndexedSpan<'_>],
    right: &[IndexedSpan<'_>],
) -> bool {
    let left_has_sub = try_vertical_x_cut(left).is_some() && has_wide_single_column_lines(left);
    let right_has_sub = try_vertical_x_cut(right).is_some() && has_wide_single_column_lines(right);
    (left_has_sub && try_vertical_x_cut(right).is_none())
        || (right_has_sub && try_vertical_x_cut(left).is_none())
}

pub(super) fn has_wide_single_column_lines(spans: &[IndexedSpan<'_>]) -> bool {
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

pub(super) fn try_extract_whitespace_tables_from_group<'a>(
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

pub(super) fn try_header_before_columns<'a>(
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

pub(super) fn try_widest_horizontal_y_cut<'a>(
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

pub(super) fn try_horizontal_y_cut<'a>(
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

pub(super) fn try_vertical_x_cut<'a>(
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

pub(super) fn columns_overlap_vertically(
    left: &[IndexedSpan<'_>],
    right: &[IndexedSpan<'_>],
) -> bool {
    // A narrow strip of isolated row labels belongs with the adjacent text.
    // Reading it as a prose column moves all markers before their entries.
    // Narrow label columns and short identifiers belong with adjacent rows.
    let width = |side: &[IndexedSpan<'_>]| {
        let start = side.iter().map(|s| s.span.x0).fold(f64::INFINITY, f64::min);
        let end = side.iter().map(|s| s.span.x1).fold(f64::NEG_INFINITY, f64::max);
        end - start
    };
    let (a, b) = (width(left), width(right));
    if a.min(b) < 72.0 && a.max(b) > 2.0 * a.min(b) {
        return false;
    }
    let marker_x = left[0].span.x0;
    if left.iter().all(|item| {
        (item.span.x0 - marker_x).abs() <= 2.0 && item.span.text.chars().count() == 1
    }) && right.iter().any(|item| item.span.text.chars().count() > 1)
    {
        return false;
    }
    if count_distinct_baselines(left) < 2 || count_distinct_baselines(right) < 2 {
        return false;
    }
    let (ly0, ly1) = span_y_extent(left);
    let (ry0, ry1) = span_y_extent(right);
    let overlap = ly1.min(ry1) - ly0.max(ry0);
    let min_height = (ly1 - ly0).min(ry1 - ry0).max(1.0);
    if overlap < 12.0 || overlap / min_height < 0.25 {
        return false;
    }
    // A centered block between left-aligned lines overlaps their combined
    // extent. Require ink on both sides of the gutter at some common height.
    let mut bands: Vec<_> = left.iter().map(|item| (item.span, true))
        .chain(right.iter().map(|item| (item.span, false)))
        .collect();
    bands.sort_unstable_by(|a, b| a.0.y0.total_cmp(&b.0.y0));
    let mut bottom = [f64::NEG_INFINITY; 2];
    for (span, side) in bands {
        if span.y0 < bottom[usize::from(!side)] {
            return true;
        }
        let edge = &mut bottom[usize::from(side)];
        *edge = edge.max(span.y1);
    }
    false
}

pub(super) fn count_distinct_baselines(spans: &[IndexedSpan<'_>]) -> usize {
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

pub(super) fn span_y_extent(spans: &[IndexedSpan<'_>]) -> (f64, f64) {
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
