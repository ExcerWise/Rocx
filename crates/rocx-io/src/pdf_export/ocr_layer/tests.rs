use rocx_contracts::ImportWarningKind;
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_paint_ir::Rgba8;

use crate::ImportOptions;
use crate::pdf_export::{ExportContext, ExportOptions, export_document_to_pdf};
use crate::pdf_import::docx_builder::build_docx_from_structure;
use crate::pdf_import::import_pdf_to_docx;
use crate::pdf_import::structure::{DocBlock, DocParagraph, DocRun, StructuredDocument};

fn build_scanned_pdf_with_3tr_ocr(ocr_text: &str) -> Vec<u8> {
    let img_data: &[u8] = &[255; 12];
    let img_obj = format!(
        "<< /Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {} >>\nstream\n{}\nendstream",
        img_data.len(),
        String::from_utf8_lossy(img_data)
    );
    let content = format!(
        "q 200 0 0 200 50 500 cm /Im1 Do Q\nBT /F1 12 Tf 3 Tr 72 600 Td ({ocr_text}) Tj ET"
    );
    let content_obj = format!(
        "<< /Length {} >>\nstream\n{content}\nendstream",
        content.len()
    );
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> /XObject << /Im1 5 0 R >> >> /Contents 4 0 R >>".to_owned(),
        content_obj,
        img_obj,
    ];
    let mut pdf = Vec::from(b"%PDF-1.7\n".as_slice());
    let mut offsets = Vec::with_capacity(objs.len());
    for (i, body) in objs.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f\r\n", objs.len() + 1).as_bytes());
    for off in offsets {
        pdf.extend_from_slice(format!("{off:010} 00000 n\r\n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    pdf
}

#[test]
fn pdf_3tr_ocr_layer_round_trips_hidden_and_suppresses_no_ocr_warning() {
    let src_pdf = build_scanned_pdf_with_3tr_ocr("SecretScanToken");
    let imported = import_pdf_to_docx(&src_pdf, &ImportOptions::default()).expect("import ocr pdf");
    assert!(
        !imported
            .warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("OCR is disabled")),
        "3 Tr OCR page must not warn OCR disabled: {:?}",
        imported.warnings
    );
    let doc_xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(imported.package.main_part()).unwrap())
            .unwrap();
    assert!(
        doc_xml.contains(r#"<w:pStyle w:val="PdfOcrLayer"/>"#),
        "{doc_xml}"
    );
    assert!(doc_xml.contains("<w:vanish/>"), "{doc_xml}");
    assert!(doc_xml.contains("SecretScanToken"), "{doc_xml}");

    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let ctx = ExportContext {
        package: &imported.package,
        layout: None,
        fonts: Some(&fonts),
    };
    let (exported_pdf, _) =
        export_document_to_pdf(&ctx, &ExportOptions::default()).expect("export");
    let reloaded = import_pdf_to_docx(&exported_pdf, &ImportOptions::default()).expect("reload");
    let reloaded_xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(reloaded.package.main_part()).unwrap())
            .unwrap();
    assert!(
        reloaded_xml.contains("SecretScanToken"),
        "OCR text must survive PDF export and reload: {reloaded_xml}"
    );
    assert!(
        reloaded_xml.contains(r#"<w:pStyle w:val="PdfOcrLayer"/>"#),
        "reloaded zero-opacity OCR text must stay classified as PdfOcrLayer: {reloaded_xml}"
    );
    assert!(
        reloaded_xml.contains("<w:vanish/>"),
        "reloaded zero-opacity OCR text must remain hidden: {reloaded_xml}"
    );
}

#[test]
fn regular_vanish_text_without_pdf_ocr_layer_is_not_exported_to_pdf() {
    let make_para = |text: &str, is_ocr_layer: bool| {
        DocBlock::Paragraph(DocParagraph {
            heading_level: None,
            is_ocr_layer,
            runs: vec![DocRun {
                text: text.to_owned(),
                font_family: "Carlito".to_owned(),
                font_size_pt: 11.0,
                bold: false,
                italic: false,
                underline: false,
                hidden: true,
                color: Rgba8::BLACK,
            }],
            align: None,
            indent_left_pt: 0.0,
            indent_hanging_pt: 0.0,
            indent_first_line_pt: 0.0,
            line_spacing_pt: None,
            space_before_pt: 0.0,
            space_after_pt: 0.0,
            top_border: None,
            bottom_border: None,
        })
    };
    let doc = StructuredDocument {
        page_width_pt: 612.0,
        page_height_pt: 792.0,
        margins_pt: None,
        blocks: vec![
            make_para("CONFIDENTIAL_HIDDEN", false),
            make_para("ALLOWED_OCR", true),
        ],
        warnings: Vec::new(),
    };
    let built = build_docx_from_structure(&doc, &ImportOptions::default()).expect("build docx");

    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let ctx = ExportContext {
        package: &built.package,
        layout: None,
        fonts: Some(&fonts),
    };
    let (pdf_bytes, _) = export_document_to_pdf(&ctx, &ExportOptions::default()).expect("export");
    let reloaded = import_pdf_to_docx(&pdf_bytes, &ImportOptions::default()).expect("reload");
    let reloaded_xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(reloaded.package.main_part()).unwrap())
            .unwrap();
    assert!(
        !reloaded_xml.contains("CONFIDENTIAL_HIDDEN"),
        "regular vanish text must not leak into exported PDF: {reloaded_xml}"
    );
    assert!(
        reloaded_xml.contains("ALLOWED_OCR"),
        "PdfOcrLayer text must be exported as searchable overlay: {reloaded_xml}"
    );
}

#[test]
fn ocr_layer_preserves_multi_paragraph_order_hyphens_and_non_ascii_words() {
    let ocr_lines = [
        "REPU\u{00DF}LIKA E SHQIP\u{00CB}RIS\u{00CB}",
        "UNIVERSITETI I ARTEVE",
        "FIRST-LINE COVID-",
        "SECOND-LINE 19",
        "THIRD-LINE END",
    ];
    let doc = StructuredDocument {
        page_width_pt: 612.0,
        page_height_pt: 792.0,
        margins_pt: None,
        blocks: ocr_lines
            .iter()
            .map(|line| {
                DocBlock::Paragraph(DocParagraph {
                    heading_level: None,
                    is_ocr_layer: true,
                    runs: vec![DocRun {
                        text: (*line).to_owned(),
                        font_family: "Carlito".to_owned(),
                        font_size_pt: 11.0,
                        bold: false,
                        italic: false,
                        underline: false,
                        hidden: true,
                        color: Rgba8::BLACK,
                    }],
                    align: None,
                    indent_left_pt: 0.0,
                    indent_hanging_pt: 0.0,
                    indent_first_line_pt: 0.0,
                    line_spacing_pt: None,
                    space_before_pt: 0.0,
                    space_after_pt: 0.0,
                    top_border: None,
                    bottom_border: None,
                })
            })
            .collect(),
        warnings: Vec::new(),
    };
    let built = build_docx_from_structure(&doc, &ImportOptions::default()).expect("build docx");
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let ctx = ExportContext {
        package: &built.package,
        layout: None,
        fonts: Some(&fonts),
    };
    let (pdf_bytes, _) = export_document_to_pdf(&ctx, &ExportOptions::default()).expect("export");
    let reloaded = import_pdf_to_docx(&pdf_bytes, &ImportOptions::default()).expect("reload");
    let paras: Vec<String> = reloaded
        .package
        .main_part()
        .root
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.kind == rocx_store::NodeKind::Body)
        .into_iter()
        .flat_map(|body| body.children.iter().filter_map(|n| n.as_element()))
        .filter(|e| e.kind == rocx_store::NodeKind::Paragraph)
        .map(|p| rocx_store::project_final_paragraph_text(p))
        .filter(|t| !t.trim().is_empty())
        .collect();

    assert_eq!(
        paras, ocr_lines,
        "OCR paragraphs must preserve exact order, hyphens, and non-ASCII words"
    );
}
