use super::{build_minimal_pdf, collect_elements, import_pdf_to_docx, semantic_digest};
use crate::pdf_import::docx_builder::build_docx_from_structure;
use crate::pdf_import::structure::{
    DocBlock, DocParagraph, DocRun, DocTable, DocTableCell, DocTableRow, StructuredDocument,
    empty_doc_paragraph,
};
use crate::{ExportContext, ExportOptions, ImportOptions, export_document_to_pdf};
use rocx_paint_ir::Rgba8;
use rocx_store::OoxmlPackage;

fn texts(doc: &OoxmlPackage) -> Vec<String> {
    semantic_digest(doc)
        .stories
        .into_iter()
        .flat_map(|story| story.paragraphs)
        .map(|p| p.text)
        .filter(|text| !text.is_empty())
        .collect()
}

fn marked_page(stream: &str, kids: &str) -> Vec<u8> {
    build_minimal_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 5 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> /Contents 4 0 R >>".into(),
        format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
        "<< /Type /StructTreeRoot /K 6 0 R >>".into(),
        format!("<< /Type /StructElem /S /P /Pg 3 0 R /K {kids} >>"),
    ], 1, "")
}

fn read_pdf(pdf: &[u8]) -> OoxmlPackage {
    import_pdf_to_docx(pdf, &ImportOptions::default())
        .unwrap()
        .package
}

#[test]
fn logical_order_uses_marked_content_and_preserves_explicit_wrap_spaces() {
    let stream = "/P <</MCID 7>> BDC BT /F1 12 Tf 72 700 Td (side) Tj ET EMC
                  /P <</MCID 4>> BDC BT /F1 12 Tf 72 670 Td (out) Tj ET EMC
                  /P <</MCID 9>> BDC BT /F1 12 Tf 72 640 Td ( ) Tj ET EMC
                  /P <</MCID 2>> BDC /Span <</ActualText (now)>> BDC BT /F1 12 Tf 72 610 Td (X) Tj ET EMC EMC";
    let pdf = marked_page(stream, "[4 7 9 2]");
    assert_eq!(texts(&read_pdf(&pdf)), ["outside now"]);
}

#[test]
fn incomplete_duplicate_and_cyclic_tags_leave_visible_content_intact() {
    let stream = "/P <</MCID 0>> BDC BT /F1 12 Tf 72 700 Td (first) Tj ET EMC
                  /P <</MCID 1>> BDC BT /F1 12 Tf 72 580 Td (second) Tj ET EMC";
    let deep = format!("{}1 0{}", "[".repeat(50), "]".repeat(50));
    for (ops, kids) in [
        (stream.to_owned(), "[1]"),
        (stream.to_owned(), "[1 1 0]"),
        (stream.to_owned(), deep.as_str()),
        (stream.to_owned(), "[1 << /S /Unknown /K 0 >>]"),
        (format!("/P <</MCID 2>> BDC {stream} EMC"), "[2 1 0]"),
        (stream.to_owned(), "[1 6 0 R 0]"),
        (stream.replace("/MCID 1", "/MCID 0"), "[0]"),
        (stream.replace("/P <</MCID 0>> BDC", "/Artifact BMC"), "[1]"),
        (stream.to_owned(), "[1 << /Type /MCR /Stm 4 0 R /MCID 0 >>]"),
    ] {
        let pdf = marked_page(&ops, kids);
        assert_eq!(texts(&read_pdf(&pdf)), ["first", "second"], "{kids}");
    }
}

#[test]
fn marked_content_budget_includes_empty_ranges() {
    let stream = "/P <</MCID 0>> BDC BT /F1 12 Tf 72 700 Td (first) Tj ET EMC
                  /P <</MCID 1>> BDC BT /F1 12 Tf 72 580 Td (second) Tj ET EMC
                  /P <</MCID 2>> BDC EMC";
    let bytes = marked_page(stream, "[1 2 3 0]");
    let pdf = hayro_syntax::Pdf::new(std::sync::Arc::new(bytes)).unwrap();
    let opts = ImportOptions::default();
    for remaining in [1, 0] {
        let (pages, _, mut marks) =
            super::super::extract_pdf_pages_with_dropped_images(&pdf, &opts).unwrap();
        super::super::reconstruct_with_marks(&pages, &opts.cancel, &mut marks).unwrap();
        let page = &mut marks[0];
        page.remaining_items = remaining;
        let start = page.start();
        page.finish(3, start);
        assert_eq!(page.remaining_items, 0);
        let tagged = super::super::tagged::read_blocks(&pdf, pages, marks, &opts.cancel);
        assert_eq!(tagged.is_some(), remaining == 1);
    }
}

fn paragraph(text: &str) -> DocParagraph {
    let mut paragraph = empty_doc_paragraph();
    paragraph.runs.push(DocRun {
        text: text.to_owned(),
        font_family: "Arial".to_owned(),
        font_size_pt: 12.0,
        bold: false,
        italic: false,
        underline: false,
        hidden: false,
        color: Rgba8::BLACK,
    });
    paragraph
}

fn round_trip(block: DocBlock, width: f64, height: f64) -> OoxmlPackage {
    let doc = StructuredDocument {
        page_width_pt: width,
        page_height_pt: height,
        margins_pt: None,
        blocks: vec![block],
        warnings: Vec::new(),
    };
    let package = build_docx_from_structure(&doc, &ImportOptions::default())
        .unwrap()
        .package;
    let ctx = ExportContext {
        package: &package,
        layout: None,
        fonts: None,
    };
    let (pdf, _) = export_document_to_pdf(&ctx, &ExportOptions::default()).unwrap();
    let result = read_pdf(&pdf);
    assert_eq!(texts(&result), texts(&package));
    result
}

#[test]
fn wrapped_words_tabs_and_bidi_runs_survive_tagged_export() {
    for text in [
        "1.\tfirst item",
        "left שלום 123 עולם right",
        "الف –مثال 123 و متن",
        "go- home",
    ] {
        round_trip(DocBlock::Paragraph(paragraph(text)), 300.0, 300.0);
    }
    let long = "alphabetical".repeat(34);
    round_trip(DocBlock::Paragraph(paragraph(&long)), 144.0, 100.0);
}

#[test]
fn split_table_row_keeps_column_and_paragraph_order() {
    let cells = ["first", "second"].map(|label| DocTableCell {
        paragraphs: vec![paragraph(&label.repeat(30)), paragraph(label)],
        col_span: 1,
        v_merge: None,
        top_border: None,
        bottom_border: None,
    });
    let table = DocTable {
        col_widths_pt: vec![100.0, 100.0],
        indent_left_pt: 0.0,
        ruled: false,
        border_color: Rgba8::BLACK,
        rows: vec![DocTableRow {
            cells: cells.into(),
        }],
    };
    let result = round_trip(DocBlock::Table(table), 300.0, 140.0);
    let mut cells = Vec::new();
    collect_elements(&result.main_part().root, "tc", &mut cells);
    assert_eq!(cells.len(), 2);
}

#[test]
fn vertically_merged_text_stays_in_its_original_cell_across_pages() {
    use crate::pdf_import::structure::DocTableVMerge;

    let rows = (0..10)
        .map(|row| DocTableRow {
            cells: vec![
                DocTableCell {
                    paragraphs: if row == 0 {
                        (0..10).map(|i| paragraph(&format!("left {i}"))).collect()
                    } else {
                        Vec::new()
                    },
                    col_span: 1,
                    v_merge: Some(if row == 0 {
                        DocTableVMerge::Restart
                    } else {
                        DocTableVMerge::Continue
                    }),
                    top_border: None,
                    bottom_border: None,
                },
                DocTableCell {
                    paragraphs: vec![paragraph(&format!("right {row}"))],
                    col_span: 1,
                    v_merge: None,
                    top_border: None,
                    bottom_border: None,
                },
            ],
        })
        .collect();
    let table = DocTable {
        col_widths_pt: vec![100.0, 100.0],
        indent_left_pt: 0.0,
        ruled: true,
        border_color: Rgba8::BLACK,
        rows,
    };
    round_trip(DocBlock::Table(table), 300.0, 120.0);
}

#[test]
fn apply_reading_order_preserves_formatting_after_unmatched_paragraph() {
    use crate::pdf_import::structure::StructuredDocument;
    use crate::pdf_import::tagged::apply_reading_order;

    let mut target = paragraph("Matched body");
    target.align = Some("center");
    target.indent_left_pt = 24.0;
    target.line_spacing_pt = Some(16.0);

    let mut doc = StructuredDocument {
        page_width_pt: 595.0,
        page_height_pt: 842.0,
        margins_pt: None,
        blocks: vec![
            DocBlock::Paragraph(paragraph("Extra geometric only")),
            DocBlock::Paragraph(target),
        ],
        warnings: Vec::new(),
    };
    let mut logical_target = paragraph("Matched body");
    logical_target.heading_level = Some(2);
    apply_reading_order(&mut doc, vec![DocBlock::Paragraph(logical_target)]);
    assert_eq!(doc.blocks.len(), 1);
    let DocBlock::Paragraph(out) = &doc.blocks[0] else {
        panic!("expected paragraph");
    };
    assert_eq!(out.heading_level, Some(2));
    assert_eq!(out.align, Some("center"));
    assert_eq!(out.indent_left_pt, 24.0);
    assert_eq!(out.line_spacing_pt, Some(16.0));
}
