#![forbid(unsafe_code)]

//! Task 11 Layer-3 PDF export determinism suite (`rocx-print`).
//! Runs the full M2 OOXML corpus through `FontRegistry::new(DiscoveryMode::BundledOnly)` +
//! `layout_document_full` + `paint_document_layout(..., include_proofing_squiggles: false)` +
//! `render_display_lists_to_pdf_with_fonts`, asserts `%PDF-` / multi-page / image XObjects /
//! zero `SpellSquiggle` leakage, verifies byte-for-byte repeatability across isolated runs,
//! and pins the exact PDF SHA-256 digest.

#[path = "../../rocx-paint-ir/tests/common/m2_corpus.rs"]
mod m2_corpus;

use std::sync::Arc;

use rocx_contracts::ResourceLimits;
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{LayoutOptions, layout_document_full};
use rocx_paint_ir::painter::{PaintOptions, paint_document_layout};
use rocx_paint_ir::{DisplayCommand, Rgba8};
use rocx_print::render_display_lists_to_pdf_with_fonts;
use rocx_proof::ProofEngine;
use rocx_store::OoxmlPackage;
use sha2::{Digest, Sha256};

fn export_corpus_pdf(docx_bytes: &[u8]) -> (usize, Vec<u8>) {
    let pkg = OoxmlPackage::from_bytes(docx_bytes, &ResourceLimits::DEFAULT)
        .expect("open corpus docx")
        .0;
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let mut proof = ProofEngine::new();
    let layout = layout_document_full(&pkg, &measurer, Some(&mut proof), &LayoutOptions::default())
        .expect("layout corpus");
    let painted = paint_document_layout(
        &layout,
        &pkg,
        &fonts,
        &PaintOptions {
            include_proofing_squiggles: false,
            include_selection_highlights: Vec::new(),
            paper_color: Rgba8::WHITE,
            ..PaintOptions::default()
        },
    )
    .expect("paint corpus");

    for page in &painted {
        assert!(
            !page
                .commands
                .iter()
                .any(|c| matches!(c, DisplayCommand::SpellSquiggle { .. })),
            "print display list must never leak SpellSquiggle on page {}",
            page.page_index
        );
    }

    let pdf = render_display_lists_to_pdf_with_fonts(&painted, &fonts).expect("render pdf");
    (painted.len(), pdf)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

const EXPECTED_PDF_PAGE_COUNT: usize = 5;
const EXPECTED_PDF_BYTES_LEN: usize = 2_483_247;
const EXPECTED_PDF_SHA256: &str =
    "1bdd4f779417b632c2123538e1259d61578585a4b5fec20998363192b3cd7a75";

#[test]
fn m2_corpus_pdf_export_is_deterministic_and_excludes_squiggles() {
    let docx_bytes = m2_corpus::build_m2_corpus_docx_bytes();

    let (page_count_a, pdf_a) = export_corpus_pdf(&docx_bytes);
    let (page_count_b, pdf_b) = export_corpus_pdf(&docx_bytes);
    assert_eq!(page_count_a, EXPECTED_PDF_PAGE_COUNT);
    assert_eq!(page_count_a, page_count_b);
    assert_eq!(pdf_a, pdf_b, "PDF output must be byte-for-byte identical");
    let actual_sha = sha256_hex(&pdf_a);
    assert_eq!(pdf_a.len(), EXPECTED_PDF_BYTES_LEN);

    assert!(pdf_a.starts_with(b"%PDF-"));
    let pdf_text = String::from_utf8_lossy(&pdf_a);
    assert!(pdf_text.contains("%%EOF"));
    assert!(
        pdf_text.contains("/XObject") || pdf_text.contains("/Subtype /Image"),
        "PDF must embed raster image XObjects"
    );
    let media_boxes = pdf_text.matches("/MediaBox").count();
    assert!(
        media_boxes >= page_count_a,
        "expected >= {page_count_a} PDF pages (/MediaBox), got {media_boxes}"
    );

    assert_eq!(actual_sha, EXPECTED_PDF_SHA256);
}
