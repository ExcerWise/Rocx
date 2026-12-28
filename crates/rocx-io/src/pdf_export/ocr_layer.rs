//! Invisible searchable CID text emission for preserved `PdfOcrLayer` paragraphs.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use krilla::surface::Surface;
use rocx_fonts::{
    FontFallbackSpec, FontKey, FontRegistry, ShapedGlyph, ShapingOptions, segment_paragraph_runs,
    shape_run,
};
use rocx_paint_ir::{GlyphRunSemantics, PositionedGlyph, Rgba8};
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

/// Collects text of `PdfOcrLayer`-styled paragraphs mapped to their nearest PDF page index.
///
/// Regular Word `<w:vanish/>` runs without `PdfOcrLayer` are intentionally ignored so user
/// hidden text is never leaked into exported PDFs.
pub(crate) fn collect_ocr_layer_text_by_page(
    package: &OoxmlPackage,
    origins: &ParagraphOriginIndex,
    page_count: usize,
) -> BTreeMap<usize, Vec<String>> {
    let mut out: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    if page_count == 0 {
        return out;
    }

    let mut para_to_page: BTreeMap<u64, usize> = BTreeMap::new();
    for &(page_idx, para_id) in origins.keys() {
        para_to_page.entry(para_id).or_insert(page_idx);
    }

    let body = find_body_element(&package.main_part().root);
    let mut current_page = 0usize;
    let mut total_bytes = 0usize;
    for child in &body.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if let Some(&mapped_page) = para_to_page.get(&elem.id.0) {
            current_page = mapped_page.min(page_count.saturating_sub(1));
        }
        if elem.kind != NodeKind::Paragraph || !has_ocr_layer_style(elem) {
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
        out.entry(current_page)
            .or_default()
            .push(trimmed.to_owned());
    }

    out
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

/// Emits zero-opacity searchable CID text for `PdfOcrLayer` paragraphs belonging to one page.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_ocr_layer_on_page(
    surface: &mut Surface<'_>,
    fonts: &FontRegistry,
    font_cache: &mut PdfFontCache,
    outlined_fonts: &BTreeSet<FontKey>,
    embed_subset_fonts: bool,
    paragraphs: &[String],
    _page_height_f32: f32,
    cancel: &CancellationToken,
) -> Result<(), IoError> {
    if !embed_subset_fonts || paragraphs.is_empty() {
        return Ok(());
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
    // Krilla uses top-down Y coordinates; step monotonically downward by >2.2 * font_size_pt
    // so consecutive OCR paragraphs preserve reading order and never merge or wrap-reverse.
    let mut baseline_y = OCR_LINE_STEP_PT;
    let mut emitted_glyphs = 0usize;
    let mut cid_ctx = CidEmbedContext {
        font_cache,
        outlined_fonts,
        embed_subset_fonts,
    };

    for para in paragraphs {
        cancel.check()?;
        if emitted_glyphs >= MAX_PDF_GLYPHS_PER_PAGE {
            break;
        }
        let runs = segment_paragraph_runs(para, false, &font_spec);
        let mut cursor_x = 0.0_f32;
        for sr in runs {
            let Some(run_text) = para.get(sr.byte_range.clone()) else {
                continue;
            };
            if run_text.trim().is_empty() {
                cursor_x += OCR_FONT_SIZE_PT * 0.5;
                continue;
            }
            let is_rtl = (sr.bidi_level % 2) == 1;
            let Ok(shaped) = shape_run(fonts, run_text, &font_spec, is_rtl, sr.script, &shape_opts)
            else {
                continue;
            };
            let utf16_to_byte = build_utf16_to_byte_map(run_text);
            let cluster_spans =
                build_run_cluster_spans(&shaped.glyphs, &utf16_to_byte, run_text.len());
            let mut seen_clusters = BTreeSet::new();
            let mut local_x = cursor_x;
            for span in &shaped.font_spans {
                let slice = &shaped.glyphs[span.glyph_start..span.glyph_end];
                if slice.is_empty() {
                    continue;
                }
                if emitted_glyphs.saturating_add(slice.len()) > MAX_PDF_GLYPHS_PER_PAGE {
                    break;
                }
                let ranges = ranges_for_glyph_slice(slice, &cluster_spans, &mut seen_clusters);
                let mut glyphs = Vec::with_capacity(slice.len());
                for g in slice {
                    let gx = local_x + g.x_offset_pt as f32;
                    let gy = baseline_y - g.y_offset_pt as f32;
                    glyphs.push(PositionedGlyph {
                        glyph_id: g.glyph_id,
                        x: gx,
                        y: gy,
                    });
                    local_x += g.x_advance_pt as f32;
                }
                let sem = GlyphRunSemantics {
                    command_index: 0,
                    text: Arc::from(run_text),
                    glyph_byte_ranges: ranges.into_boxed_slice(),
                    paragraph_id: None,
                };
                // `eligible_cid_semantics` requires non-zero input alpha; `try_draw_invisible_searchable_cid`
                // internally overrides the emitted PDF fill opacity to `0.0`.
                let input = CidRunInput {
                    font_key: span.font_key.0,
                    size_pt: OCR_FONT_SIZE_PT,
                    color: Rgba8::BLACK,
                    synthesis_flags: 0,
                    glyphs: &glyphs,
                    semantics: Some(&sem),
                };
                let _ = try_draw_invisible_searchable_cid(surface, fonts, &mut cid_ctx, &input);
                emitted_glyphs = emitted_glyphs.saturating_add(glyphs.len());
            }
            cursor_x = local_x;
        }
        baseline_y += OCR_LINE_STEP_PT;
    }

    Ok(())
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
