use super::{
    BORDERLESS_ALIGN_TOL_PT, BTreeMap, CancellationToken, DocBlock, DocImage, DocPageMargins,
    DocParagraph, ExtractedGlyphSpan, ExtractedPage, ImportWarning, ImportWarningKind, IndexedSpan,
    IoError, MAX_XY_CUT_DEPTH, MIN_COLUMN_GUTTER_PT, PageRegionKind, PageRegionOutput,
    PendingBlockKind, PendingParagraph, PositionedBlock, RegionBox, RegionLines, RegionSplitCtx,
    StructuredDocument, classify_heading, cluster_indexed_spans_into_baseline_lines,
    cluster_spans_into_lines, collect_heading_tiers, detect_ruled_tables,
    detect_whitespace_tables_in_lines, is_heading_candidate, merge_region_lines_into_paragraphs,
};
use crate::pdf_import::tables::{detect_signature_rule_tables, detect_underline_rules};

const DEFAULT_LINE_HEIGHT_FACTOR: f64 = 1.22;
const MAX_PARAGRAPH_GAP_PT: f64 = 24.0;
const MAX_SIGNATURE_GAP_PT: f64 = 240.0;
const SECTION_SIZE_TOL_PT: f64 = 2.0;
pub(crate) const MAX_PDF_SECTIONS: usize = 1_024;

/// Groups contiguous PDF pages whose width/height stay within [`SECTION_SIZE_TOL_PT`].
///
/// Returns `(page_to_section, section_ranges)` where each range indexes `pages`.
pub(crate) fn group_page_section_ranges(
    pages: &[ExtractedPage],
) -> (Vec<usize>, Vec<std::ops::Range<usize>>) {
    if pages.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut page_to_section = Vec::with_capacity(pages.len());
    let mut ranges = Vec::new();
    let mut start = 0usize;
    let mut ref_w = pages[0].width_pt;
    let mut ref_h = pages[0].height_pt;
    for (idx, page) in pages.iter().enumerate() {
        let differs = (page.width_pt - ref_w).abs() > SECTION_SIZE_TOL_PT
            || (page.height_pt - ref_h).abs() > SECTION_SIZE_TOL_PT;
        if idx > 0 && differs && ranges.len() + 1 < MAX_PDF_SECTIONS {
            ranges.push(start..idx);
            start = idx;
            ref_w = page.width_pt;
            ref_h = page.height_pt;
        }
        page_to_section.push(ranges.len());
    }
    ranges.push(start..pages.len());
    (page_to_section, ranges)
}

pub(crate) fn has_mixed_page_sizes(pages: &[ExtractedPage]) -> bool {
    pages.windows(2).any(|w| {
        (w[0].width_pt - w[1].width_pt).abs() > SECTION_SIZE_TOL_PT
            || (w[0].height_pt - w[1].height_pt).abs() > SECTION_SIZE_TOL_PT
    })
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
    reconstruct_with_marks(pages, cancel, &mut [])
}

pub(crate) fn reconstruct_with_marks(
    pages: &[ExtractedPage],
    cancel: &CancellationToken,
    marks: &mut [crate::pdf_import::tagged::PageMarks],
) -> Result<StructuredDocument, IoError> {
    let page_width_pt = pages.first().map_or(612.0, |p| p.width_pt);
    let page_height_pt = pages.first().map_or(792.0, |p| p.height_pt);
    let body_font_size = compute_body_font_size(pages);
    let mut warnings = Vec::new();
    let mut positioned = Vec::new();

    for (i, page) in pages.iter().enumerate() {
        cancel.check()?;
        let underlined =
            collect_page_blocks(page, body_font_size, cancel, &mut warnings, &mut positioned)?;
        if let Some(mark) = marks.get_mut(i) {
            mark.underlined = underlined;
        }
    }

    positioned.sort_by(|a, b| {
        a.page_index
            .cmp(&b.page_index)
            .then_with(|| a.region_idx.cmp(&b.region_idx))
            .then_with(|| a.y0.total_cmp(&b.y0))
            .then_with(|| a.x0.total_cmp(&b.x0))
    });

    let doc_body_pitch = refine_document_formatting(&mut positioned, body_font_size);
    let mixed_sizes = has_mixed_page_sizes(pages);
    let (page_to_section, section_props) = if mixed_sizes {
        let (map, ranges) = group_page_section_ranges(pages);
        let props: Vec<super::DocSectionProps> = ranges
            .into_iter()
            .map(|r| {
                let slice = &pages[r];
                super::DocSectionProps {
                    page_width_pt: slice[0].width_pt,
                    page_height_pt: slice[0].height_pt,
                    margins_pt: infer_page_margins(slice, body_font_size, doc_body_pitch),
                }
            })
            .collect();
        (map, props)
    } else {
        (Vec::new(), Vec::new())
    };
    let margins_pt = if mixed_sizes {
        section_props.first().and_then(|s| s.margins_pt)
    } else {
        infer_page_margins(pages, body_font_size, doc_body_pitch)
    };

    let heading_tiers = collect_heading_tiers(&positioned, body_font_size);
    let mut blocks = Vec::with_capacity(positioned.len() + section_props.len());
    let mut cur_section = 0usize;
    for item in positioned {
        cancel.check()?;
        if mixed_sizes && let Some(&target_sec) = page_to_section.get(item.page_index) {
            for s in (cur_section + 1)..=target_sec {
                if let Some(&props) = section_props.get(s) {
                    blocks.push(DocBlock::SectionBreak(props));
                }
            }
            if target_sec > cur_section {
                cur_section = target_sec;
            }
        }
        match item.block {
            PendingBlockKind::Paragraph(para) => {
                let is_ocr_layer = is_ocr_pending_para(&para);
                let heading_level = if is_ocr_layer {
                    None
                } else {
                    classify_heading(&para, body_font_size, &heading_tiers)
                };
                blocks.push(DocBlock::Paragraph(DocParagraph {
                    heading_level,
                    is_ocr_layer,
                    runs: para.runs,
                    align: para.align,
                    indent_left_pt: para.indent_left_pt,
                    indent_hanging_pt: para.indent_hanging_pt,
                    indent_first_line_pt: para.indent_first_line_pt,
                    line_spacing_pt: para.line_spacing_pt,
                    space_before_pt: para.space_before_pt,
                    space_after_pt: para.space_after_pt,
                    top_border: para.top_border,
                    bottom_border: para.bottom_border,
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
    if mixed_sizes {
        for &props in section_props.iter().skip(cur_section + 1) {
            blocks.push(DocBlock::SectionBreak(props));
        }
    }

    Ok(StructuredDocument {
        page_width_pt,
        page_height_pt,
        margins_pt,
        blocks,
        warnings,
    })
}

fn infer_page_margins(
    pages: &[ExtractedPage],
    body_font_size: f64,
    doc_body_pitch: Option<f64>,
) -> Option<DocPageMargins> {
    let first = pages.first()?;
    let page_w = first.width_pt;
    let page_h = first.height_pt;
    if page_w <= 16.0 || page_h <= 16.0 {
        return None;
    }

    let tail = doc_body_pitch.map_or(0.25 * body_font_size, |p| {
        (p - 0.95 * body_font_size).max(0.25 * body_font_size)
    });

    let mut min_left = f64::INFINITY;
    let mut min_right = f64::INFINITY;
    let mut min_top = f64::INFINITY;
    let mut min_bottom = f64::INFINITY;
    let mut saw_any = false;

    for page in pages {
        let page_has_horiz = page.spans.iter().any(|s| {
            !s.invisible && s.vertical_dir == 0 && s.text.chars().any(|c| !c.is_whitespace())
        });
        let mut p_x0 = f64::INFINITY;
        let mut p_x1 = f64::NEG_INFINITY;
        let mut p_y0 = f64::INFINITY;
        let mut p_y1 = f64::NEG_INFINITY;
        for span in &page.spans {
            if span.invisible
                || (page_has_horiz && span.vertical_dir != 0)
                || !span.text.chars().any(|c| !c.is_whitespace())
            {
                continue;
            }
            if span.x0 < 0.0
                || span.y0 < 0.0
                || span.x1 > page.width_pt + 2.0
                || span.y1 > page.height_pt + 2.0
            {
                continue;
            }
            let span_top = span
                .y0
                .min(span.baseline_y - 0.95 * span.font_size_pt)
                .max(0.0);
            let span_bot = span.y1.max(span.baseline_y + tail).min(page.height_pt);
            p_x0 = p_x0.min(span.x0);
            p_x1 = p_x1.max(span.x1);
            p_y0 = p_y0.min(span_top);
            p_y1 = p_y1.max(span_bot);
        }
        for img in &page.images {
            if img.x1 <= 0.0 || img.x0 >= page.width_pt || img.y1 <= 0.0 || img.y0 >= page.height_pt
            {
                continue;
            }
            p_x0 = p_x0.min(img.x0.max(0.0));
            p_x1 = p_x1.max(img.x1.min(page.width_pt));
            p_y0 = p_y0.min(img.y0.max(0.0));
            p_y1 = p_y1.max(img.y1.min(page.height_pt));
        }
        if !p_x0.is_finite() {
            continue;
        }
        saw_any = true;
        min_left = min_left.min(p_x0);
        if p_x1 > page.width_pt * 0.55 {
            min_right = min_right.min((page.width_pt - p_x1).max(0.0));
        }
        min_top = min_top.min(p_y0);
        if p_y1 > page.height_pt * 0.65 {
            min_bottom = min_bottom.min((page.height_pt - p_y1).max(0.0));
        }
    }

    if !saw_any {
        return None;
    }

    let min_lr = if page_w < 300.0 { 4.0 } else { 18.0 };
    let min_tb = if page_h < 300.0 { 4.0 } else { 18.0 };
    let max_lr = (page_w * 0.25).clamp(min_lr, 144.0);
    let max_tb = (page_h * 0.20).clamp(min_tb, 144.0);
    let mut left = min_left.clamp(min_lr, max_lr);
    let mut right = if min_right.is_finite() {
        min_right.clamp(min_lr, max_lr)
    } else {
        left
    };
    let mut top = min_top.clamp(min_tb, max_tb);
    let mut bottom = if min_bottom.is_finite() {
        min_bottom.clamp(min_tb, max_tb)
    } else {
        top
    };
    let max_lr_sum = (page_w * 0.45).max(min_lr * 2.0);
    if left + right > max_lr_sum {
        let scale = max_lr_sum / (left + right);
        left = (left * scale).max(min_lr);
        right = (right * scale).max(min_lr);
    }
    let max_tb_sum = (page_h * 0.40).max(min_tb * 2.0);
    if top + bottom > max_tb_sum {
        let scale = max_tb_sum / (top + bottom);
        top = (top * scale).max(min_tb);
        bottom = (bottom * scale).max(min_tb);
    }

    Some(DocPageMargins {
        top,
        right,
        bottom,
        left,
    })
}

fn refine_document_formatting(
    positioned: &mut [PositionedBlock],
    body_font_size: f64,
) -> Option<f64> {
    let doc_body_pitch = compute_doc_body_line_pitch(positioned, body_font_size);
    promote_two_line_justified_paragraphs(positioned);
    apply_line_spacing_defaults(positioned, body_font_size, doc_body_pitch);
    recompute_inter_block_space_after(positioned, body_font_size);
    doc_body_pitch
}

fn compute_doc_body_line_pitch(positioned: &[PositionedBlock], body_font_size: f64) -> Option<f64> {
    let mut pitches = Vec::new();
    for item in positioned {
        if let PendingBlockKind::Paragraph(para) = &item.block
            && !is_ocr_pending_para(para)
            && para.line_count >= 2
            && (para.dominant_font_size - body_font_size).abs() <= 1.0
            && let Some(ls) = para.line_spacing_pt
            && ls > 0.9 * body_font_size
            && ls < 2.8 * body_font_size
        {
            pitches.push(ls);
        }
    }
    if pitches.is_empty() {
        return None;
    }
    pitches.sort_by(f64::total_cmp);
    Some(pitches[pitches.len() / 2])
}

fn promote_two_line_justified_paragraphs(positioned: &mut [PositionedBlock]) {
    let mut justified_pages = std::collections::BTreeSet::new();
    for item in positioned.iter() {
        if let PendingBlockKind::Paragraph(para) = &item.block
            && para.line_count >= 3
            && para.align == Some("both")
        {
            justified_pages.insert(item.page_index);
        }
    }
    for item in positioned.iter_mut() {
        if justified_pages.contains(&item.page_index)
            && let PendingBlockKind::Paragraph(para) = &mut item.block
            && !is_ocr_pending_para(para)
            && para.line_count == 2
            && para.align.is_none()
            && (para.page_col_x1 - para.first_line_x1).abs() <= 3.5
        {
            para.align = Some("both");
        }
    }
}

fn is_stacked_below(prev: &PositionedBlock, next: &PositionedBlock) -> bool {
    if prev.page_index != next.page_index || next.y0 + 1.0 < prev.y0 {
        return false;
    }
    let x_overlap = next.x1 >= prev.x0 - 12.0 && next.x0 <= prev.x1 + 12.0;
    if x_overlap {
        return true;
    }
    if let (PendingBlockKind::Paragraph(p), PendingBlockKind::Paragraph(n)) =
        (&prev.block, &next.block)
    {
        return matches!(p.align, Some("center")) || matches!(n.align, Some("center"));
    }
    false
}

fn apply_line_spacing_defaults(
    positioned: &mut [PositionedBlock],
    body_font_size: f64,
    doc_body_pitch: Option<f64>,
) {
    let Some(pitch) = doc_body_pitch else {
        return;
    };
    for idx in 0..positioned.len() {
        let next_same_size_delta = positioned.get(idx + 1).and_then(|next| {
            let cur = &positioned[idx];
            if !is_stacked_below(cur, next) {
                return None;
            }
            if let (PendingBlockKind::Paragraph(p), PendingBlockKind::Paragraph(n)) =
                (&cur.block, &next.block)
                && (p.dominant_font_size - n.dominant_font_size).abs() <= 1.0
            {
                let d = n.first_baseline_y - p.last_baseline_y;
                if d > 1.0 * p.dominant_font_size && d < pitch {
                    return Some(d);
                }
            }
            None
        });

        if let PendingBlockKind::Paragraph(para) = &mut positioned[idx].block
            && !is_ocr_pending_para(para)
            && para.line_spacing_pt.is_none()
            && para.line_count == 1
            && (para.dominant_font_size - body_font_size).abs() <= 1.0
            && !is_heading_candidate(para, body_font_size)
        {
            para.line_spacing_pt = Some(next_same_size_delta.unwrap_or(pitch));
        }
    }
}

fn is_signature_rule_table(block: &PendingBlockKind) -> bool {
    matches!(
        block,
        PendingBlockKind::Table(table)
            if !table.ruled
                && table.rows.iter().any(|row| {
                    row.cells
                        .iter()
                        .any(|cell| cell.top_border.is_some() || cell.bottom_border.is_some())
                })
    )
}

fn starts_with_join_suppressed_punct(para: &PendingParagraph) -> bool {
    para.runs
        .iter()
        .find(|r| !r.text.is_empty())
        .is_some_and(|r| {
            r.text
                .trim_start()
                .starts_with([',', '.', ';', ':', ')', ']', '’', '”', '—'])
        })
}

fn compute_inter_block_gap(
    prev_block: &PositionedBlock,
    prev: &PendingParagraph,
    next: Option<&PositionedBlock>,
    body_font_size: f64,
) -> f64 {
    let eff_h = prev
        .line_spacing_pt
        .unwrap_or(prev.dominant_font_size * DEFAULT_LINE_HEIGHT_FACTOR);
    let prev_is_heading = is_heading_candidate(prev, body_font_size);
    let Some(next) = next else {
        return 0.0;
    };
    if prev_block.page_index != next.page_index {
        return if prev_is_heading {
            0.0
        } else {
            prev.space_after_pt.min((body_font_size * 1.1).min(12.0))
        };
    }

    let next_is_punct = matches!(
        &next.block,
        PendingBlockKind::Paragraph(np) if starts_with_join_suppressed_punct(np)
    );
    let punct_gap = |max_fs: f64| {
        if prev_is_heading {
            (1.5 * max_fs).clamp(13.0, MAX_PARAGRAPH_GAP_PT)
        } else {
            (0.7 * max_fs)
                .max(0.45 * eff_h)
                .clamp(6.0, MAX_PARAGRAPH_GAP_PT)
        }
    };

    if is_stacked_below(prev_block, next) {
        if prev_is_heading {
            return if next_is_punct {
                let np_fs = match &next.block {
                    PendingBlockKind::Paragraph(np) => np.dominant_font_size,
                    _ => prev.dominant_font_size,
                };
                punct_gap(prev.dominant_font_size.max(np_fs).max(1.0))
            } else {
                0.0
            };
        }
        let raw = match &next.block {
            PendingBlockKind::Paragraph(np) => {
                let delta = np.first_baseline_y - prev.last_baseline_y;
                let asc_diff = 0.8 * (np.dominant_font_size - prev.dominant_font_size);
                let base = (delta - eff_h - asc_diff).max(0.0);
                if next_is_punct {
                    base.max(punct_gap(
                        prev.dominant_font_size.max(np.dominant_font_size).max(1.0),
                    ))
                } else {
                    base
                }
            }
            PendingBlockKind::Table(_) | PendingBlockKind::Image(_) => {
                let prev_bottom = prev.last_baseline_y - 0.8 * prev.dominant_font_size + eff_h;
                (next.y0 - prev_bottom).max(0.0)
            }
        };
        let max_gap = if is_signature_rule_table(&next.block) {
            MAX_SIGNATURE_GAP_PT
        } else {
            MAX_PARAGRAPH_GAP_PT
        };
        return if raw < 1.2 { 0.0 } else { raw.min(max_gap) };
    }

    if next_is_punct {
        return punct_gap(prev.dominant_font_size.max(1.0));
    }
    if prev_is_heading {
        0.0
    } else {
        prev.space_after_pt.min((body_font_size * 1.1).min(12.0))
    }
}

fn recompute_inter_block_space_after(positioned: &mut [PositionedBlock], body_font_size: f64) {
    let len = positioned.len();
    for idx in 0..len {
        let computed = match &positioned[idx].block {
            PendingBlockKind::Paragraph(prev) => compute_inter_block_gap(
                &positioned[idx],
                prev,
                positioned.get(idx + 1),
                body_font_size,
            ),
            _ => continue,
        };

        if let PendingBlockKind::Paragraph(prev) = &mut positioned[idx].block {
            prev.space_after_pt = computed;
        }
    }
}

pub(super) fn collect_page_blocks(
    page: &ExtractedPage,
    body_font_size: f64,
    cancel: &CancellationToken,
    warnings: &mut Vec<ImportWarning>,
    out: &mut Vec<PositionedBlock>,
) -> Result<Vec<bool>, IoError> {
    let has_visible_text = page
        .spans
        .iter()
        .any(|s| !s.invisible && s.text.chars().any(|c| !c.is_whitespace()));
    let has_invisible_text = page
        .spans
        .iter()
        .any(|s| s.invisible && s.text.chars().any(|c| !c.is_whitespace()));

    if !page.images.is_empty() && !has_visible_text && !has_invisible_text {
        warnings.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: Some("word/document.xml".to_owned()),
            message: format!(
                "page {}: OCR is disabled; scanned/image-only page preserved as embedded image",
                page.page_index + 1
            ),
        });
    }

    let visible_page = ExtractedPage {
        page_index: page.page_index,
        width_pt: page.width_pt,
        height_pt: page.height_pt,
        spans: page
            .spans
            .iter()
            .filter(|s| !s.invisible)
            .cloned()
            .collect(),
        rules: page.rules.clone(),
        images: page.images.clone(),
    };

    let (ruled_tables, mut consumed_spans, mut consumed_rules) =
        detect_ruled_tables(&visible_page, cancel, warnings)?;
    let (underlined_visible, underline_consumed) =
        detect_underline_rules(&visible_page, &consumed_rules);
    consumed_rules = underline_consumed;

    let (page_col_x0, page_col_x1) = compute_page_text_x_bounds(&visible_page);
    let sig_tables = detect_signature_rule_tables(
        &visible_page,
        body_font_size,
        page_col_x0,
        &mut consumed_spans,
        &mut consumed_rules,
    );

    let mut underlined_spans = vec![false; page.spans.len()];
    let mut visible_pos = 0usize;
    let mut remaining_spans: Vec<IndexedSpan<'_>> = Vec::new();
    let mut vertical_up_spans: Vec<IndexedSpan<'_>> = Vec::new();
    let mut vertical_down_spans: Vec<IndexedSpan<'_>> = Vec::new();
    let mut visible_boxes: Vec<(&ExtractedGlyphSpan, String)> = Vec::new();
    let mut invisible_spans: Vec<IndexedSpan<'_>> = Vec::new();
    for (orig_idx, span) in page.spans.iter().enumerate() {
        let non_ws = span.text.chars().any(|c| !c.is_whitespace());
        if span.invisible {
            if non_ws {
                invisible_spans.push(IndexedSpan {
                    orig_idx,
                    span,
                    underlined: false,
                });
            }
            continue;
        }
        let is_underlined = underlined_visible
            .get(visible_pos)
            .copied()
            .unwrap_or(false);
        let is_consumed = consumed_spans.get(visible_pos).copied().unwrap_or(false);
        underlined_spans[orig_idx] = is_underlined;
        visible_pos += 1;
        if non_ws {
            visible_boxes.push((span, normalize_ocr_cmp_text(&span.text)));
            if !is_consumed {
                let item = IndexedSpan {
                    orig_idx,
                    span,
                    underlined: is_underlined,
                };
                match span.vertical_dir {
                    1 => vertical_up_spans.push(item),
                    -1 => vertical_down_spans.push(item),
                    _ => remaining_spans.push(item),
                }
            }
        }
    }

    let regions = build_page_regions(
        &remaining_spans,
        page.width_pt,
        page.height_pt,
        (page_col_x0, page_col_x1),
        body_font_size,
        cancel,
        warnings,
    )?;

    let image_boxes: Vec<(f64, f64, f64, f64)> = page
        .images
        .iter()
        .map(|img| (img.x0, img.y0, img.x1, img.y1))
        .collect();
    let region_boxes: Vec<RegionBox> = regions.iter().map(|r| r.bounds.clone()).collect();
    let vertical_region_idx = regions.len();
    for (region_idx, region) in regions.into_iter().enumerate() {
        match region.kind {
            PageRegionKind::Lines(line_reg) => {
                let mut paras = merge_region_lines_into_paragraphs(
                    page.width_pt,
                    &line_reg,
                    None,
                    &image_boxes,
                );
                for para in paras.drain(..) {
                    let y0 = para.y0;
                    let x0 = para.x0;
                    let x1 = para.x1;
                    out.push(PositionedBlock {
                        page_index: page.page_index,
                        region_idx,
                        y0,
                        x0,
                        x1,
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
                    x1: region.bounds.x1,
                    block: PendingBlockKind::Table(table),
                });
            }
        }
    }

    append_vertical_paragraphs(&vertical_up_spans, 1, page, vertical_region_idx, out);
    append_vertical_paragraphs(&vertical_down_spans, -1, page, vertical_region_idx, out);

    let ocr_spans: Vec<IndexedSpan<'_>> = invisible_spans
        .into_iter()
        .filter(|item| !is_duplicate_of_visible(item.span, &visible_boxes))
        .collect();
    if !ocr_spans.is_empty() {
        let ocr_lines = cluster_spans_into_lines(&ocr_spans);
        let ocr_reg = RegionLines {
            col_x0: 0.0,
            col_x1: page.width_pt,
            lines: ocr_lines,
        };
        let ocr_paras = merge_region_lines_into_paragraphs(page.width_pt, &ocr_reg, None, &[]);
        for para in ocr_paras {
            let y0 = para.y0;
            let x0 = para.x0;
            let x1 = para.x1;
            let region_idx =
                assign_box_region(x0, y0, x1, y0 + para.dominant_font_size, &region_boxes);
            out.push(PositionedBlock {
                page_index: page.page_index,
                region_idx,
                y0,
                x0,
                x1,
                block: PendingBlockKind::Paragraph(para),
            });
        }
    }

    for rt in ruled_tables.into_iter().chain(sig_tables) {
        let region_idx = assign_box_region(rt.x0, rt.y0, rt.x1, rt.y1, &region_boxes);
        out.push(PositionedBlock {
            page_index: page.page_index,
            region_idx,
            y0: rt.y0,
            x0: rt.x0,
            x1: rt.x1,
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
            x1: img.x1,
            block: PendingBlockKind::Image(DocImage {
                width_pt: (img.x1 - img.x0).max(1.0),
                height_pt: (img.y1 - img.y0).max(1.0),
                width_px: img.width_px,
                height_px: img.height_px,
                png_bytes: img.png_bytes.clone(),
            }),
        });
    }

    Ok(underlined_spans)
}

fn is_ocr_pending_para(para: &PendingParagraph) -> bool {
    !para.runs.is_empty() && para.runs.iter().all(|r| r.hidden)
}

pub(super) fn project_vertical_span(
    span: &ExtractedGlyphSpan,
    dir: i8,
    page_w: f64,
    page_h: f64,
) -> ExtractedGlyphSpan {
    let mut out = span.clone();
    if dir == 1 {
        out.x0 = page_h - span.y1;
        out.x1 = page_h - span.y0;
        out.y0 = span.x0;
        out.y1 = span.x1;
        out.baseline_y = span.baseline_x;
        out.baseline_x = page_h - span.baseline_y;
    } else {
        out.x0 = span.y0;
        out.x1 = span.y1;
        out.y0 = page_w - span.x1;
        out.y1 = page_w - span.x0;
        out.baseline_y = page_w - span.baseline_x;
        out.baseline_x = span.baseline_y;
    }
    out.vertical_dir = 0;
    out
}

fn unproject_vertical_bounds(
    para: &PendingParagraph,
    dir: i8,
    page_w: f64,
    page_h: f64,
) -> (f64, f64, f64) {
    if dir == 1 {
        let orig_x0 = para.y0;
        let orig_x1 = para.y0 + para.dominant_font_size;
        let orig_y0 = page_h - para.x1;
        (orig_x0, orig_y0, orig_x1)
    } else {
        let orig_x0 = page_w - para.y0 - para.dominant_font_size;
        let orig_x1 = page_w - para.y0;
        let orig_y0 = para.x0;
        (orig_x0, orig_y0, orig_x1)
    }
}

fn append_vertical_paragraphs(
    spans: &[IndexedSpan<'_>],
    dir: i8,
    page: &ExtractedPage,
    region_idx: usize,
    out: &mut Vec<PositionedBlock>,
) {
    if spans.is_empty() {
        return;
    }
    let projected: Vec<ExtractedGlyphSpan> = spans
        .iter()
        .map(|item| project_vertical_span(item.span, dir, page.width_pt, page.height_pt))
        .collect();
    let indexed: Vec<IndexedSpan<'_>> = spans
        .iter()
        .zip(&projected)
        .map(|(orig, span)| IndexedSpan {
            orig_idx: orig.orig_idx,
            span,
            underlined: orig.underlined,
        })
        .collect();
    let lines = cluster_spans_into_lines(&indexed);
    if lines.is_empty() {
        return;
    }
    let region_w = if dir == 1 {
        page.height_pt
    } else {
        page.width_pt
    };
    let region = RegionLines {
        col_x0: 0.0,
        col_x1: region_w,
        lines,
    };
    for mut para in merge_region_lines_into_paragraphs(region_w, &region, None, &[]) {
        let (x0, y0, x1) = unproject_vertical_bounds(&para, dir, page.width_pt, page.height_pt);
        para.align = None;
        para.indent_left_pt = 0.0;
        para.indent_hanging_pt = 0.0;
        para.indent_first_line_pt = 0.0;
        out.push(PositionedBlock {
            page_index: page.page_index,
            region_idx,
            y0,
            x0,
            x1,
            block: PendingBlockKind::Paragraph(para),
        });
    }
}

fn normalize_ocr_cmp_text(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_duplicate_of_visible(
    inv: &ExtractedGlyphSpan,
    visible_boxes: &[(&ExtractedGlyphSpan, String)],
) -> bool {
    if visible_boxes.is_empty() {
        return false;
    }
    let norm_inv = normalize_ocr_cmp_text(&inv.text);
    if norm_inv.is_empty() {
        return true;
    }
    let inv_w = (inv.x1 - inv.x0).max(0.0);
    let inv_h = (inv.y1 - inv.y0).max(0.0);
    if inv_w <= 0.0 || inv_h <= 0.0 {
        return false;
    }
    visible_boxes.iter().any(|(vis, norm_vis)| {
        if *norm_vis != norm_inv {
            return false;
        }
        let ov_w = (inv.x1.min(vis.x1) - inv.x0.max(vis.x0)).max(0.0);
        let ov_h = (inv.y1.min(vis.y1) - inv.y0.max(vis.y0)).max(0.0);
        let vis_w = (vis.x1 - vis.x0).max(0.0);
        let vis_h = (vis.y1 - vis.y0).max(0.0);
        let min_w = inv_w.min(vis_w).max(1e-6);
        let min_h = inv_h.min(vis_h).max(1e-6);
        ov_w / min_w > 0.5 && ov_h / min_h > 0.5
    })
}

fn compute_page_text_x_bounds(page: &ExtractedPage) -> (f64, f64) {
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    for span in &page.spans {
        if !span.text.chars().any(|c| !c.is_whitespace()) {
            continue;
        }
        min_x = min_x.min(span.x0);
        max_x = max_x.max(span.x1);
    }
    if min_x.is_finite() && max_x.is_finite() && max_x > min_x {
        (min_x, max_x)
    } else {
        (0.0, page.width_pt)
    }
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

    let has_y_neighbor = regions.iter().any(|r| y0 < r.y1 - 2.0 && y1 > r.y0 + 2.0);
    if !has_y_neighbor {
        for (idx, r) in regions.iter().enumerate() {
            if y0 < r.y0 {
                return idx;
            }
        }
        return regions.len().saturating_sub(1);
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
            if span.invisible {
                continue;
            }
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
    col_bounds: (f64, f64),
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
        col_x0: col_bounds.0,
        col_x1: col_bounds.1,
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
        push_lines_region(spans, ctx.col_x0, ctx.col_x1, out);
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
        split_vertical_pair(&left, &right, ctx, depth + 1, warnings, out)?;
        return Ok(());
    }

    if ctx.allow_whitespace_tables
        && try_extract_whitespace_tables_from_group(spans, ctx, depth, warnings, out)?
    {
        return Ok(());
    }

    if let Some((left, right)) = vert_cut {
        split_vertical_pair(&left, &right, ctx, depth + 1, warnings, out)?;
        return Ok(());
    }

    if let Some((top, bottom)) = try_widest_horizontal_y_cut(spans, tight_gap, ctx.body_font_size) {
        split_xy_regions(&top, ctx, depth + 1, warnings, out)?;
        split_xy_regions(&bottom, ctx, depth + 1, warnings, out)?;
        return Ok(());
    }

    push_lines_region(spans, ctx.col_x0, ctx.col_x1, out);
    Ok(())
}

fn split_vertical_pair<'a>(
    left: &[IndexedSpan<'a>],
    right: &[IndexedSpan<'a>],
    ctx: &RegionSplitCtx<'_>,
    depth: usize,
    warnings: &mut Vec<ImportWarning>,
    out: &mut Vec<PageRegionOutput>,
) -> Result<(), IoError> {
    let (lx0, lx1) = span_x_extent(left);
    let (rx0, rx1) = span_x_extent(right);
    let left_ctx = RegionSplitCtx {
        col_x0: lx0,
        col_x1: lx1,
        ..*ctx
    };
    let right_ctx = RegionSplitCtx {
        col_x0: rx0,
        col_x1: rx1,
        ..*ctx
    };
    split_xy_regions(left, &left_ctx, depth, warnings, out)?;
    split_xy_regions(right, &right_ctx, depth, warnings, out)?;
    Ok(())
}

fn span_x_extent(spans: &[IndexedSpan<'_>]) -> (f64, f64) {
    let x0 = spans
        .iter()
        .map(|s| s.span.x0)
        .fold(f64::INFINITY, f64::min);
    let x1 = spans
        .iter()
        .map(|s| s.span.x1)
        .fold(f64::NEG_INFINITY, f64::max);
    (x0, x1)
}

pub(super) fn push_lines_region(
    spans: &[IndexedSpan<'_>],
    col_x0: f64,
    col_x1: f64,
    out: &mut Vec<PageRegionOutput>,
) {
    let lines = cluster_spans_into_lines(spans);
    if lines.is_empty() {
        return;
    }
    let x0 = lines.iter().map(|l| l.x0).fold(f64::INFINITY, f64::min);
    let y0 = lines.iter().map(|l| l.y0).fold(f64::INFINITY, f64::min);
    let x1 = lines.iter().map(|l| l.x1).fold(f64::NEG_INFINITY, f64::max);
    let y1 = lines.iter().map(|l| l.y1).fold(f64::NEG_INFINITY, f64::max);
    out.push(PageRegionOutput {
        bounds: RegionBox { x0, y0, x1, y1 },
        kind: PageRegionKind::Lines(RegionLines {
            col_x0,
            col_x1,
            lines,
        }),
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
        let end = side
            .iter()
            .map(|s| s.span.x1)
            .fold(f64::NEG_INFINITY, f64::max);
        end - start
    };
    let (a, b) = (width(left), width(right));
    if a.min(b) < 72.0 && a.max(b) > 2.0 * a.min(b) {
        return false;
    }
    let marker_x = left[0].span.x0;
    if left
        .iter()
        .all(|item| (item.span.x0 - marker_x).abs() <= 2.0 && item.span.text.chars().count() == 1)
        && right.iter().any(|item| item.span.text.chars().count() > 1)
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
    let mut bands: Vec<_> = left
        .iter()
        .map(|item| (item.span, true))
        .chain(right.iter().map(|item| (item.span, false)))
        .collect();
    bands.sort_unstable_by(|a, b| a.0.y0.total_cmp(&b.0.y0));
    let mut bottom = [f64::NEG_INFINITY; 2];
    for (span, side) in bands {
        let margin = 0.25 * (span.y1 - span.y0).max(4.0);
        if span.y0 + margin < bottom[usize::from(!side)] {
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
