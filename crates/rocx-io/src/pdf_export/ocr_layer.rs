//! Invisible searchable CID text emission for preserved `PdfOcrLayer` paragraphs.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use krilla::surface::Surface;
use krilla::tagging::{ContentTag, SpanTag, Tag, TagGroup};
use rocx_fonts::{
    FontFallbackSpec, FontKey, FontRegistry, ShapedGlyph, ShapingOptions, segment_paragraph_runs,
    shape_run,
};
use rocx_layout::{BlockBox, DocumentLayout};
use rocx_paint_ir::{GlyphRunSemantics, PagePdfSemantics, PdfBlockRole, PositionedGlyph, Rgba8};
use rocx_store::{
    NodeKind, OoxmlElement, OoxmlPackage, XmlNamespace, project_final_paragraph_text,
};

use crate::CancellationToken;
use crate::error::IoError;
use crate::limits::{MAX_PDF_GLYPHS_PER_PAGE, MAX_PDF_TEXT_BYTES};
use crate::pdf_export::fonts::{
    CidEmbedContext, CidRunInput, PdfFontCache, try_draw_invisible_searchable_cid,
};
use crate::pdf_export::semantic::ParagraphOriginIndex;

const OCR_STYLE_ID: &str = "PdfOcrLayer";
const OCR_FONT_SIZE_PT: f32 = 4.0;
const OCR_LINE_STEP_PT: f32 = 9.0;

/// Single `PdfOcrLayer` paragraph scheduled for emission on a page.
pub(crate) struct OcrPageEntry {
    pub(crate) text: String,
    pub(crate) anchor: Option<(f32, f32)>,
    pub(crate) after_block_id: Option<u64>,
}

/// Collects text and optional preceding-block anchors of `PdfOcrLayer` paragraphs per page.
///
/// Regular Word `<w:vanish/>` runs without `PdfOcrLayer` are intentionally ignored so user
/// hidden text is never leaked into exported PDFs.
pub(crate) fn collect_ocr_layer_text_by_page(
    package: &OoxmlPackage,
    origins: &ParagraphOriginIndex,
    layout: &DocumentLayout,
    semantics: &[PagePdfSemantics],
) -> BTreeMap<usize, Vec<OcrPageEntry>> {
    let page_count = layout.pages.len();
    let mut out: BTreeMap<usize, Vec<OcrPageEntry>> = BTreeMap::new();
    if page_count == 0 {
        return out;
    }

    let emitted_doc_blocks = collect_emitted_doc_blocks(semantics);
    let mut block_last_page: BTreeMap<u64, usize> = BTreeMap::new();
    for &(page_idx, para_id) in origins.keys() {
        block_last_page.insert(para_id, page_idx);
    }
    let block_bottoms = index_block_bottoms(layout, &mut block_last_page);

    let body = find_body_element(&package.main_part().root);
    let mut current_page = 0usize;
    let mut last_visible_anchor: Option<(usize, f32, f32)> = None;
    let mut last_block_id: Option<(usize, u64)> = None;
    let mut total_bytes = 0usize;
    for child in &body.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.kind == NodeKind::Table {
            if let Some(&mapped_page) = block_last_page.get(&elem.id.0) {
                let target_page = mapped_page.min(page_count.saturating_sub(1));
                if target_page != current_page {
                    current_page = target_page;
                    last_visible_anchor = None;
                    last_block_id = None;
                }
            }
            if emitted_doc_blocks
                .get(current_page)
                .is_some_and(|set| set.contains(&elem.id.0))
            {
                last_block_id = Some((current_page, elem.id.0));
            }
            if let Some(&(ax, ay)) = block_bottoms.get(&(current_page, elem.id.0)) {
                last_visible_anchor = Some((current_page, ax, ay));
            }
            continue;
        }
        if elem.kind != NodeKind::Paragraph {
            continue;
        }
        if let Some(&mapped_page) = block_last_page.get(&elem.id.0) {
            let target_page = mapped_page.min(page_count.saturating_sub(1));
            if target_page != current_page {
                current_page = target_page;
                last_visible_anchor = None;
                last_block_id = None;
            }
        }
        if !has_ocr_layer_style(elem) {
            if emitted_doc_blocks
                .get(current_page)
                .is_some_and(|set| set.contains(&elem.id.0))
            {
                last_block_id = Some((current_page, elem.id.0));
            }
            if !project_final_paragraph_text(elem).trim().is_empty()
                && let Some(&(ax, ay)) = block_bottoms.get(&(current_page, elem.id.0))
            {
                last_visible_anchor = Some((current_page, ax, ay));
            }
            continue;
        }
        let text = project_final_paragraph_text(elem);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        total_bytes = total_bytes.saturating_add(trimmed.len());
        if total_bytes > MAX_PDF_TEXT_BYTES {
            break;
        }
        let anchor = last_visible_anchor
            .filter(|&(p, _, _)| p == current_page)
            .map(|(_, ax, ay)| (ax, ay));
        let after_block_id = last_block_id
            .filter(|&(p, _)| p == current_page)
            .map(|(_, id)| id);
        out.entry(current_page).or_default().push(OcrPageEntry {
            text: trimmed.to_owned(),
            anchor,
            after_block_id,
        });
    }

    out
}

fn collect_emitted_doc_blocks(semantics: &[PagePdfSemantics]) -> Vec<BTreeSet<u64>> {
    semantics
        .iter()
        .map(|page_sem| {
            let mut ids = BTreeSet::new();
            for block in &page_sem.blocks {
                if block.role == PdfBlockRole::Artifact {
                    continue;
                }
                let has_content = block.start_cmd < block.end_cmd
                    || (block.role == PdfBlockRole::Table && !block.children.is_empty());
                if !has_content {
                    continue;
                }
                if let Some((part, id)) = &block.source
                    && part.as_str() == "word/document.xml"
                {
                    ids.insert(id.0);
                }
            }
            ids
        })
        .collect()
}

fn index_block_bottoms(
    layout: &DocumentLayout,
    block_last_page: &mut BTreeMap<u64, usize>,
) -> BTreeMap<(usize, u64), (f32, f32)> {
    let mut out = BTreeMap::new();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            collect_block_bottoms(&col.blocks, page.page_index, 0, block_last_page, &mut out);
        }
    }
    out
}

fn collect_block_bottoms(
    blocks: &[BlockBox],
    page_index: usize,
    depth: usize,
    block_last_page: &mut BTreeMap<u64, usize>,
    out: &mut BTreeMap<(usize, u64), (f32, f32)>,
) {
    if depth >= 32 {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => {
                block_last_page.insert(para.paragraph_id.0, page_index);
                let x = if para.rect.x0.is_finite() {
                    para.rect.x0 as f32
                } else {
                    0.0
                };
                let y = if para.rect.y1.is_finite() {
                    para.rect.y1 as f32
                } else {
                    0.0
                };
                let entry = out
                    .entry((page_index, para.paragraph_id.0))
                    .or_insert((x, y));
                entry.1 = entry.1.max(y);
            }
            BlockBox::Table(tbl) => {
                block_last_page.insert(tbl.node_id.0, page_index);
                let x = if tbl.rect.x0.is_finite() {
                    tbl.rect.x0 as f32
                } else {
                    0.0
                };
                let y = if tbl.rect.y1.is_finite() {
                    tbl.rect.y1 as f32
                } else {
                    0.0
                };
                let entry = out.entry((page_index, tbl.node_id.0)).or_insert((x, y));
                entry.1 = entry.1.max(y);
                for row in tbl.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_block_bottoms(
                            &cell.blocks,
                            page_index,
                            depth + 1,
                            block_last_page,
                            out,
                        );
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn find_body_element(root: &OoxmlElement) -> &OoxmlElement {
    if root.kind == NodeKind::Body {
        return root;
    }
    for child in &root.children {
        if let Some(elem) = child.as_element()
            && elem.kind == NodeKind::Body
        {
            return elem;
        }
    }
    root
}

fn has_ocr_layer_style(para: &OoxmlElement) -> bool {
    for child in &para.children {
        let Some(ppr) = child.as_element() else {
            continue;
        };
        if ppr.kind != NodeKind::ParagraphProperties {
            continue;
        }
        for prop in &ppr.children {
            let Some(el) = prop.as_element() else {
                continue;
            };
            if el.is_wml("pStyle") && el.attr(&XmlNamespace::Wml, "val") == Some(OCR_STYLE_ID) {
                return true;
            }
        }
    }
    false
}

struct PreparedOcrSlice {
    font_key: u64,
    text: Arc<str>,
    glyphs: Vec<PositionedGlyph>,
    ranges: Box<[Range<usize>]>,
}

fn prepare_ocr_entry_runs(
    fonts: &FontRegistry,
    font_spec: &FontFallbackSpec<'_>,
    shape_opts: &ShapingOptions,
    para: &str,
    start_x: f32,
    start_y: f32,
    remaining_glyphs: usize,
) -> (Vec<PreparedOcrSlice>, f32) {
    let runs = segment_paragraph_runs(para, false, font_spec);
    let mut cursor_x = start_x;
    let mut used = 0usize;
    let mut prepared = Vec::new();
    for sr in runs {
        let Some(run_text) = para.get(sr.byte_range.clone()) else {
            continue;
        };
        if run_text.trim().is_empty() {
            cursor_x += OCR_FONT_SIZE_PT * 0.5;
            continue;
        }
        let is_rtl = (sr.bidi_level % 2) == 1;
        let Ok(shaped) = shape_run(fonts, run_text, font_spec, is_rtl, sr.script, shape_opts)
        else {
            continue;
        };
        let utf16_to_byte = build_utf16_to_byte_map(run_text);
        let cluster_spans = build_run_cluster_spans(&shaped.glyphs, &utf16_to_byte, run_text.len());
        let mut seen_clusters = BTreeSet::new();
        let mut local_x = cursor_x;
        for span in &shaped.font_spans {
            let slice = &shaped.glyphs[span.glyph_start..span.glyph_end];
            if slice.is_empty() {
                continue;
            }
            if used.saturating_add(slice.len()) > remaining_glyphs {
                break;
            }
            let ranges = ranges_for_glyph_slice(slice, &cluster_spans, &mut seen_clusters);
            let mut glyphs = Vec::with_capacity(slice.len());
            for g in slice {
                glyphs.push(PositionedGlyph {
                    glyph_id: g.glyph_id,
                    x: local_x + g.x_offset_pt as f32,
                    y: start_y - g.y_offset_pt as f32,
                });
                local_x += g.x_advance_pt as f32;
            }
            used = used.saturating_add(glyphs.len());
            prepared.push(PreparedOcrSlice {
                font_key: span.font_key.0,
                text: Arc::from(run_text),
                glyphs,
                ranges: ranges.into_boxed_slice(),
            });
        }
        cursor_x = local_x;
    }
    (prepared, cursor_x)
}

fn synthesize_actual_text_fallback_slice(
    fonts: &FontRegistry,
    font_spec: &FontFallbackSpec<'_>,
    shape_opts: &ShapingOptions,
    para: &str,
    start_x: f32,
    start_y: f32,
) -> Option<PreparedOcrSlice> {
    let sr = segment_paragraph_runs(" ", false, font_spec)
        .into_iter()
        .next()?;
    let shaped = shape_run(fonts, " ", font_spec, false, sr.script, shape_opts).ok()?;
    let span = shaped.font_spans.first()?;
    let glyph = shaped.glyphs.get(span.glyph_start)?;
    let byte_range = 0..para.len();
    Some(PreparedOcrSlice {
        font_key: span.font_key.0,
        text: Arc::from(para),
        glyphs: vec![PositionedGlyph {
            glyph_id: glyph.glyph_id,
            x: start_x,
            y: start_y,
        }],
        ranges: Box::new([byte_range]),
    })
}

/// Emits zero-opacity searchable CID text for `PdfOcrLayer` paragraphs belonging to one page.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_ocr_layer_on_page(
    surface: &mut Surface<'_>,
    fonts: &FontRegistry,
    font_cache: &mut PdfFontCache,
    outlined_fonts: &BTreeSet<FontKey>,
    embed_subset_fonts: bool,
    enable_tagging: bool,
    entries: &[OcrPageEntry],
    page_has_visible_text: bool,
    cancel: &CancellationToken,
) -> Result<Vec<(Option<u64>, TagGroup)>, IoError> {
    let mut tag_groups = Vec::new();
    if !embed_subset_fonts || entries.is_empty() {
        return Ok(tag_groups);
    }
    let font_spec = FontFallbackSpec {
        ascii: Some("Carlito"),
        h_ansi: Some("Carlito"),
        east_asia: None,
        cs: None,
        hint: None,
    };
    let shape_opts = ShapingOptions {
        font_size_pt: f64::from(OCR_FONT_SIZE_PT),
        ..ShapingOptions::default()
    };
    let anchored_mode = page_has_visible_text;
    // Pure scanned OCR pages step monotonically downward by >2.2 * font_size_pt so consecutive
    // OCR paragraphs preserve reading order. Mixed pages anchor each OCR paragraph right below
    // its preceding visible paragraph and advance horizontally within the same anchor slot.
    let mut baseline_y = OCR_LINE_STEP_PT;
    let mut prev_anchor: Option<Option<(f32, f32)>> = None;
    let mut group_x = 0.0_f32;
    let mut emitted_glyphs = 0usize;
    let mut cid_ctx = CidEmbedContext {
        font_cache,
        outlined_fonts,
        embed_subset_fonts,
    };

    for entry in entries {
        cancel.check()?;
        if emitted_glyphs >= MAX_PDF_GLYPHS_PER_PAGE {
            break;
        }
        let para = entry.text.as_str();
        let (start_x, start_y) = if anchored_mode {
            let same_group = prev_anchor == Some(entry.anchor);
            prev_anchor = Some(entry.anchor);
            match entry.anchor {
                Some((ax, ay)) => {
                    let y = ay + 1.5;
                    let x = if same_group { group_x } else { ax };
                    (x, y)
                }
                None => {
                    let x = if same_group { group_x } else { 0.0 };
                    (x, 2.0)
                }
            }
        } else {
            (0.0, baseline_y)
        };
        let remaining = MAX_PDF_GLYPHS_PER_PAGE.saturating_sub(emitted_glyphs);
        let (mut prepared, cursor_x) = prepare_ocr_entry_runs(
            fonts,
            &font_spec,
            &shape_opts,
            para,
            start_x,
            start_y,
            remaining,
        );
        if prepared.is_empty()
            && enable_tagging
            && remaining > 0
            && let Some(fallback) = synthesize_actual_text_fallback_slice(
                fonts,
                &font_spec,
                &shape_opts,
                para,
                start_x,
                start_y,
            )
        {
            prepared.push(fallback);
        }
        if prepared.is_empty() {
            continue;
        }
        if enable_tagging {
            let tag_id = surface.start_tagged(ContentTag::Span(
                SpanTag::empty().with_actual_text(Some(para)),
            ));
            for slice in &prepared {
                let sem = GlyphRunSemantics {
                    command_index: 0,
                    text: Arc::clone(&slice.text),
                    glyph_byte_ranges: slice.ranges.clone(),
                    paragraph_id: None,
                };
                let input = CidRunInput {
                    font_key: slice.font_key,
                    size_pt: OCR_FONT_SIZE_PT,
                    color: Rgba8::BLACK,
                    synthesis_flags: 0,
                    glyphs: &slice.glyphs,
                    semantics: Some(&sem),
                };
                let _ = try_draw_invisible_searchable_cid(surface, fonts, &mut cid_ctx, &input);
                emitted_glyphs = emitted_glyphs.saturating_add(slice.glyphs.len());
            }
            surface.end_tagged();
            tag_groups.push((
                entry.after_block_id,
                TagGroup::with_children(Tag::P, vec![tag_id.into()]),
            ));
        } else {
            for slice in &prepared {
                let sem = GlyphRunSemantics {
                    command_index: 0,
                    text: Arc::clone(&slice.text),
                    glyph_byte_ranges: slice.ranges.clone(),
                    paragraph_id: None,
                };
                let input = CidRunInput {
                    font_key: slice.font_key,
                    size_pt: OCR_FONT_SIZE_PT,
                    color: Rgba8::BLACK,
                    synthesis_flags: 0,
                    glyphs: &slice.glyphs,
                    semantics: Some(&sem),
                };
                let _ = try_draw_invisible_searchable_cid(surface, fonts, &mut cid_ctx, &input);
                emitted_glyphs = emitted_glyphs.saturating_add(slice.glyphs.len());
            }
        }
        if anchored_mode {
            group_x = cursor_x + 4.0;
        } else {
            baseline_y += OCR_LINE_STEP_PT;
        }
    }

    Ok(tag_groups)
}

fn build_run_cluster_spans(
    all_glyphs: &[ShapedGlyph],
    utf16_to_byte: &[usize],
    text_len: usize,
) -> BTreeMap<u32, Range<usize>> {
    let mut unique_clusters: Vec<u32> = all_glyphs.iter().map(|g| g.cluster_utf16).collect();
    unique_clusters.sort_unstable();
    unique_clusters.dedup();

    let mut cluster_spans: BTreeMap<u32, Range<usize>> = BTreeMap::new();
    for (pos, &cluster) in unique_clusters.iter().enumerate() {
        let start = utf16_offset_to_byte(utf16_to_byte, cluster).min(text_len);
        let end = if pos + 1 < unique_clusters.len() {
            utf16_offset_to_byte(utf16_to_byte, unique_clusters[pos + 1]).min(text_len)
        } else {
            text_len
        };
        cluster_spans.insert(cluster, start.min(end)..start.max(end));
    }

    cluster_spans
}

fn ranges_for_glyph_slice(
    slice: &[ShapedGlyph],
    cluster_spans: &BTreeMap<u32, Range<usize>>,
    seen_clusters: &mut BTreeSet<u32>,
) -> Vec<Range<usize>> {
    slice
        .iter()
        .map(|g| {
            let span = cluster_spans.get(&g.cluster_utf16).cloned().unwrap_or(0..0);
            if seen_clusters.insert(g.cluster_utf16) {
                span
            } else {
                span.start..span.start
            }
        })
        .collect()
}

fn build_utf16_to_byte_map(text: &str) -> Vec<usize> {
    let mut map = Vec::with_capacity(text.encode_utf16().count() + 1);
    for (byte_idx, ch) in text.char_indices() {
        let units = ch.len_utf16();
        for _ in 0..units {
            map.push(byte_idx);
        }
    }
    map.push(text.len());
    map
}

fn utf16_offset_to_byte(map: &[usize], utf16_idx: u32) -> usize {
    let idx = utf16_idx as usize;
    map.get(idx)
        .copied()
        .unwrap_or_else(|| *map.last().unwrap_or(&0))
}

#[cfg(test)]
mod tests;
