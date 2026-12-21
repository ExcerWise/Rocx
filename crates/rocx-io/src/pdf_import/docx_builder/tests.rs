use super::build_docx_from_structure;
use crate::ImportOptions;
use crate::pdf_import::import_pdf_to_docx;
use crate::pdf_import::structure::{DocBlock, DocParagraph, DocRun, StructuredDocument};
use rocx_paint_ir::Rgba8;
use rocx_store::{NodeKind, OoxmlElement, OoxmlNode, project_final_paragraph_text};

fn collect_para_texts(root: &OoxmlElement) -> Vec<String> {
    let mut out = Vec::new();
    for child in &root.children {
        if let OoxmlNode::Element(el) = child {
            if el.kind == NodeKind::Paragraph {
                out.push(project_final_paragraph_text(el));
            } else {
                out.extend(collect_para_texts(el));
            }
        }
    }
    out
}

#[test]
fn terminal_hyphen_retains_a_paragraph_gap() {
    let opts = ImportOptions::default();
    let mut state = super::DocxBuildState::new(&opts, &[]);
    let run = DocRun {
        text: "reference-".into(), font_family: "Arial".into(), font_size_pt: 10.0,
        bold: false, italic: false, color: Rgba8::BLACK,
    };
    let para = DocParagraph {
        heading_level: None, runs: vec![run], align: None, indent_left_pt: 0.0, space_after_pt: 0.0,
    };
    state.append_paragraph(&para).unwrap();
    assert!(state.body_xml.contains("<w:suppressAutoHyphens/>"));
    assert!(state.body_xml.contains(r#"<w:spacing w:after="320"/>"#));
}

#[test]
fn narrow_cells_fit_short_labels_across_color_runs() {
    use crate::pdf_import::structure::{DocTable, DocTableCell, DocTableRow};
    let run = DocRun {
        text: "A".into(), font_family: "Times New Roman".into(), font_size_pt: 18.0,
        bold: false, italic: false, color: Rgba8::BLACK,
    };
    let para = DocParagraph {
        heading_level: None, runs: vec![run.clone(), DocRun { text: "B".into(), color: Rgba8::WHITE, ..run }],
        align: None, indent_left_pt: 0.0, space_after_pt: 0.0,
    };
    let table = DocTable {
        ruled: true, border_color: Rgba8::BLACK, col_widths_pt: vec![21.5, 80.0],
        rows: vec![DocTableRow { cells: vec![DocTableCell {
            col_span: 1, v_merge: None, paragraphs: vec![para],
        }] }],
    };
    let opts = ImportOptions::default();
    let mut state = super::DocxBuildState::new(&opts, &[]);
    state.append_table(&table, &opts, 612.0).unwrap();
    let mut constrained = [430, 1600];
    super::fit_short_labels(&table, &mut constrained, 120.0, &opts).unwrap();
    assert_eq!(constrained, [430, 1600]);
    assert!(state.body_xml.contains(r#"<w:gridCol w:w="960"/><w:gridCol w:w="1600"/>"#));
}

#[test]
fn multi_paragraph_table_rows_keep_their_cell_reading_order_on_reflow() {
    use crate::pdf_import::structure::{DocTable, DocTableCell, DocTableRow};
    let para = DocParagraph {
        heading_level: None, runs: vec![], align: None, indent_left_pt: 0.0, space_after_pt: 6.0,
    };
    let table = DocTable {
        ruled: true, border_color: Rgba8::BLACK, col_widths_pt: vec![150.0],
        rows: vec![DocTableRow { cells: vec![DocTableCell {
            col_span: 1, v_merge: None, paragraphs: vec![para.clone(), para],
        }] }],
    };
    let opts = ImportOptions::default();
    let mut state = super::DocxBuildState::new(&opts, &[]);
    state.append_table(&table, &opts, 612.0).unwrap();
    assert!(state.body_xml.contains("<w:cantSplit/>"));
    assert_eq!(state.body_xml.matches(r#"w:after="0""#).count(), 2);
}

#[test]
fn sanitizes_control_characters_in_font_family_and_basefont() {
    let doc = StructuredDocument {
        page_width_pt: 612.0,
        page_height_pt: 792.0,
        blocks: vec![DocBlock::Paragraph(DocParagraph {
            heading_level: None,
            runs: vec![DocRun {
                text: "Hello".to_owned(),
                font_family: "Evil\x01Font\x0B".to_owned(),
                font_size_pt: 11.0,
                bold: false,
                italic: false,
                color: Rgba8::BLACK,
            }],
            align: None,
            indent_left_pt: 0.0,
            space_after_pt: 0.0,
        })],
        warnings: Vec::new(),
    };
    let res =
        build_docx_from_structure(&doc, &ImportOptions::default()).expect("sanitizes font_family");
    let texts = collect_para_texts(&res.package.main_part().root);
    assert!(texts.iter().any(|t| t.contains("Hello")), "got {texts:?}");

    // End-to-end PDF with `/BaseFont /Evil#01FontMT` imported cleanly via `import_pdf_to_docx`.
    let stream = "BT /F1 12 Tf 72 720 Td (Safe) Tj ET";
    let stream_obj = format!(
        "<< /Length {} >>\nstream\n{stream}\nendstream",
        stream.len()
    );
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Evil#01FontMT >> >> >> /Contents 4 0 R >>",
        &stream_obj,
    ];
    let mut pdf = Vec::from(b"%PDF-1.7\n".as_slice());
    let mut offsets = Vec::with_capacity(objs.len());
    for (i, body) in objs.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = pdf.len();
    pdf.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \r\n");
    for off in offsets {
        pdf.extend_from_slice(format!("{off:010} 00000 n \r\n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );

    let imported =
        import_pdf_to_docx(&pdf, &ImportOptions::default()).expect("import PDF with #01 BaseFont");
    let imported_texts = collect_para_texts(&imported.package.main_part().root);
    assert!(
        imported_texts.iter().any(|t| t.contains("Safe")),
        "got {imported_texts:?}"
    );
}

#[test]
fn scales_page_margins_proportionally_on_narrow_or_short_pages() {
    let narrow = super::build_document_xml("<w:p/>", 200.0, 50.0);
    assert!(
        narrow.contains(r#"w:left="500""#)
            && narrow.contains(r#"w:right="500""#)
            && narrow.contains(r#"w:top="180""#),
        "narrow page must scale margins proportionally: {narrow}"
    );

    let letter = super::build_document_xml("<w:p/>", 612.0, 792.0);
    assert!(
        letter.contains(r#"w:top="1440" w:right="1440" w:bottom="1440" w:left="1440""#),
        "letter page keeps standard 1-inch margins: {letter}"
    );
}
