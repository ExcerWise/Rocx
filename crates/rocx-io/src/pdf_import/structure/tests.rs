use rocx_paint_ir::Rgba8;

use super::{DocBlock, reconstruct_document};
use crate::CancellationToken;
use crate::pdf_import::collector::{ExtractedGlyphSpan, ExtractedPage};

fn make_span(text: &str, x0: f64, x1: f64, y: f64, fs: f64, bold: bool) -> ExtractedGlyphSpan {
    ExtractedGlyphSpan {
        text: text.to_owned(),
        x0,
        y0: y - fs * 0.8,
        x1,
        y1: y + fs * 0.2,
        baseline_y: y,
        font_size_pt: fs,
        font_family: "Carlito".to_owned(),
        bold,
        italic: false,
        color: Rgba8::BLACK,
        preceded_by_space: false,
    }
}

#[test]
fn tiny_margin_credits_do_not_create_a_borderless_table() {
    let mut spans = Vec::new();
    for y in [100.0, 115.0, 130.0] {
        spans.push(make_span("L", 70.0, 74.0, y, 5.5, false));
        spans.push(make_span("center text", 110.0, 270.0, y, 10.0, false));
        spans.push(make_span("AR", 400.0, 408.0, y, 5.5, false));
    }
    let page = ExtractedPage {
        page_index: 0, width_pt: 612.0, height_pt: 792.0, spans,
        rules: vec![], images: vec![],
    };
    let doc = reconstruct_document(&[page], &CancellationToken::new()).unwrap();
    assert!(!doc.blocks.iter().any(|b| matches!(b, DocBlock::Table(_))));
}

#[test]
fn narrow_code_columns_do_not_reorder_entries() {
    let mut spans = Vec::new();
    for (y, code, name) in [(100.0, "A,B", "First entry"), (116.0, "C,D", "Second entry")] {
        spans.push(make_span(code, 72.0, 90.0, y, 10.0, false));
        spans.push(make_span(name, 132.0, 272.0, y, 10.0, false));
    }
    let page = ExtractedPage {
        page_index: 0, width_pt: 612.0, height_pt: 792.0, spans,
        rules: vec![], images: vec![],
    };
    let doc = reconstruct_document(&[page], &CancellationToken::new()).unwrap();
    let text = doc.blocks.iter().filter_map(|block| match block {
        DocBlock::Paragraph(p) => Some(p.runs.iter().map(|r| r.text.as_str()).collect::<String>()),
        _ => None,
    }).collect::<Vec<_>>().join(" ");
    assert_eq!(text, "A,B First entry C,D Second entry");
}

#[test]
fn isolated_margin_labels_stay_with_their_entries() {
    let page = ExtractedPage {
        page_index: 0, width_pt: 612.0, height_pt: 792.0,
        spans: vec![
            make_span("A", 72.0, 76.0, 100.0, 6.0, false),
            make_span("First", 112.0, 152.0, 105.0, 11.0, false),
            make_span("B", 72.0, 76.0, 118.0, 6.0, false),
            make_span("Second", 112.0, 162.0, 123.0, 11.0, false),
            make_span("C", 72.0, 76.0, 136.0, 6.0, false),
            make_span("Third", 112.0, 152.0, 141.0, 11.0, false),
        ],
        rules: vec![], images: vec![],
    };
    let doc = reconstruct_document(&[page], &CancellationToken::new()).unwrap();
    let text = doc.blocks.iter().filter_map(|block| match block {
        DocBlock::Paragraph(p) => Some(p.runs.iter().map(|r| r.text.as_str()).collect::<String>()),
        _ => None,
    }).collect::<Vec<_>>().join(" ");
    assert_eq!(text, "A First B Second C Third");
}

#[test]
fn centered_lines_between_left_aligned_paragraphs_are_not_columns() {
    let page = ExtractedPage {
        page_index: 0, width_pt: 612.0, height_pt: 792.0,
        spans: vec![
            make_span("Before", 72.0, 130.0, 100.0, 12.0, false),
            make_span("Middle", 260.0, 330.0, 116.0, 12.0, false),
            make_span("Center", 260.0, 330.0, 132.0, 12.0, false),
            make_span("After", 72.0, 130.0, 148.0, 12.0, false),
        ],
        rules: vec![], images: vec![],
    };
    let doc = reconstruct_document(&[page], &CancellationToken::new()).unwrap();
    let text = doc.blocks.iter().filter_map(|block| match block {
        DocBlock::Paragraph(p) => Some(p.runs.iter().map(|r| r.text.as_str()).collect::<String>()),
        _ => None,
    }).collect::<Vec<_>>().join(" ");
    assert_eq!(text, "Before Middle Center After");
}

#[test]
fn preserves_two_column_reading_order_and_reconstructs_word_spaces() {
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            // Full-width H1 title across both columns
            make_span("Document", 180.0, 270.0, 72.0, 18.0, true),
            make_span("Title", 275.0, 320.0, 72.0, 18.0, true),
            // Left column (x: 50..260)
            make_span("Left", 50.0, 75.0, 120.0, 11.0, false),
            make_span("one", 79.0, 102.0, 120.0, 11.0, false),
            make_span("Left", 50.0, 75.0, 136.0, 11.0, false),
            make_span("two", 79.0, 102.0, 136.0, 11.0, false),
            // Right column (x: 330..540) separated by 70pt gutter
            make_span("Right", 330.0, 365.0, 120.0, 11.0, false),
            make_span("one", 369.0, 392.0, 120.0, 11.0, false),
            make_span("Right", 330.0, 365.0, 136.0, 11.0, false),
            make_span("two", 369.0, 392.0, 136.0, 11.0, false),
        ],
        rules: Vec::new(),
        images: Vec::new(),
    };

    let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
    let texts: Vec<String> = doc
        .blocks
        .iter()
        .filter_map(|b| match b {
            DocBlock::Paragraph(p) => Some(
                p.runs
                    .iter()
                    .map(|r| r.text.as_str())
                    .collect::<Vec<_>>()
                    .join(""),
            ),
            DocBlock::Image(_) | DocBlock::Table(_) => None,
        })
        .collect();

    assert_eq!(
        texts,
        vec!["Document Title", "Left one Left two", "Right one Right two"]
    );
    match &doc.blocks[0] {
        DocBlock::Paragraph(p) => assert_eq!(p.heading_level, Some(1)),
        DocBlock::Image(_) | DocBlock::Table(_) => panic!("expected heading paragraph"),
    }
}

#[test]
fn preserves_double_spaced_two_column_order_under_full_width_heading() {
    // Double-spaced 11pt columns (22pt pitch => 11pt vertical gap > 0.75*11) under a
    // full-width heading separated by 14.6pt (< 1.6*11) must still yield column-major order.
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            make_span("Full", 180.0, 240.0, 85.0, 18.0, true),
            make_span("Heading", 245.0, 380.0, 85.0, 18.0, true),
            // Left column double-spaced lines at y = 112, 134, 156 (pitch = 22pt, gap = 11pt).
            make_span("L1", 50.0, 90.0, 112.0, 11.0, false),
            make_span("L2", 50.0, 90.0, 134.0, 11.0, false),
            make_span("L3", 50.0, 90.0, 156.0, 11.0, false),
            // Right column double-spaced lines aligned at the exact same baselines.
            make_span("R1", 340.0, 380.0, 112.0, 11.0, false),
            make_span("R2", 340.0, 380.0, 134.0, 11.0, false),
            make_span("R3", 340.0, 380.0, 156.0, 11.0, false),
        ],
        rules: Vec::new(),
        images: Vec::new(),
    };

    let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
    let texts: Vec<String> = doc
        .blocks
        .iter()
        .filter_map(|b| match b {
            DocBlock::Paragraph(p) => Some(
                p.runs
                    .iter()
                    .map(|r| r.text.as_str())
                    .collect::<Vec<_>>()
                    .join(""),
            ),
            DocBlock::Image(_) | DocBlock::Table(_) => None,
        })
        .collect();

    assert_eq!(texts, vec!["Full Heading", "L1 L2 L3", "R1 R2 R3"]);
    match &doc.blocks[0] {
        DocBlock::Paragraph(p) => assert_eq!(p.heading_level, Some(1)),
        DocBlock::Image(_) | DocBlock::Table(_) => panic!("expected heading paragraph"),
    }
}

#[test]
fn assign_box_region_places_image_after_intervening_stacked_region() {
    // Stacked regions mimicking 143879.pdf: R0 (top text), R1 (narrow centered text),
    // image below R1 at left margin within 36pt of R0, and R2 below the image.
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            make_span("For reporting on", 72.0, 400.0, 262.0, 12.0, false),
            make_span("School Year 2005-2006", 230.0, 380.0, 289.0, 14.0, false),
            make_span("PART I DUE", 72.0, 300.0, 440.0, 12.0, false),
        ],
        rules: Vec::new(),
        images: vec![crate::pdf_import::collector::ExtractedImage {
            x0: 72.0,
            y0: 297.0,
            x1: 195.0,
            y1: 420.0,
            width_px: 100,
            height_px: 100,
            png_bytes: vec![1, 2, 3],
        }],
    };

    let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
    let kinds: Vec<String> = doc
        .blocks
        .iter()
        .map(|b| match b {
            DocBlock::Paragraph(p) => p.runs.iter().map(|r| r.text.as_str()).collect(),
            DocBlock::Image(_) => "<IMG>".to_owned(),
            DocBlock::Table(_) => "<TBL>".to_owned(),
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            "For reporting on",
            "School Year 2005-2006",
            "<IMG>",
            "PART I DUE"
        ]
    );

    // Verify two-column bottom image still remains with column 0 rather than jumping past column 1.
    let regions = vec![
        super::RegionBox {
            x0: 72.0,
            y0: 100.0,
            x1: 280.0,
            y1: 500.0,
        },
        super::RegionBox {
            x0: 320.0,
            y0: 100.0,
            x1: 540.0,
            y1: 600.0,
        },
        super::RegionBox {
            x0: 72.0,
            y0: 700.0,
            x1: 540.0,
            y1: 720.0,
        },
    ];
    assert_eq!(
        super::assign_box_region(72.0, 510.0, 250.0, 580.0, &regions),
        0
    );
}

#[test]
fn reconstruct_document_joins_slash_lines_without_space_and_keeps_cross_size_space() {
    let mut hook = make_span("HOOK", 130.0, 210.0, 100.0, 24.0, true);
    hook.preceded_by_space = true;
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            make_span("Nimmerland", 72.0, 130.0, 100.0, 12.0, false),
            hook,
            make_span("and/", 72.0, 95.0, 140.0, 11.0, false),
            make_span("or", 72.0, 84.0, 154.0, 11.0, false),
            make_span("http://", 72.0, 105.0, 168.0, 11.0, false),
            make_span("example.org", 72.0, 135.0, 182.0, 11.0, false),
            make_span("foo /", 72.0, 96.0, 196.0, 11.0, false),
            make_span("bar", 72.0, 89.0, 210.0, 11.0, false),
            make_span("re-released -", 72.0, 130.0, 224.0, 11.0, false),
            make_span("soon", 72.0, 96.0, 238.0, 11.0, false),
        ],
        rules: Vec::new(),
        images: Vec::new(),
    };

    let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
    let texts: Vec<String> = doc
        .blocks
        .iter()
        .filter_map(|b| match b {
            DocBlock::Paragraph(p) => Some(p.runs.iter().map(|r| r.text.as_str()).collect()),
            _ => None,
        })
        .collect();
    assert_eq!(
        texts,
        vec![
            "Nimmerland HOOK",
            "and/or http://example.org foo / bar re-released - soon"
        ]
    );
}

#[test]
fn hanging_indent_numbered_list_stays_merged_justified_and_tabbed() {
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 595.3,
        height_pt: 841.9,
        spans: vec![
            make_span("1.", 65.9, 75.0, 100.0, 12.0, false),
            make_span("No exercicio da atividade a Primeira Outorgante", 83.9, 533.2, 100.0, 11.0, false),
            make_span("adiante designada por Cliente para servicos", 83.9, 533.2, 120.2, 11.0, false),
            make_span("de Informacao e software.", 83.9, 250.0, 140.4, 11.0, false),
            make_span("2.", 65.9, 75.0, 160.6, 12.0, false),
            make_span("Segundo item com texto longo", 83.9, 480.0, 160.6, 11.0, false),
        ],
        rules: Vec::new(),
        images: Vec::new(),
    };

    let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
    assert_eq!(doc.blocks.len(), 2);

    let DocBlock::Paragraph(p1) = &doc.blocks[0] else {
        panic!("expected paragraph 1");
    };
    assert_eq!(p1.align, Some("both"));
    assert!((p1.indent_left_pt - 18.0).abs() < 0.5, "got {}", p1.indent_left_pt);
    assert!((p1.indent_hanging_pt - 18.0).abs() < 0.5, "got {}", p1.indent_hanging_pt);
    assert!(p1.line_spacing_pt.is_some_and(|ls| (ls - 20.2).abs() < 0.2));
    assert_eq!(p1.space_after_pt, 0.0);
    assert!(p1.runs[0].text.starts_with("1.\t"), "got {:?}", p1.runs[0].text);

    let DocBlock::Paragraph(p2) = &doc.blocks[1] else {
        panic!("expected paragraph 2");
    };
    assert!((p2.indent_left_pt - 18.0).abs() < 0.5);
    assert!((p2.indent_hanging_pt - 18.0).abs() < 0.5);
    assert!(p2.runs[0].text.starts_with("2.\t"));
}

#[test]
fn single_line_alpha_list_items_split_and_prose_initials_stay_joined() {
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 595.3,
        height_pt: 841.9,
        spans: vec![
            // Wide reference lines to establish full page column bounds
            make_span("Header body text line across width", 65.9, 533.2, 80.0, 11.0, false),
            make_span("a.", 101.9, 109.6, 100.2, 11.0, false),
            make_span("First bullet item", 119.9, 250.0, 100.2, 11.0, false),
            make_span("b.", 101.9, 109.6, 120.4, 11.0, false),
            make_span("Second bullet item", 119.9, 260.0, 120.4, 11.0, false),
            make_span("c.", 101.9, 109.6, 140.6, 11.0, false),
            make_span("Third bullet item", 119.9, 240.0, 140.6, 11.0, false),
            // Prose initial without tab gap must not break the previous sentence.
            make_span("Signed by", 65.9, 120.0, 175.0, 11.0, false),
            make_span("J.", 65.9, 73.0, 189.0, 11.0, false),
            make_span("Smith", 76.0, 108.0, 189.0, 11.0, false),
        ],
        rules: Vec::new(),
        images: Vec::new(),
    };

    let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
    let texts: Vec<String> = doc
        .blocks
        .iter()
        .filter_map(|b| match b {
            DocBlock::Paragraph(p) => Some(p.runs.iter().map(|r| r.text.as_str()).collect()),
            _ => None,
        })
        .collect();
    assert_eq!(texts.len(), 5, "got {texts:?}");
    assert!(texts[1].starts_with("a.\t"));
    assert!(texts[2].starts_with("b.\t"));
    assert!(texts[3].starts_with("c.\t"));
    assert_eq!(texts[4], "Signed by J. Smith");
}

#[test]
fn detects_multi_line_center_right_align_margins_and_large_gaps() {
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 595.3,
        height_pt: 841.9,
        spans: vec![
            // Wide reference lines (first shorter so ragged-right stays None)
            make_span("Full width line one spanning", 65.9, 480.0, 80.0, 11.0, false),
            make_span("Full width line two spanning page width", 65.9, 530.0, 100.2, 11.0, false),
            // Two short centered title lines
            make_span("Clausula Primeira", 254.0, 342.0, 120.4, 11.0, true),
            make_span("Objeto do contrato", 250.0, 346.0, 140.6, 11.0, true),
            // Right-aligned date after big gap
            make_span("Lisboa, 22/12/2026", 430.0, 530.0, 290.0, 11.0, false),
        ],
        rules: Vec::new(),
        images: Vec::new(),
    };

    let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
    let margins = doc.margins_pt.expect("margins inferred");
    assert!((margins.left - 65.9).abs() < 0.5);
    assert!((margins.right - 65.3).abs() < 0.5);

    assert_eq!(doc.blocks.len(), 4, "got {:?}", doc.blocks);
    let DocBlock::Paragraph(first) = &doc.blocks[0] else {
        panic!("expected first paragraph");
    };
    assert_eq!(first.align, None);

    let DocBlock::Paragraph(c1) = &doc.blocks[1] else {
        panic!("expected centered title 1");
    };
    assert_eq!(c1.align, Some("center"));
    assert_eq!(c1.space_after_pt, 0.0);

    let DocBlock::Paragraph(c2) = &doc.blocks[2] else {
        panic!("expected centered title 2");
    };
    assert_eq!(c2.align, Some("center"));
    assert!(
        (c2.space_after_pt - 24.0).abs() < 0.01,
        "normal large vertical gap must clamp at 24pt, got {}",
        c2.space_after_pt
    );

    let DocBlock::Paragraph(right) = &doc.blocks[3] else {
        panic!("expected right-aligned paragraph");
    };
    assert_eq!(right.align, Some("right"));
}

#[test]
fn detects_underline_and_signature_rule_table() {
    use crate::pdf_import::collector::ExtractedRule;
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 595.3,
        height_pt: 841.9,
        spans: vec![
            make_span("Email:", 65.9, 100.0, 100.0, 11.0, false),
            make_span("pdm.europe@99x.io", 159.7, 251.6, 100.0, 11.0, false),
            make_span("Lisboa, 22/12/2026", 65.9, 152.0, 580.0, 11.0, false),
            make_span("A Primeira Outorgante", 114.5, 215.5, 735.5, 11.0, false),
            make_span("A Segunda Outorgante", 355.2, 456.6, 735.5, 11.0, false),
        ],
        rules: vec![
            // Underline beneath email link
            ExtractedRule {
                x0: 159.7,
                y0: 100.8,
                x1: 251.6,
                y1: 101.5,
                horizontal: true,
                thickness_pt: 0.72,
                color: Rgba8::BLACK,
            },
            // Two signature rules
            ExtractedRule {
                x0: 65.9,
                y0: 718.4,
                x1: 264.3,
                y1: 718.9,
                horizontal: true,
                thickness_pt: 0.48,
                color: Rgba8::BLACK,
            },
            ExtractedRule {
                x0: 306.8,
                y0: 718.4,
                x1: 505.3,
                y1: 718.9,
                horizontal: true,
                thickness_pt: 0.48,
                color: Rgba8::BLACK,
            },
        ],
        images: Vec::new(),
    };

    let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
    let DocBlock::Paragraph(email_para) = &doc.blocks[0] else {
        panic!("expected email paragraph");
    };
    assert!(
        email_para
            .runs
            .iter()
            .any(|r| r.text.contains("pdm.europe@99x.io") && r.underline),
        "expected underlined email run: {:?}",
        email_para.runs
    );

    let DocBlock::Paragraph(date_para) = &doc.blocks[1] else {
        panic!("expected date paragraph");
    };
    assert!(
        date_para.space_after_pt > 100.0,
        "expected large gap before signature table, got {}",
        date_para.space_after_pt
    );

    let DocBlock::Table(sig_tbl) = &doc.blocks[2] else {
        panic!("expected signature table, got {:?}", doc.blocks);
    };
    assert!(!sig_tbl.ruled);
    assert_eq!(sig_tbl.col_widths_pt.len(), 3);
    assert_eq!(sig_tbl.rows.len(), 1);
    let row = &sig_tbl.rows[0];
    assert!(row.cells[0].top_border.is_some());
    assert!(row.cells[1].top_border.is_none());
    assert!(row.cells[2].top_border.is_some());
    assert_eq!(row.cells[0].paragraphs[0].align, Some("center"));
    assert_eq!(row.cells[2].paragraphs[0].align, Some("center"));
    assert_eq!(
        row.cells[0].paragraphs[0].runs[0].text,
        "A Primeira Outorgante"
    );
    assert_eq!(
        row.cells[2].paragraphs[0].runs[0].text,
        "A Segunda Outorgante"
    );
}

#[test]
fn ruled_table_borders_are_not_stolen_by_underline_detection() {
    use crate::pdf_import::collector::ExtractedRule;

    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            make_span("Header A", 80.0, 140.0, 118.0, 10.0, true),
            make_span("Header B", 220.0, 280.0, 118.0, 10.0, true),
            make_span("Val 1", 80.0, 120.0, 142.0, 10.0, false),
            make_span("Val 2", 220.0, 260.0, 142.0, 10.0, false),
        ],
        rules: vec![
            // 3 horizontal rules + 3 vertical rules forming a 2x2 ruled table.
            ExtractedRule { x0: 70.0, y0: 100.0, x1: 300.0, y1: 100.5, horizontal: true, thickness_pt: 0.5, color: Rgba8::BLACK },
            ExtractedRule { x0: 70.0, y0: 120.0, x1: 300.0, y1: 120.5, horizontal: true, thickness_pt: 0.5, color: Rgba8::BLACK },
            ExtractedRule { x0: 70.0, y0: 150.0, x1: 300.0, y1: 150.5, horizontal: true, thickness_pt: 0.5, color: Rgba8::BLACK },
            ExtractedRule { x0: 70.0, y0: 100.0, x1: 70.5, y1: 150.5, horizontal: false, thickness_pt: 0.5, color: Rgba8::BLACK },
            ExtractedRule { x0: 200.0, y0: 100.0, x1: 200.5, y1: 150.5, horizontal: false, thickness_pt: 0.5, color: Rgba8::BLACK },
            ExtractedRule { x0: 300.0, y0: 100.0, x1: 300.5, y1: 150.5, horizontal: false, thickness_pt: 0.5, color: Rgba8::BLACK },
        ],
        images: Vec::new(),
    };

    let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
    let Some(DocBlock::Table(table)) = doc.blocks.first() else {
        panic!("expected ruled table, got {:?}", doc.blocks);
    };
    assert!(table.ruled);
    assert_eq!(table.rows.len(), 2);
    assert!(table.rows[0].cells[0].paragraphs[0].runs.iter().all(|r| !r.underline));
}

#[test]
fn wrapped_bare_numbers_and_dashes_preserve_text_joining() {
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            make_span("See pp. 101\u{2013}", 72.0, 200.0, 100.0, 10.0, false),
            make_span("124.", 72.0, 92.0, 113.0, 10.0, false),
            make_span("Ref 195\u{00AD}", 72.0, 200.0, 150.0, 10.0, false),
            make_span("208.", 72.0, 92.0, 163.0, 10.0, false),
            make_span("HIV/AIDS \u{2014}", 72.0, 200.0, 200.0, 10.0, false),
            make_span("their story", 72.0, 120.0, 213.0, 10.0, false),
            make_span("word\u{2014}", 72.0, 200.0, 250.0, 10.0, false),
            make_span("word", 72.0, 100.0, 263.0, 10.0, false),
        ],
        rules: Vec::new(),
        images: Vec::new(),
    };

    let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
    let texts: Vec<String> = doc
        .blocks
        .iter()
        .filter_map(|b| match b {
            DocBlock::Paragraph(p) => Some(p.runs.iter().map(|r| r.text.as_str()).collect()),
            _ => None,
        })
        .collect();
    assert_eq!(texts.len(), 4, "got {texts:?}");
    assert_eq!(texts[0], "See pp. 101\u{2013}124.");
    assert_eq!(texts[1], "Ref 195\u{00AD}208.");
    assert_eq!(texts[2], "HIV/AIDS \u{2014} their story");
    assert_eq!(texts[3], "word\u{2014}word");
}

#[test]
fn pure_band_image_and_large_callout_indent_behave_safely() {
    use super::page_blocks::assign_box_region;
    use super::RegionBox;

    let regions = vec![
        RegionBox { x0: 72.0, y0: 50.0, x1: 500.0, y1: 120.0 },
        RegionBox { x0: 240.0, y0: 320.0, x1: 360.0, y1: 340.0 },
    ];
    let img_region = assign_box_region(72.0, 150.0, 200.0, 290.0, &regions);
    assert_eq!(img_region, 1, "isolated vertical-band image must sort before region below");

    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            make_span("Left anchor", 72.0, 140.0, 100.0, 10.0, false),
            make_span("Far right callout", 410.0, 500.0, 200.0, 10.0, false),
        ],
        rules: Vec::new(),
        images: Vec::new(),
    };
    let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
    let DocBlock::Paragraph(callout) = &doc.blocks[1] else {
        panic!("expected callout paragraph");
    };
    assert_eq!(callout.indent_left_pt, 0.0);

    // Table ending 1pt above regions[0] (cx outside regions[0].x0..x1) must still precede it.
    let footer_regions = vec![RegionBox {
        x0: 72.0,
        y0: 462.0,
        x1: 200.0,
        y1: 472.0,
    }];
    assert_eq!(
        assign_box_region(50.0, 200.0, 560.0, 461.0, &footer_regions),
        0,
        "table ending just above a region must sort before it"
    );

    // Paragraph followed by leading-punctuation paragraph keeps a positive gap.
    let punct_page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            make_span("Chapter 13", 72.0, 140.0, 100.0, 10.0, false),
            make_span(")", 72.0, 77.0, 120.0, 10.0, false),
            make_span("Judge Hollis", 72.0, 140.0, 132.0, 10.0, false),
            make_span("Opinion text", 72.0, 140.0, 144.0, 10.0, false),
        ],
        rules: Vec::new(),
        images: Vec::new(),
    };
    let punct_doc =
        reconstruct_document(&[punct_page], &CancellationToken::new()).expect("reconstruct");
    assert!(punct_doc.blocks.len() >= 2, "got {:?}", punct_doc.blocks);
    let DocBlock::Paragraph(before_punct) = &punct_doc.blocks[0] else {
        panic!("expected paragraph before punctuation");
    };
    assert!(
        before_punct.space_after_pt >= 6.0,
        "expected >= 6pt gap before leading-punctuation paragraph, got {}",
        before_punct.space_after_pt
    );
}

#[test]
fn large_outdent_does_not_merge_into_next_line() {
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            make_span("Header spanning wider width here", 72.0, 460.0, 80.0, 11.0, false),
            make_span(")", 304.0, 309.0, 110.0, 11.0, false),
            make_span(") Judge Hollis", 72.0, 160.0, 124.0, 11.0, false),
        ],
        rules: Vec::new(),
        images: Vec::new(),
    };
    let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
    let texts: Vec<String> = doc
        .blocks
        .iter()
        .filter_map(|b| match b {
            DocBlock::Paragraph(p) => Some(p.runs.iter().map(|r| r.text.as_str()).collect()),
            _ => None,
        })
        .collect();
    assert_eq!(texts.len(), 3, "got {texts:?}");
    assert_eq!(texts[1], ")");
    assert_eq!(texts[2], ") Judge Hollis");
}
