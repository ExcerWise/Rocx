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
    let bytes_unstripped =
        export_flattened_redacted_pdf(&[page1, page2], &opts_unstripped, &CancellationToken::new())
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

    const { assert!(12_000 <= MAX_IMAGE_DIMENSION_PX) };
    const { assert!(12_000_u64 * 12_000_u64 > MAX_RASTER_PIXELS) };
    let over_pixels = FlattenedPageBitmap {
        width_px: 12_000,
        height_px: 12_000,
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
