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

#[test]
fn full_page_image_with_many_ocr_paragraphs_stays_on_one_page_and_mixed_stays_ordered() {
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{IncrementalLayoutCache, LayoutOptions, layout_document_incremental};
    use std::sync::Arc;

    use image::ImageEncoder as _;

    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(&[240_u8; 4 * 4 * 3], 4, 4, image::ExtendedColorType::Rgb8)
        .expect("encode png");
    let mut blocks = vec![DocBlock::Image(crate::pdf_import::structure::DocImage {
        width_pt: 540.0,
        height_pt: 700.0,
        width_px: 4,
        height_px: 4,
        png_bytes: png,
    })];
    for i in 0..25 {
        blocks.push(DocBlock::Paragraph(DocParagraph {
            heading_level: None,
            is_ocr_layer: true,
            runs: vec![DocRun {
                text: format!("OCR line {i} content"),
                font_family: "Carlito".to_owned(),
                font_size_pt: 52.0,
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
            space_after_pt: 24.0,
            top_border: None,
            bottom_border: None,
        }));
    }
    let doc = StructuredDocument {
        page_width_pt: 612.0,
        page_height_pt: 792.0,
        margins_pt: Some(crate::pdf_import::structure::DocPageMargins {
            top: 18.0,
            right: 18.0,
            bottom: 18.0,
            left: 18.0,
        }),
        blocks,
        warnings: Vec::new(),
    };
    let built = build_docx_from_structure(&doc, &ImportOptions::default()).expect("build docx");
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let mut cache = IncrementalLayoutCache::new();
    let layout = layout_document_incremental(
        &built.package,
        &measurer,
        None,
        &LayoutOptions::default(),
        &mut cache,
        None,
    )
    .expect("layout");
    assert_eq!(
        layout.pages.len(),
        1,
        "full-page scan plus 25 hidden OCR paragraphs must stay on 1 page"
    );

    // Mixed visible -> PdfOcrLayer -> visible stays ordered on round-trip.
    let mixed_para = |text: &str, is_ocr_layer: bool| {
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
                hidden: is_ocr_layer,
                color: Rgba8::BLACK,
            }],
            align: None,
            indent_left_pt: 0.0,
            indent_hanging_pt: 0.0,
            indent_first_line_pt: 0.0,
            line_spacing_pt: None,
            space_before_pt: 0.0,
            space_after_pt: 12.0,
            top_border: None,
            bottom_border: None,
        })
    };
    let mixed = StructuredDocument {
        page_width_pt: 612.0,
        page_height_pt: 792.0,
        margins_pt: None,
        blocks: vec![
            mixed_para("AlphaVisible", false),
            mixed_para("MiddleOcr", true),
            mixed_para("OmegaVisible", false),
        ],
        warnings: Vec::new(),
    };
    let mixed_built =
        build_docx_from_structure(&mixed, &ImportOptions::default()).expect("build mixed");
    let ctx = ExportContext {
        package: &mixed_built.package,
        layout: None,
        fonts: Some(fonts.as_ref()),
    };
    let (pdf_bytes, _) = export_document_to_pdf(&ctx, &ExportOptions::default()).expect("export");
    let reloaded = import_pdf_to_docx(&pdf_bytes, &ImportOptions::default()).expect("reload");
    let xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(reloaded.package.main_part()).unwrap())
            .unwrap();
    let i0 = xml.find("AlphaVisible").expect("AlphaVisible");
    let i1 = xml.find("MiddleOcr").expect("MiddleOcr");
    let i2 = xml.find("OmegaVisible").expect("OmegaVisible");
    assert!(
        i0 < i1 && i1 < i2,
        "mixed visible/OCR/visible order must hold: i0={i0} i1={i1} i2={i2} xml={xml}"
    );
}

#[test]
fn ocr_layer_zwsp_and_table_order_survive_tagged_roundtrip_under_bundled_fonts() {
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
                hidden: is_ocr_layer,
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
            make_para("BeforeZwsp", false),
            make_para("\u{200b}", true),
            make_para("AfterZwsp", false),
            DocBlock::Table(crate::pdf_import::structure::DocTable {
                ruled: true,
                border_color: Rgba8::BLACK,
                indent_left_pt: 0.0,
                col_widths_pt: vec![120.0, 120.0],
                rows: vec![crate::pdf_import::structure::DocTableRow {
                    cells: vec![
                        crate::pdf_import::structure::DocTableCell {
                            col_span: 1,
                            v_merge: None,
                            paragraphs: vec![DocParagraph {
                                heading_level: None,
                                is_ocr_layer: false,
                                runs: vec![DocRun {
                                    text: "TblCellA".to_owned(),
                                    font_family: "Carlito".to_owned(),
                                    font_size_pt: 11.0,
                                    bold: false,
                                    italic: false,
                                    underline: false,
                                    hidden: false,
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
                            }],
                            top_border: None,
                            bottom_border: None,
                        },
                        crate::pdf_import::structure::DocTableCell {
                            col_span: 1,
                            v_merge: None,
                            paragraphs: vec![DocParagraph {
                                heading_level: None,
                                is_ocr_layer: false,
                                runs: vec![DocRun {
                                    text: "TblCellB".to_owned(),
                                    font_family: "Carlito".to_owned(),
                                    font_size_pt: 11.0,
                                    bold: false,
                                    italic: false,
                                    underline: false,
                                    hidden: false,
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
                            }],
                            top_border: None,
                            bottom_border: None,
                        },
                    ],
                }],
            }),
            make_para("AfterTableOcr", true),
            make_para("TailVisible", false),
        ],
        warnings: Vec::new(),
    };
    let built = build_docx_from_structure(&doc, &ImportOptions::default()).expect("build");
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let ctx = ExportContext {
        package: &built.package,
        layout: None,
        fonts: Some(&fonts),
    };
    let (pdf_bytes, _) = export_document_to_pdf(&ctx, &ExportOptions::default()).expect("export");
    let reloaded = import_pdf_to_docx(&pdf_bytes, &ImportOptions::default()).expect("reload");
    let xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(reloaded.package.main_part()).unwrap())
            .unwrap();
    let i_before = xml.find("BeforeZwsp").expect("BeforeZwsp");
    let i_zwsp = xml.find('\u{200b}').expect("ZWSP preserved");
    let i_after = xml.find("AfterZwsp").expect("AfterZwsp");
    let i_tbl = xml.find("TblCellB").expect("TblCellB");
    let i_ocr = xml.find("AfterTableOcr").expect("AfterTableOcr");
    let i_tail = xml.find("TailVisible").expect("TailVisible");
    assert!(
        i_before < i_zwsp && i_zwsp < i_after && i_after < i_tbl && i_tbl < i_ocr && i_ocr < i_tail,
        "ZWSP and table-anchored OCR must stay in exact logical order: {xml}"
    );
}

#[test]
fn multi_page_paragraph_ocr_stays_after_final_page_fragment() {
    let long_text = (0..110)
        .map(|i| format!("word{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let make_para = |text: &str, is_ocr_layer: bool| {
        DocBlock::Paragraph(DocParagraph {
            heading_level: None,
            is_ocr_layer,
            runs: vec![DocRun {
                text: text.to_owned(),
                font_family: "Carlito".to_owned(),
                font_size_pt: 12.0,
                bold: false,
                italic: false,
                underline: false,
                hidden: is_ocr_layer,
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
        page_width_pt: 260.0,
        page_height_pt: 180.0,
        margins_pt: Some(crate::pdf_import::structure::DocPageMargins {
            top: 18.0,
            right: 18.0,
            bottom: 18.0,
            left: 18.0,
        }),
        blocks: vec![
            make_para(&long_text, false),
            make_para("AfterMultiPageOcr", true),
            make_para("ClosingToken", false),
        ],
        warnings: Vec::new(),
    };
    let built = build_docx_from_structure(&doc, &ImportOptions::default()).expect("build");
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let ctx = ExportContext {
        package: &built.package,
        layout: None,
        fonts: Some(&fonts),
    };
    let (pdf_bytes, _) = export_document_to_pdf(&ctx, &ExportOptions::default()).expect("export");
    let reloaded = import_pdf_to_docx(&pdf_bytes, &ImportOptions::default()).expect("reload");
    let xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(reloaded.package.main_part()).unwrap())
            .unwrap();
    let i_last = xml.find("word109").expect("word109");
    let i_ocr = xml.find("AfterMultiPageOcr").expect("AfterMultiPageOcr");
    let i_close = xml.find("ClosingToken").expect("ClosingToken");
    assert!(
        i_last < i_ocr && i_ocr < i_close,
        "OCR after multi-page paragraph must follow its last fragment: {xml}"
    );
}

#[test]
fn ocr_after_unemitted_non_ocr_paragraph_stays_before_following_visible_paragraph() {
    use rocx_contracts::{NodeId, PartId};
    use rocx_fonts::CachedBorrowedTextMeasurer;
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_paint_ir::{PagePdfSemantics, PdfBlockRole, PdfSemanticNode};
    use rocx_store::NodeKind;

    let make_para = |text: &str, is_ocr_layer: bool| {
        DocBlock::Paragraph(DocParagraph {
            heading_level: None,
            is_ocr_layer,
            runs: if text.is_empty() {
                Vec::new()
            } else {
                vec![DocRun {
                    text: text.to_owned(),
                    font_family: "Carlito".to_owned(),
                    font_size_pt: 12.0,
                    bold: false,
                    italic: false,
                    underline: false,
                    hidden: is_ocr_layer,
                    color: Rgba8::BLACK,
                }]
            },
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
            make_para("", false),
            make_para("LeadingOcrToken", true),
            make_para("VisibleAfterOcr", false),
        ],
        warnings: Vec::new(),
    };
    let built = build_docx_from_structure(&doc, &ImportOptions::default()).expect("build");
    let body = super::find_body_element(&built.package.main_part().root);
    let para_ids: Vec<u64> = body
        .children
        .iter()
        .filter_map(|c| c.as_element())
        .filter(|e| e.kind == NodeKind::Paragraph)
        .map(|e| e.id.0)
        .collect();
    assert_eq!(para_ids.len(), 3);
    let visible_id = para_ids[2];

    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let measurer = CachedBorrowedTextMeasurer::new(&fonts);
    let layout = layout_document_full(&built.package, &measurer, None, &LayoutOptions::default())
        .expect("layout");
    let origins = crate::pdf_export::semantic::index_paragraph_origins(&layout);
    let semantics = vec![PagePdfSemantics {
        blocks: vec![PdfSemanticNode {
            source: Some((
                PartId::new("word/document.xml").unwrap(),
                NodeId(visible_id),
            )),
            role: PdfBlockRole::Paragraph,
            start_cmd: 0,
            end_cmd: 1,
            alt_text: None,
            children: Vec::new(),
        }],
        ..PagePdfSemantics::default()
    }];
    let by_page =
        super::collect_ocr_layer_text_by_page(&built.package, &origins, &layout, &semantics);
    let entries = by_page.get(&0).expect("page 0 ocr entries");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].text, "LeadingOcrToken");
    assert_eq!(
        entries[0].after_block_id, None,
        "OCR after an un-emitted paragraph must not anchor to a nonexistent tag group"
    );
}
