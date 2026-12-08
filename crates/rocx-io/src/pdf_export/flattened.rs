//! Zero-leak raster-only flattened PDF exporter for permanently redacted documents.

use std::panic::{AssertUnwindSafe, catch_unwind};

use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder as _};
use krilla::geom::Size;
use krilla::image::Image as KrillaImage;
use krilla::page::PageSettings;
use krilla::{Data, Document, SerializeSettings};
use rocx_contracts::{Points, RedactionPdfOptions};
use rocx_paint_ir::{MAX_IMAGE_DIMENSION_PX, MAX_RASTER_PIXELS};

use crate::cancel::CancellationToken;
use crate::error::IoError;
use crate::limits::MAX_PDF_PAGES;
use crate::pdf_export::writer::{narrow_finite_f32, panic_message};

/// Pre-rasterized straight-alpha `RGBA8` bitmap for a single page of a flattened PDF.
#[derive(Debug, Clone, PartialEq)]
pub struct FlattenedPageBitmap {
    /// Page width in typographic points (must be finite and positive).
    pub width_pt: f64,
    /// Page height in typographic points (must be finite and positive).
    pub height_pt: f64,
    /// Raster bitmap width in pixels (must be non-zero and `<= MAX_IMAGE_DIMENSION_PX`).
    pub width_px: u32,
    /// Raster bitmap height in pixels (must be non-zero and `<= MAX_IMAGE_DIMENSION_PX`).
    pub height_px: u32,
    /// Tightly packed row-major straight-alpha `RGBA8` bytes (`width_px * height_px * 4`).
    pub rgba8: Vec<u8>,
}

/// Exports pre-rasterized page bitmaps into a zero-leak raster-only PDF document.
///
/// Emits zero fonts, zero glyph runs, zero `/StructTreeRoot`, zero `/Outlines`, zero `/Annots`,
/// and strips `/Info` and XMP metadata when `opts.strip_all_metadata` is `true`.
pub fn export_flattened_redacted_pdf(
    pages: &[FlattenedPageBitmap],
    opts: &RedactionPdfOptions,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, IoError> {
    cancel.check()?;
    opts.validate()?;

    if pages.is_empty() {
        return Err(IoError::PdfExport(
            "cannot export flattened redacted PDF from zero pages".to_owned(),
        ));
    }
    if pages.len() > MAX_PDF_PAGES {
        return Err(IoError::LimitExceeded(format!(
            "flattened PDF page count {} exceeds {MAX_PDF_PAGES}",
            pages.len()
        )));
    }

    let mut validated = Vec::with_capacity(pages.len());
    for (idx, page) in pages.iter().enumerate() {
        cancel.check()?;
        validated.push(validate_flattened_page(idx, page)?);
    }

    match catch_unwind(AssertUnwindSafe(|| {
        render_flattened_pages_inner(pages, &validated, opts, cancel)
    })) {
        Ok(result) => result,
        Err(payload) => Err(IoError::PdfExport(format!(
            "flattened PDF serialization panicked: {}",
            panic_message(payload.as_ref())
        ))),
    }
}

fn validate_flattened_page(
    page_index: usize,
    page: &FlattenedPageBitmap,
) -> Result<(Size, PageSettings), IoError> {
    let width_pt = Points::new_finite(page.width_pt)
        .map_err(|err| IoError::PdfExport(err.to_string()))?
        .value();
    let height_pt = Points::new_finite(page.height_pt)
        .map_err(|err| IoError::PdfExport(err.to_string()))?
        .value();
    if width_pt <= 0.0 || height_pt <= 0.0 {
        return Err(IoError::PdfExport(format!(
            "flattened page {page_index} dimensions must be positive: width_pt={}, height_pt={}",
            page.width_pt, page.height_pt
        )));
    }

    let (Some(width_f32), Some(height_f32)) =
        (narrow_finite_f32(width_pt), narrow_finite_f32(height_pt))
    else {
        return Err(IoError::PdfExport(format!(
            "flattened page {page_index} dimensions overflow f32: width_pt={width_pt}, height_pt={height_pt}"
        )));
    };
    let size = Size::from_wh(width_f32, height_f32).ok_or_else(|| {
        IoError::PdfExport(format!(
            "flattened page {page_index} dimensions must be finite and positive: width_pt={width_pt}, height_pt={height_pt}"
        ))
    })?;
    let settings = PageSettings::from_wh(width_f32, height_f32).ok_or_else(|| {
        IoError::PdfExport(format!(
            "flattened page {page_index} settings invalid: width_pt={width_pt}, height_pt={height_pt}"
        ))
    })?;

    if page.width_px == 0 || page.height_px == 0 {
        return Err(IoError::PdfExport(format!(
            "flattened page {page_index} bitmap must have non-zero width and height"
        )));
    }
    if page.width_px > MAX_IMAGE_DIMENSION_PX || page.height_px > MAX_IMAGE_DIMENSION_PX {
        return Err(IoError::LimitExceeded(format!(
            "flattened page {page_index} dimensions {}x{} exceed max edge {MAX_IMAGE_DIMENSION_PX}",
            page.width_px, page.height_px
        )));
    }
    let pixels = u64::from(page.width_px).saturating_mul(u64::from(page.height_px));
    if pixels > MAX_RASTER_PIXELS {
        return Err(IoError::LimitExceeded(format!(
            "flattened page {page_index} pixel count {pixels} exceeds {MAX_RASTER_PIXELS}"
        )));
    }
    let expected = usize::try_from(pixels)
        .ok()
        .and_then(|p| p.checked_mul(4))
        .ok_or_else(|| {
            IoError::PdfExport(format!(
                "flattened page {page_index} RGBA8 buffer size overflow"
            ))
        })?;
    if page.rgba8.len() != expected {
        return Err(IoError::PdfExport(format!(
            "flattened page {page_index} RGBA8 byte length {} does not match {}x{} ({expected} bytes)",
            page.rgba8.len(),
            page.width_px,
            page.height_px
        )));
    }

    Ok((size, settings))
}

fn encode_rgba_to_png(page: &FlattenedPageBitmap) -> Result<Vec<u8>, IoError> {
    let mut png_bytes = Vec::new();
    PngEncoder::new(&mut png_bytes)
        .write_image(
            &page.rgba8,
            page.width_px,
            page.height_px,
            ExtendedColorType::Rgba8,
        )
        .map_err(|err| {
            IoError::PdfExport(format!(
                "failed to encode flattened page bitmap to PNG: {err}"
            ))
        })?;
    Ok(png_bytes)
}

fn render_flattened_pages_inner(
    pages: &[FlattenedPageBitmap],
    validated: &[(Size, PageSettings)],
    opts: &RedactionPdfOptions,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, IoError> {
    let settings = SerializeSettings {
        compress_content_streams: true,
        xmp_metadata: !opts.strip_all_metadata,
        enable_tagging: false,
        ..SerializeSettings::default()
    };
    let mut doc = Document::new_with(settings);

    for (page, (size, page_settings)) in pages.iter().zip(validated.iter()) {
        cancel.check()?;
        let png_bytes = encode_rgba_to_png(page)?;
        let kr_img = KrillaImage::from_png(Data::from(png_bytes), true).map_err(|msg| {
            IoError::PdfExport(format!(
                "failed to decode flattened PNG for PDF page: {msg}"
            ))
        })?;

        let mut pdf_page = doc.start_page_with(page_settings.clone());
        {
            let mut surface = pdf_page.surface();
            surface.draw_image(kr_img, *size);
            surface.finish();
        }
        pdf_page.finish();
    }

    doc.finish()
        .map_err(|err| IoError::PdfExport(format!("krilla flattened PDF error: {err:?}")))
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{EngineError, RedactionPdfOptions, RedactionStyle};
    use rocx_paint_ir::{MAX_IMAGE_DIMENSION_PX, MAX_RASTER_PIXELS};
    use rocx_store::{NodeKind, OoxmlElement, OoxmlNode, project_final_paragraph_text};

    use super::{FlattenedPageBitmap, export_flattened_redacted_pdf};
    use crate::limits::MAX_PDF_PAGES;
    use crate::pdf_import::collector::extract_pdf_pages;
    use crate::{CancellationToken, DocumentImporter, ImportOptions, IoError, PdfImporter};

    fn collect_kind<'a>(root: &'a OoxmlElement, kind: NodeKind, out: &mut Vec<&'a OoxmlElement>) {
        for child in &root.children {
            if let OoxmlNode::Element(el) = child {
                if el.kind == kind {
                    out.push(el);
                }
                collect_kind(el, kind, out);
            }
        }
    }

    fn collect_text_node_chars(root: &OoxmlElement) -> usize {
        let mut nodes = Vec::new();
        collect_kind(root, NodeKind::Text, &mut nodes);
        nodes
            .into_iter()
            .flat_map(|el| el.children.iter())
            .filter_map(|n| n.as_text())
            .map(|t| t.value.chars().count())
            .sum()
    }

    fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
        !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
    }

    fn synthetic_redacted_page_bitmap() -> FlattenedPageBitmap {
        let width_px = 128_u32;
        let height_px = 160_u32;
        let mut rgba8 = vec![255_u8; (width_px * height_px * 4) as usize];

        // Simulate painted text pixels in upper region and a solid black redaction box covering rows 40..90.
        for y in 16..28 {
            for x in 16..96 {
                let idx = ((y * width_px + x) * 4) as usize;
                rgba8[idx] = 24;
                rgba8[idx + 1] = 24;
                rgba8[idx + 2] = 24;
                rgba8[idx + 3] = 255;
            }
        }
        for y in 40..90 {
            for x in 12..116 {
                let idx = ((y * width_px + x) * 4) as usize;
                rgba8[idx] = 0;
                rgba8[idx + 1] = 0;
                rgba8[idx + 2] = 0;
                rgba8[idx + 3] = 255;
            }
        }

        FlattenedPageBitmap {
            width_pt: 612.0,
            height_pt: 792.0,
            width_px,
            height_px,
            rgba8,
        }
    }

    #[test]
    fn flattened_redacted_pdf_contains_zero_extractable_text_fonts_tags_or_metadata() {
        let page = synthetic_redacted_page_bitmap();
        let opts = RedactionPdfOptions {
            dpi: 150,
            style: RedactionStyle::Black,
            strip_all_metadata: true,
        };
        let cancel = CancellationToken::new();

        let pdf_bytes = export_flattened_redacted_pdf(&[page], &opts, &cancel)
            .expect("flattened redacted PDF export must succeed");
        assert!(
            pdf_bytes.starts_with(b"%PDF-1."),
            "expected valid PDF header"
        );
        assert!(
            contains_subslice(&pdf_bytes, b"%%EOF"),
            "expected PDF EOF trailer"
        );

        for forbidden in [
            b"/StructTreeRoot".as_slice(),
            b"/Outlines".as_slice(),
            b"/Annots".as_slice(),
            b"/Font".as_slice(),
            b"/Info".as_slice(),
            b"/Metadata".as_slice(),
            b"SecretAuthor".as_slice(),
        ] {
            assert!(
                !contains_subslice(&pdf_bytes, forbidden),
                "flattened redacted PDF must not contain {:?}",
                String::from_utf8_lossy(forbidden)
            );
        }

        let imported = PdfImporter
            .import(&pdf_bytes, &ImportOptions::default())
            .expect("PdfImporter must parse flattened PDF cleanly");
        let doc_root = &imported.package.main_part().root;
        let mut paragraphs = Vec::new();
        collect_kind(doc_root, NodeKind::Paragraph, &mut paragraphs);
        let mut drawings = Vec::new();
        collect_kind(doc_root, NodeKind::Drawing, &mut drawings);

        let text_node_chars = collect_text_node_chars(doc_root);
        let extracted_chars: usize = paragraphs
            .iter()
            .map(|p| {
                project_final_paragraph_text(p)
                    .chars()
                    .filter(|&c| c != '\u{FFFC}')
                    .count()
            })
            .sum();
        let text_paragraphs = paragraphs
            .iter()
            .filter(|p| {
                project_final_paragraph_text(p)
                    .chars()
                    .any(|c| c != '\u{FFFC}' && !c.is_whitespace())
            })
            .count();

        assert_eq!(text_node_chars, 0, "expected 0 <w:t> text characters");
        assert_eq!(extracted_chars, 0, "expected 0 extracted text characters");
        assert_eq!(text_paragraphs, 0, "expected 0 non-empty text paragraphs");
        assert_eq!(drawings.len(), 1, "expected 1 full-page flattened drawing");

        let parsed_pdf = hayro_syntax::Pdf::new(std::sync::Arc::new(pdf_bytes)).expect("parse PDF");
        let extracted_pages =
            extract_pdf_pages(&parsed_pdf, &ImportOptions::default()).expect("extract pages");
        assert_eq!(extracted_pages.len(), 1);
        assert!(extracted_pages[0].spans.is_empty());
        assert!(extracted_pages[0].rules.is_empty());
        assert_eq!(extracted_pages[0].images.len(), 1);
    }

    #[test]
    fn flattened_pdf_multi_page_preserves_dimensions_and_metadata_toggle() {
        let page1 = FlattenedPageBitmap {
            width_pt: 612.0,
            height_pt: 792.0,
            width_px: 16,
            height_px: 20,
            rgba8: vec![255_u8; 16 * 20 * 4],
        };
        let page2 = FlattenedPageBitmap {
            width_pt: 595.0,
            height_pt: 842.0,
            width_px: 12,
            height_px: 18,
            rgba8: vec![0_u8; 12 * 18 * 4],
        };

        let opts_stripped = RedactionPdfOptions::default();
        let bytes_a = export_flattened_redacted_pdf(
            &[page1.clone(), page2.clone()],
            &opts_stripped,
            &CancellationToken::new(),
        )
        .expect("multi-page stripped export");
        let bytes_b = export_flattened_redacted_pdf(
            &[page1.clone(), page2.clone()],
            &opts_stripped,
            &CancellationToken::new(),
        )
        .expect("deterministic repeat export");
        assert_eq!(
            bytes_a, bytes_b,
            "flattened PDF output must be deterministic"
        );
        assert!(!contains_subslice(&bytes_a, b"/Metadata"));

        let parsed = hayro_syntax::Pdf::new(std::sync::Arc::new(bytes_a)).expect("parse PDF");
        assert_eq!(parsed.pages().len(), 2);
        assert_eq!(parsed.pages()[0].render_dimensions(), (612.0, 792.0));
        assert_eq!(parsed.pages()[1].render_dimensions(), (595.0, 842.0));

        let opts_unstripped = RedactionPdfOptions {
            strip_all_metadata: false,
            ..RedactionPdfOptions::default()
        };
        let bytes_unstripped = export_flattened_redacted_pdf(
            &[page1, page2],
            &opts_unstripped,
            &CancellationToken::new(),
        )
        .expect("unstripped export");
        assert!(contains_subslice(&bytes_unstripped, b"/Metadata"));
        assert!(!contains_subslice(&bytes_unstripped, b"/Font"));
        assert!(!contains_subslice(&bytes_unstripped, b"/StructTreeRoot"));
    }

    #[test]
    fn flattened_pdf_validates_options_dimensions_limits_and_cancellation() {
        let valid = FlattenedPageBitmap {
            width_pt: 612.0,
            height_pt: 792.0,
            width_px: 2,
            height_px: 2,
            rgba8: vec![255_u8; 16],
        };

        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert!(matches!(
            export_flattened_redacted_pdf(
                std::slice::from_ref(&valid),
                &RedactionPdfOptions::default(),
                &cancelled,
            ),
            Err(IoError::Cancelled)
        ));

        let bad_dpi_low = RedactionPdfOptions {
            dpi: 71,
            ..RedactionPdfOptions::default()
        };
        assert!(matches!(
            export_flattened_redacted_pdf(
                std::slice::from_ref(&valid),
                &bad_dpi_low,
                &CancellationToken::new(),
            ),
            Err(IoError::Engine(EngineError::InvalidDimension(_)))
        ));

        let bad_dpi_high = RedactionPdfOptions {
            dpi: 301,
            ..RedactionPdfOptions::default()
        };
        assert!(matches!(
            export_flattened_redacted_pdf(
                std::slice::from_ref(&valid),
                &bad_dpi_high,
                &CancellationToken::new(),
            ),
            Err(IoError::Engine(EngineError::InvalidDimension(_)))
        ));

        assert!(matches!(
            export_flattened_redacted_pdf(
                &[],
                &RedactionPdfOptions::default(),
                &CancellationToken::new()
            ),
            Err(IoError::PdfExport(_))
        ));

        let too_many_pages = vec![valid.clone(); MAX_PDF_PAGES + 1];
        assert!(matches!(
            export_flattened_redacted_pdf(
                &too_many_pages,
                &RedactionPdfOptions::default(),
                &CancellationToken::new(),
            ),
            Err(IoError::LimitExceeded(_))
        ));

        for (w_pt, h_pt) in [
            (0.0, 792.0),
            (-1.0, 792.0),
            (612.0, 0.0),
            (f64::NAN, 792.0),
            (612.0, f64::INFINITY),
            (f64::MAX, 792.0),
        ] {
            let mut bad_page = valid.clone();
            bad_page.width_pt = w_pt;
            bad_page.height_pt = h_pt;
            assert!(
                matches!(
                    export_flattened_redacted_pdf(
                        &[bad_page],
                        &RedactionPdfOptions::default(),
                        &CancellationToken::new(),
                    ),
                    Err(IoError::PdfExport(_))
                ),
                "expected PdfExport error for page dimensions ({w_pt}, {h_pt})"
            );
        }

        let zero_px = FlattenedPageBitmap {
            width_px: 0,
            height_px: 2,
            rgba8: Vec::new(),
            ..valid.clone()
        };
        assert!(matches!(
            export_flattened_redacted_pdf(
                &[zero_px],
                &RedactionPdfOptions::default(),
                &CancellationToken::new(),
            ),
            Err(IoError::PdfExport(_))
        ));

        let over_edge = FlattenedPageBitmap {
            width_px: MAX_IMAGE_DIMENSION_PX + 1,
            height_px: 1,
            rgba8: Vec::new(),
            ..valid.clone()
        };
        assert!(matches!(
            export_flattened_redacted_pdf(
                &[over_edge],
                &RedactionPdfOptions::default(),
                &CancellationToken::new(),
            ),
            Err(IoError::LimitExceeded(_))
        ));

        const { assert!(5_000 <= MAX_IMAGE_DIMENSION_PX) };
        const { assert!(5_000_u64 * 5_000_u64 > MAX_RASTER_PIXELS) };
        let over_pixels = FlattenedPageBitmap {
            width_px: 5_000,
            height_px: 5_000,
            rgba8: Vec::new(),
            ..valid.clone()
        };
        assert!(matches!(
            export_flattened_redacted_pdf(
                &[over_pixels],
                &RedactionPdfOptions::default(),
                &CancellationToken::new(),
            ),
            Err(IoError::LimitExceeded(_))
        ));

        let bad_len = FlattenedPageBitmap {
            width_px: 2,
            height_px: 2,
            rgba8: vec![255_u8; 12],
            ..valid
        };
        assert!(matches!(
            export_flattened_redacted_pdf(
                &[bad_len],
                &RedactionPdfOptions::default(),
                &CancellationToken::new(),
            ),
            Err(IoError::PdfExport(_))
        ));
    }
}
