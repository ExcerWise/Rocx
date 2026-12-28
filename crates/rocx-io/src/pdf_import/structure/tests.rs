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
        baseline_x: x0,
        vertical_dir: 0,
        font_size_pt: fs,
        font_family: "Carlito".to_owned(),
        bold,
        italic: false,
        color: Rgba8::BLACK,
        preceded_by_space: false,
        followed_by_space: false,
        from_actual_text: false,
        invisible: false,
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
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans,
        rules: vec![],
        images: vec![],
    };
    let doc = reconstruct_document(&[page], &CancellationToken::new()).unwrap();
    assert!(!doc.blocks.iter().any(|b| matches!(b, DocBlock::Table(_))));
}

#[test]
fn narrow_code_columns_do_not_reorder_entries() {
    let mut spans = Vec::new();
    for (y, code, name) in [
        (100.0, "A,B", "First entry"),
        (116.0, "C,D", "Second entry"),
    ] {
        spans.push(make_span(code, 72.0, 90.0, y, 10.0, false));
        spans.push(make_span(name, 132.0, 272.0, y, 10.0, false));
    }
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans,
        rules: vec![],
        images: vec![],
    };
    let doc = reconstruct_document(&[page], &CancellationToken::new()).unwrap();
    let text = doc
        .blocks
        .iter()
        .filter_map(|block| match block {
            DocBlock::Paragraph(p) => {
                Some(p.runs.iter().map(|r| r.text.as_str()).collect::<String>())
            }
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(text, "A,B First entry C,D Second entry");
}

#[test]
fn isolated_margin_labels_stay_with_their_entries() {
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            make_span("A", 72.0, 76.0, 100.0, 6.0, false),
            make_span("First", 112.0, 152.0, 105.0, 11.0, false),
            make_span("B", 72.0, 76.0, 118.0, 6.0, false),
            make_span("Second", 112.0, 162.0, 123.0, 11.0, false),
            make_span("C", 72.0, 76.0, 136.0, 6.0, false),
            make_span("Third", 112.0, 152.0, 141.0, 11.0, false),
        ],
        rules: vec![],
        images: vec![],
    };
    let doc = reconstruct_document(&[page], &CancellationToken::new()).unwrap();
    let text = doc
        .blocks
        .iter()
        .filter_map(|block| match block {
            DocBlock::Paragraph(p) => {
                Some(p.runs.iter().map(|r| r.text.as_str()).collect::<String>())
            }
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(text, "A First B Second C Third");
}

#[test]
fn centered_lines_between_left_aligned_paragraphs_are_not_columns() {
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            make_span("Before", 72.0, 130.0, 100.0, 12.0, false),
            make_span("Middle", 260.0, 330.0, 116.0, 12.0, false),
            make_span("Center", 260.0, 330.0, 132.0, 12.0, false),
            make_span("After", 72.0, 130.0, 148.0, 12.0, false),
        ],
        rules: vec![],
        images: vec![],
    };
    let doc = reconstruct_document(&[page], &CancellationToken::new()).unwrap();
    let text = doc
        .blocks
        .iter()
        .filter_map(|block| match block {
            DocBlock::Paragraph(p) => {
                Some(p.runs.iter().map(|r| r.text.as_str()).collect::<String>())
            }
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ");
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
            DocBlock::Image(_) | DocBlock::Table(_) | DocBlock::SectionBreak(_) => None,
        })
        .collect();

    assert_eq!(
        texts,
        vec!["Document Title", "Left one Left two", "Right one Right two"]
    );
    match &doc.blocks[0] {
        DocBlock::Paragraph(p) => assert_eq!(p.heading_level, Some(1)),
        DocBlock::Image(_) | DocBlock::Table(_) | DocBlock::SectionBreak(_) => {
            panic!("expected heading paragraph")
        }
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
            DocBlock::Image(_) | DocBlock::Table(_) | DocBlock::SectionBreak(_) => None,
        })
        .collect();

    assert_eq!(texts, vec!["Full Heading", "L1 L2 L3", "R1 R2 R3"]);
    match &doc.blocks[0] {
        DocBlock::Paragraph(p) => assert_eq!(p.heading_level, Some(1)),
        DocBlock::Image(_) | DocBlock::Table(_) | DocBlock::SectionBreak(_) => {
            panic!("expected heading paragraph")
        }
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
            DocBlock::SectionBreak(_) => "<SECT>".to_owned(),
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
            make_span(
                "No exercicio da atividade a Primeira Outorgante",
                83.9,
                533.2,
                100.0,
                11.0,
                false,
            ),
            make_span(
                "adiante designada por Cliente para servicos",
                83.9,
                533.2,
                120.2,
                11.0,
                false,
            ),
            make_span("de Informacao e software.", 83.9, 250.0, 140.4, 11.0, false),
            make_span("2.", 65.9, 75.0, 160.6, 12.0, false),
            make_span(
                "Segundo item com texto longo",
                83.9,
                480.0,
                160.6,
                11.0,
                false,
            ),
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
    assert!(
        (p1.indent_left_pt - 18.0).abs() < 0.5,
        "got {}",
        p1.indent_left_pt
    );
    assert!(
        (p1.indent_hanging_pt - 18.0).abs() < 0.5,
        "got {}",
        p1.indent_hanging_pt
    );
    assert!(p1.line_spacing_pt.is_some_and(|ls| (ls - 20.2).abs() < 0.2));
    assert_eq!(p1.space_after_pt, 0.0);
    assert!(
        p1.runs[0].text.starts_with("1.\t"),
        "got {:?}",
        p1.runs[0].text
    );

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
            make_span(
                "Header body text line across width",
                65.9,
                533.2,
                80.0,
                11.0,
                false,
            ),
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
            make_span(
                "Full width line one spanning",
                65.9,
                480.0,
                80.0,
                11.0,
                false,
            ),
            make_span(
                "Full width line two spanning page width",
                65.9,
                530.0,
                100.2,
                11.0,
                false,
            ),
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
            ExtractedRule {
                x0: 70.0,
                y0: 100.0,
                x1: 300.0,
                y1: 100.5,
                horizontal: true,
                thickness_pt: 0.5,
                color: Rgba8::BLACK,
            },
            ExtractedRule {
                x0: 70.0,
                y0: 120.0,
                x1: 300.0,
                y1: 120.5,
                horizontal: true,
                thickness_pt: 0.5,
                color: Rgba8::BLACK,
            },
            ExtractedRule {
                x0: 70.0,
                y0: 150.0,
                x1: 300.0,
                y1: 150.5,
                horizontal: true,
                thickness_pt: 0.5,
                color: Rgba8::BLACK,
            },
            ExtractedRule {
                x0: 70.0,
                y0: 100.0,
                x1: 70.5,
                y1: 150.5,
                horizontal: false,
                thickness_pt: 0.5,
                color: Rgba8::BLACK,
            },
            ExtractedRule {
                x0: 200.0,
                y0: 100.0,
                x1: 200.5,
                y1: 150.5,
                horizontal: false,
                thickness_pt: 0.5,
                color: Rgba8::BLACK,
            },
            ExtractedRule {
                x0: 300.0,
                y0: 100.0,
                x1: 300.5,
                y1: 150.5,
                horizontal: false,
                thickness_pt: 0.5,
                color: Rgba8::BLACK,
            },
        ],
        images: Vec::new(),
    };

    let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
    let Some(DocBlock::Table(table)) = doc.blocks.first() else {
        panic!("expected ruled table, got {:?}", doc.blocks);
    };
    assert!(table.ruled);
    assert_eq!(table.rows.len(), 2);
    assert!(
        table.rows[0].cells[0].paragraphs[0]
            .runs
            .iter()
            .all(|r| !r.underline)
    );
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
    use super::RegionBox;
    use super::page_blocks::assign_box_region;

    let regions = vec![
        RegionBox {
            x0: 72.0,
            y0: 50.0,
            x1: 500.0,
            y1: 120.0,
        },
        RegionBox {
            x0: 240.0,
            y0: 320.0,
            x1: 360.0,
            y1: 340.0,
        },
    ];
    let img_region = assign_box_region(72.0, 150.0, 200.0, 290.0, &regions);
    assert_eq!(
        img_region, 1,
        "isolated vertical-band image must sort before region below"
    );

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
            make_span(
                "Header spanning wider width here",
                72.0,
                460.0,
                80.0,
                11.0,
                false,
            ),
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

#[test]
fn explicit_trailing_space_survives_punctuation_and_opening_delimiters_on_wrap() {
    let mut leader_prev = make_span("Characterization", 72.0, 180.0, 100.0, 11.0, false);
    leader_prev.followed_by_space = true;
    let leader_next = make_span(". . . .", 72.0, 120.0, 113.0, 11.0, false);

    let mut slash_prev = make_span("and/", 72.0, 100.0, 200.0, 11.0, false);
    slash_prev.followed_by_space = true;
    let slash_next = make_span("or", 72.0, 88.0, 213.0, 11.0, false);

    let mut paren_prev = make_span("(", 72.0, 78.0, 300.0, 11.0, false);
    paren_prev.followed_by_space = true;
    let paren_next = make_span("foo", 72.0, 96.0, 313.0, 11.0, false);

    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            leader_prev,
            leader_next,
            slash_prev,
            slash_next,
            paren_prev,
            paren_next,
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
    assert_eq!(texts, vec!["Characterization . . . .", "and/ or", "( foo"]);
}

#[test]
fn no_space_line_join_pairs_join_cjk_rules_and_latex_macros() {
    let cases = [
        ("硕士学", "位论文", "硕士学位论文"),
        (
            "\u{2212}\u{2212}\u{2212}",
            "\u{2212}\u{2212}",
            "\u{2212}\u{2212}\u{2212}\u{2212}\u{2212}",
        ),
        ("{\\ins}", "{\\uline{#1}}", "{\\ins}{\\uline{#1}}"),
        ("[CNS3]", "{\"5A}", "[CNS3]{\"5A}"),
        ("\\", "\\hline", "\\\\hline"),
        ("LR|", "RL", "LR|RL"),
    ];
    for (left, right, expected) in cases {
        let page = ExtractedPage {
            page_index: 0,
            width_pt: 612.0,
            height_pt: 792.0,
            spans: vec![
                make_span(left, 72.0, 200.0, 100.0, 11.0, false),
                make_span(right, 72.0, 140.0, 113.0, 11.0, false),
            ],
            rules: Vec::new(),
            images: Vec::new(),
        };
        let doc = reconstruct_document(&[page], &CancellationToken::new()).expect("reconstruct");
        let joined: String = doc
            .blocks
            .iter()
            .filter_map(|b| match b {
                DocBlock::Paragraph(p) => {
                    Some(p.runs.iter().map(|r| r.text.as_str()).collect::<String>())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(joined, expected, "left={left:?} right={right:?}");
    }

    assert!(!super::finalize_paragraph::is_no_space_line_join_pair(
        "Telephone(s)",
        "(Remove)"
    ));
}

#[test]
fn rtl_visual_lines_reorder_to_logical_order_with_nsm_digits_latin_and_parens() {
    use super::IndexedSpan;
    use super::bidi_line::{build_rtl_runs_from_visual_spans, is_rtl_line, is_rtl_runs};

    fn wrap(spans: &[ExtractedGlyphSpan]) -> Vec<IndexedSpan<'_>> {
        spans
            .iter()
            .enumerate()
            .map(|(orig_idx, span)| IndexedSpan {
                orig_idx,
                span,
                underlined: false,
            })
            .collect()
    }

    // 1. Arabic/Persian visual glyphs with combining mark (NSM) stay attached after base char.
    let s1 = [make_span(
        "\u{0628}\u{064e}\u{0627}\u{062a}",
        100.0,
        140.0,
        100.0,
        12.0,
        false,
    )];
    let idx1 = wrap(&s1);
    assert!(is_rtl_line(&idx1));
    let (runs1, _) = build_rtl_runs_from_visual_spans(&idx1);
    assert!(is_rtl_runs(&runs1));
    assert_eq!(runs1[0].text, "\u{062a}\u{0627}\u{0628}\u{064e}");

    // 2. Mixed RTL + LTR phrase + date digits preserve LTR island order.
    let s2 = [
        make_span("1384/05/24", 100.0, 150.0, 100.0, 12.0, false),
        make_span("Hello", 160.0, 190.0, 100.0, 12.0, false),
        make_span("World", 196.0, 230.0, 100.0, 12.0, false),
        make_span("\u{0628}\u{0627}", 240.0, 260.0, 100.0, 12.0, false),
    ];
    let (runs2, _) = build_rtl_runs_from_visual_spans(&wrap(&s2));
    assert_eq!(runs2[0].text, "\u{0627}\u{0628} Hello World 1384/05/24");

    // 3. Parenthesized digit without ActualText mirrors parens to logical "(2)".
    let s3 = [
        make_span("(2)", 100.0, 120.0, 100.0, 12.0, false),
        make_span("\u{0644}\u{0643}", 130.0, 150.0, 100.0, 12.0, false),
    ];
    let (runs3, _) = build_rtl_runs_from_visual_spans(&wrap(&s3));
    assert_eq!(runs3[0].text, "\u{0643}\u{0644} (2)");

    // 4. ActualText spans are NOT reversed or mirrored internally (pass 2 fixed point).
    let mut act_r = make_span("(", 112.0, 117.0, 100.0, 12.0, false);
    act_r.from_actual_text = true;
    let mut act_num = make_span("2", 105.0, 112.0, 100.0, 12.0, false);
    act_num.from_actual_text = true;
    let mut act_l = make_span(")", 100.0, 105.0, 100.0, 12.0, false);
    act_l.from_actual_text = true;
    let mut act_ar = make_span("\u{0643}\u{0644}", 130.0, 150.0, 100.0, 12.0, false);
    act_ar.from_actual_text = true;
    let (runs4, _) = build_rtl_runs_from_visual_spans(&wrap(&[act_l, act_num, act_r, act_ar]));
    assert_eq!(runs4[0].text, "\u{0643}\u{0644} (2)");
}

#[test]
fn rtl_uax9_numbers_ltr_islands_brackets_and_actual_text_parens() {
    use super::IndexedSpan;
    use super::bidi_line::{build_rtl_runs_from_visual_spans, is_rtl_line};

    fn wrap<'a>(spans: &'a [ExtractedGlyphSpan]) -> Vec<IndexedSpan<'a>> {
        spans
            .iter()
            .enumerate()
            .map(|(orig_idx, span)| IndexedSpan {
                orig_idx,
                span,
                underlined: false,
            })
            .collect()
    }

    // 1. Multi-number sequences stay in visual RTL order (never merged into LTR island).
    let nums = [
        make_span("1", 100.0, 108.0, 100.0, 12.0, false),
        make_span("2", 114.0, 122.0, 100.0, 12.0, false),
        make_span("\u{0627}\u{0644}", 130.0, 150.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&nums)).0[0].text,
        "\u{0644}\u{0627} 2 1"
    );

    // 2. Spaced dash between numbers in AL context reverses (1395 -96 -> 96- 1395).
    let spaced_dash = [
        make_span("1395", 100.0, 124.0, 100.0, 12.0, false),
        make_span("-96", 130.0, 148.0, 100.0, 12.0, false),
        make_span("\u{0627}\u{0644}", 156.0, 176.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&spaced_dash)).0[0].text,
        "\u{0644}\u{0627} 96- 1395"
    );

    // 3. Unspaced hyphen between digits in Arabic AL context does NOT join (UAX #9 W2+W4).
    let al_hyphen = [
        make_span("1389-90", 100.0, 140.0, 100.0, 12.0, false),
        make_span("\u{0633}\u{0627}\u{0644}", 150.0, 180.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&al_hyphen)).0[0].text,
        "\u{0644}\u{0627}\u{0633} 90-1389"
    );

    // 4. Number separated by space from Latin unit reverses (555 nm -> nm 555).
    let num_unit = [
        make_span("555", 100.0, 120.0, 100.0, 12.0, false),
        make_span("nm", 128.0, 146.0, 100.0, 12.0, false),
        make_span("\u{0637}", 156.0, 166.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&num_unit)).0[0].text,
        "\u{0637} nm 555"
    );

    // 5. Hebrew context still allows unspaced ASCII EN-EN hyphen join.
    let he_hyphen = [
        make_span("1999-2000", 100.0, 150.0, 100.0, 12.0, false),
        make_span("\u{05D0}\u{05D1}", 160.0, 180.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&he_hyphen)).0[0].text,
        "\u{05D1}\u{05D0} 1999-2000"
    );

    // 6. Strong LTR island includes flanked operators and matched LTR bracket pairs unmirrored.
    let ltr_ops = [
        make_span("hn=", 100.0, 120.0, 100.0, 12.0, false),
        make_span("E", 126.0, 134.0, 100.0, 12.0, false),
        make_span("\u{0643}\u{0647}", 144.0, 164.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&ltr_ops)).0[0].text,
        "\u{0647}\u{0643} hn= E"
    );

    let mas = [
        make_span("Multi-", 100.0, 130.0, 100.0, 12.0, false),
        make_span("agent", 136.0, 166.0, 100.0, 12.0, false),
        make_span("(mas)", 172.0, 200.0, 100.0, 12.0, false),
        make_span("\u{0627}\u{0632}", 210.0, 228.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&mas)).0[0].text,
        "\u{0632}\u{0627} Multi- agent (mas)"
    );

    // 7. Unspaced number attaches to LTR token (A1, Q2).
    let a1 = [
        make_span("A", 100.0, 108.0, 100.0, 12.0, false),
        make_span("1", 108.0, 114.0, 100.0, 12.0, false),
        make_span("\u{0627}\u{0632}", 124.0, 144.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&a1)).0[0].text,
        "\u{0632}\u{0627} A1"
    );

    // 8. Standalone ActualText ")" "1,3" "(" line is detected as RTL and reordered to "(1,3)".
    let mut rp = make_span(")", 100.0, 104.0, 100.0, 12.0, false);
    rp.from_actual_text = true;
    let mut mid = make_span("1,3", 104.0, 120.0, 100.0, 12.0, false);
    mid.from_actual_text = false;
    let mut lp = make_span("(", 120.0, 124.0, 100.0, 12.0, false);
    lp.from_actual_text = true;
    let pair = [rp, mid, lp];
    let pair_idx = wrap(&pair);
    assert!(is_rtl_line(&pair_idx));
    assert_eq!(
        build_rtl_runs_from_visual_spans(&pair_idx).0[0].text,
        "(1,3)"
    );

    // 9. ActualText hyphen span followed by space preserves the space before digits.
    let mut hyph = make_span(
        "\u{0686}\u{0627}\u{067E} -",
        130.0,
        170.0,
        100.0,
        12.0,
        false,
    );
    hyph.from_actual_text = true;
    let mut yr = make_span("1379", 100.0, 128.0, 100.0, 12.0, false);
    yr.followed_by_space = true;
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&[yr, hyph])).0[0].text,
        "\u{0686}\u{0627}\u{067E} - 1379"
    );

    // 10. Cross-span numeric '/' (3 + / + 1 -> 3/1).
    let cross_slash = [
        make_span("3", 100.0, 106.0, 100.0, 12.0, false),
        make_span("/", 106.0, 110.0, 100.0, 12.0, false),
        make_span("1", 110.0, 116.0, 100.0, 12.0, false),
        make_span("\u{0628}\u{0627}", 124.0, 144.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&cross_slash)).0[0].text,
        "\u{0627}\u{0628} 3/1"
    );

    // 11. Positional W2: 2-1) at paragraph start (no preceding AL) stays 2-1).
    let start_num = [
        make_span("\u{0628}\u{0627}", 100.0, 120.0, 100.0, 12.0, false),
        make_span("2-1)", 130.0, 154.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&start_num)).0[0].text,
        "(2-1 \u{0627}\u{0628}"
    );

    // 12. Rule W7: L .. EN promotes ASCII EN, NOT Persian AN.
    let w7_cpu = [
        make_span("CPU:", 100.0, 130.0, 100.0, 12.0, false),
        make_span("1080", 136.0, 160.0, 100.0, 12.0, false),
        make_span("\u{0632}", 170.0, 180.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&w7_cpu)).0[0].text,
        "\u{0632} CPU: 1080"
    );
    let w7_js = [
        make_span("J.s", 100.0, 118.0, 100.0, 12.0, false),
        make_span("10", 124.0, 136.0, 100.0, 12.0, false),
        make_span("*", 142.0, 148.0, 100.0, 12.0, false),
        make_span("6/6", 154.0, 172.0, 100.0, 12.0, false),
        make_span("\u{0632}", 182.0, 192.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&w7_js)).0[0].text,
        "\u{0632} J.s 10 * 6/6"
    );
    let w7_nm = [
        make_span("nm", 100.0, 118.0, 100.0, 12.0, false),
        make_span("555", 124.0, 142.0, 100.0, 12.0, false),
        make_span("\u{0632}", 152.0, 162.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&w7_nm)).0[0].text,
        "\u{0632} nm 555"
    );
    let w7_a2 = [
        make_span("A2\u{2208}2", 100.0, 130.0, 100.0, 12.0, false),
        make_span("\u{0632}", 140.0, 150.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&w7_a2)).0[0].text,
        "\u{0632} A2\u{2208}2"
    );
    let w7_an = [
        make_span("CPU", 100.0, 124.0, 100.0, 12.0, false),
        make_span("\u{0661}\u{0662}\u{0663}", 132.0, 152.0, 100.0, 12.0, false),
        make_span("\u{0632}", 162.0, 172.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&w7_an)).0[0].text,
        "\u{0632} \u{0661}\u{0662}\u{0663} CPU"
    );

    // 13. Rule N0(c): reversed bracket barriers prevent LTR island merging across brackets.
    let n0_rev = [
        make_span("f(Y1)", 100.0, 130.0, 100.0, 12.0, false),
        make_span("=", 134.0, 140.0, 100.0, 12.0, false),
        make_span("]", 142.0, 146.0, 100.0, 12.0, false),
        make_span("X", 146.0, 154.0, 100.0, 12.0, false),
        make_span("[", 154.0, 158.0, 100.0, 12.0, false),
        make_span("\u{0632}", 166.0, 176.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&n0_rev)).0[0].text,
        "\u{0632} [X]= f(Y1)"
    );

    let mut np_close = make_span(")", 100.0, 104.0, 100.0, 12.0, false);
    np_close.from_actual_text = true;
    let np_mid = make_span("n \u{2212}1", 104.0, 130.0, 100.0, 12.0, false);
    let mut np_open = make_span("(", 130.0, 134.0, 100.0, 12.0, false);
    np_open.from_actual_text = true;
    let np_ar = make_span("\u{0632}", 144.0, 154.0, 100.0, 12.0, false);
    let n0_paren = [np_close, np_mid, np_open, np_ar];
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&n0_paren)).0[0].text,
        "\u{0632} (n \u{2212}1)"
    );

    // 14. Adjacent unspaced multi-span Number stays LTR.
    let adj_num = [
        make_span("\u{06F8}", 100.0, 106.0, 100.0, 12.0, false),
        make_span("07", 106.0, 118.0, 100.0, 12.0, false),
        make_span("\u{0632}", 128.0, 138.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&adj_num)).0[0].text,
        "\u{0632} \u{06F8}07"
    );

    // 15. Quranic ornate parentheses mirror without ActualText and do not double-mirror with it.
    let quran = [
        make_span(
            "\u{FD3E}\u{0661}\u{0666}\u{FD3F}",
            100.0,
            130.0,
            100.0,
            12.0,
            false,
        ),
        make_span("\u{0632}", 140.0, 150.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&quran)).0[0].text,
        "\u{0632} \u{FD3E}\u{0661}\u{0666}\u{FD3F}"
    );
    let mut ql = make_span("\u{FD3F}", 100.0, 106.0, 100.0, 12.0, false);
    ql.from_actual_text = true;
    let qd = make_span("\u{0661}\u{0666}", 106.0, 118.0, 100.0, 12.0, false);
    let mut qr = make_span("\u{FD3E}", 118.0, 124.0, 100.0, 12.0, false);
    qr.from_actual_text = true;
    let qa = make_span("\u{0632}", 134.0, 144.0, 100.0, 12.0, false);
    assert_eq!(
        build_rtl_runs_from_visual_spans(&wrap(&[ql, qd, qr, qa])).0[0].text,
        "\u{0632} \u{FD3E}\u{0661}\u{0666}\u{FD3F}"
    );
}

#[test]
fn multi_run_em_dash_and_extended_no_space_join_pairs_and_first_word_width() {
    use super::finalize_paragraph::{is_no_space_boundary, is_no_space_line_join_pair};

    // Extended no-space pairs.
    for (prev, next) in [
        ("}", "["),
        (")", "{"),
        ("]", "["),
        (",", "\\end"),
        (".", "\\end"),
        ("$", "\\mathbf"),
        (":", "\\Docs"),
        ("/", "\\endsave"),
        ("/?", "paper=2832"),
        ("cos?", "uri=1"),
        ("\u{FFFD}", "\u{FFFD}"),
    ] {
        assert!(
            is_no_space_line_join_pair(prev, next),
            "expected no-space join for ({prev:?}, {next:?})"
        );
    }
    assert!(!is_no_space_line_join_pair("What?", "Yes"));
    assert!(!is_no_space_line_join_pair(")", "("));
    assert!(!is_no_space_boundary("hello ", "world"));
    assert!(is_no_space_boundary("Green\u{2014}", "generated"));

    // Multi-run line ending in em-dash joins without inserting a space.
    let s1 = make_span("Green", 72.0, 120.0, 100.0, 12.0, false);
    let mut s2 = make_span("\u{2014}", 120.0, 132.0, 100.0, 12.0, false);
    s2.color = Rgba8::rgb(0x00, 0xAA, 0x00);
    let s3 = make_span("generated", 72.0, 140.0, 114.0, 12.0, false);
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![s1, s2, s3],
        rules: Vec::new(),
        images: Vec::new(),
    };
    let doc = reconstruct_document(&[page], &CancellationToken::new()).unwrap();
    let DocBlock::Paragraph(p) = &doc.blocks[0] else {
        panic!("expected paragraph");
    };
    let joined: String = p.runs.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(joined, "Green\u{2014}generated");

    // Multi-span unspaced leading token (`{` + `0sp}`) computes full first_word_width
    // and avoids false trailing_gap paragraph break on wrapped LaTeX/URL tokens.
    let wide_l1 = make_span(
        "The output looks like: \\pospxywhd{text:54}{54}{21326sp}",
        72.0,
        360.0,
        100.0,
        12.0,
        false,
    );
    let mut tok_a = make_span("{", 72.0, 78.0, 114.0, 12.0, false);
    tok_a.color = Rgba8::rgb(0x22, 0x22, 0x22);
    let tok_b = make_span("0sp}", 78.0, 180.0, 114.0, 12.0, false);
    let tok_c = make_span("and more text", 188.0, 390.0, 114.0, 12.0, false);
    let page_tok = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![wide_l1, tok_a, tok_b, tok_c],
        rules: Vec::new(),
        images: Vec::new(),
    };
    let doc_tok = reconstruct_document(&[page_tok], &CancellationToken::new()).unwrap();
    assert_eq!(
        doc_tok.blocks.len(),
        1,
        "wrapped `}}{{0sp}}` must stay in one paragraph"
    );

    // Wide gap (> 2.0 * fs) across an ambiguous `/` boundary breaks into separate paragraphs.
    let p_a = make_span("and/", 72.0, 100.0, 100.0, 12.0, false);
    let p_b = make_span("or", 72.0, 88.0, 132.0, 12.0, false);
    let page_gap = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![p_a, p_b],
        rules: Vec::new(),
        images: Vec::new(),
    };
    let doc_gap = reconstruct_document(&[page_gap], &CancellationToken::new()).unwrap();
    assert_eq!(doc_gap.blocks.len(), 2);
}

#[test]
fn intervening_image_breaks_paragraph_while_background_image_does_not() {
    use crate::pdf_import::collector::ExtractedImage;

    let make_img = |x0, y0, x1, y1| ExtractedImage {
        x0,
        y0,
        x1,
        y1,
        width_px: 10,
        height_px: 10,
        png_bytes: vec![],
    };
    let page_split = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            make_span("First line above", 72.0, 200.0, 100.0, 12.0, false),
            make_span("Second line below", 72.0, 200.0, 116.0, 12.0, false),
        ],
        rules: Vec::new(),
        images: vec![make_img(72.0, 102.0, 140.0, 105.0)],
    };
    let doc_split = reconstruct_document(&[page_split], &CancellationToken::new()).unwrap();
    let para_count_split = doc_split
        .blocks
        .iter()
        .filter(|b| matches!(b, DocBlock::Paragraph(_)))
        .count();
    assert_eq!(para_count_split, 2);

    let page_bg = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            make_span("First line above", 72.0, 200.0, 100.0, 12.0, false),
            make_span("Second line below", 72.0, 200.0, 116.0, 12.0, false),
        ],
        rules: Vec::new(),
        images: vec![make_img(0.0, 0.0, 612.0, 792.0)],
    };
    let doc_bg = reconstruct_document(&[page_bg], &CancellationToken::new()).unwrap();
    let para_count_bg = doc_bg
        .blocks
        .iter()
        .filter(|b| matches!(b, DocBlock::Paragraph(_)))
        .count();
    assert_eq!(para_count_bg, 1);
}

#[test]
fn small_page_infers_compact_margins() {
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 187.0,
        height_pt: 88.0,
        spans: vec![make_span("put", 10.0, 160.0, 44.0, 24.0, false)],
        rules: Vec::new(),
        images: Vec::new(),
    };
    let doc = reconstruct_document(&[page], &CancellationToken::new()).unwrap();
    let m = doc.margins_pt.expect("small page margins inferred");
    assert!(m.left < 18.0 && m.left >= 4.0, "got left={}", m.left);
    assert!(m.top < 18.0 && m.top >= 4.0, "got top={}", m.top);
}

#[test]
fn prev_followed_by_space_preserves_narrow_inter_span_gap_for_ltr_and_rtl() {
    use super::IndexedSpan;
    use super::bidi_line::build_rtl_runs_from_visual_spans;

    // LTR narrow gap (1.0pt < 0.22 * 12pt = 2.64pt) with prev.followed_by_space = true.
    let mut left = make_span("alpha", 72.0, 100.0, 100.0, 12.0, false);
    left.followed_by_space = true;
    let right = make_span("beta", 101.0, 125.0, 100.0, 12.0, false);
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![left, right],
        rules: Vec::new(),
        images: Vec::new(),
    };
    let doc = reconstruct_document(&[page], &CancellationToken::new()).unwrap();
    let DocBlock::Paragraph(p) = &doc.blocks[0] else {
        panic!("expected paragraph");
    };
    assert_eq!(p.runs[0].text, "alpha beta");

    // RTL narrow gap between digits and Arabic word with prev.followed_by_space = true.
    let mut num = make_span("1379", 100.0, 124.0, 100.0, 12.0, false);
    num.followed_by_space = true;
    let ar = make_span("\u{0628}\u{0627}", 125.0, 145.0, 100.0, 12.0, false);
    let indexed = [
        IndexedSpan {
            orig_idx: 0,
            span: &num,
            underlined: false,
        },
        IndexedSpan {
            orig_idx: 1,
            span: &ar,
            underlined: false,
        },
    ];
    let (rtl_runs, _) = build_rtl_runs_from_visual_spans(&indexed);
    assert_eq!(rtl_runs[0].text, "\u{0627}\u{0628} 1379");
}

#[test]
fn ltr_line_reorders_embedded_rtl_islands_and_alternating_rtl_stays_single_column() {
    use super::IndexedSpan;
    use super::bidi_line::build_ltr_runs_with_rtl_islands;

    // Visual LTR line with embedded RTL island containing "[" between RTL words:
    //   "based on"  "ال"  "["  "و"  "philosophical"
    // Logical island reverses to "و [ لا" (with "لا" normalized from visual "ال").
    let spans = [
        make_span("based on", 50.0, 110.0, 100.0, 12.0, false),
        make_span("\u{0627}\u{0644}", 118.0, 134.0, 100.0, 12.0, false),
        make_span("[", 140.0, 145.0, 100.0, 12.0, false),
        make_span("\u{0648}", 151.0, 162.0, 100.0, 12.0, false),
        make_span("philosophical", 170.0, 260.0, 100.0, 12.0, false),
    ];
    let indexed: Vec<IndexedSpan<'_>> = spans
        .iter()
        .enumerate()
        .map(|(orig_idx, span)| IndexedSpan {
            orig_idx,
            span,
            underlined: false,
        })
        .collect();
    let (runs, _) = build_ltr_runs_with_rtl_islands(&indexed);
    assert_eq!(
        runs.iter().map(|r| r.text.as_str()).collect::<String>(),
        "based on \u{0648} ] \u{0644}\u{0627} philosophical"
    );

    // Alternating left-aligned LTR / right-aligned RTL lines with <25% vertical graze
    // must remain in strict top-to-bottom order rather than splitting into two columns.
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            make_span("n1", 72.0, 92.0, 200.0, 12.0, false),
            make_span("\u{062f}\u{0631}", 500.0, 520.0, 211.0, 12.0, false),
            make_span("w2", 72.0, 92.0, 222.0, 12.0, false),
            make_span("\u{0645}\u{0627}", 500.0, 520.0, 233.0, 12.0, false),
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
        vec!["n1", "\u{0631}\u{062f}", "w2", "\u{0627}\u{0645}"]
    );
}

#[test]
fn uba_w5_percent_and_wrapped_rtl_flush_right_tail_reorder_correctly() {
    use super::IndexedSpan;

    fn wrap(spans: &[ExtractedGlyphSpan]) -> Vec<IndexedSpan<'_>> {
        spans
            .iter()
            .enumerate()
            .map(|(orig_idx, span)| IndexedSpan {
                orig_idx,
                span,
                underlined: false,
            })
            .collect()
    }

    // 1. UBA W5: % attached to EN digits stays glued to EN when not preceded by AL
    // (start-of-line, after Latin, or Hebrew R), and does not join after Arabic AL (W2+W5).
    let pct_start = [
        make_span("\u{062f}\u{0648}\u{0628}", 100.0, 130.0, 100.0, 12.0, false),
        make_span("33/8%", 140.0, 180.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        super::bidi_line::build_rtl_runs_from_visual_spans(&wrap(&pct_start)).0[0].text,
        "33/8% \u{0628}\u{0648}\u{062f}"
    );
    let pct_after_latin = [
        make_span("\u{0631}\u{062f}", 100.0, 120.0, 100.0, 12.0, false),
        make_span("85", 130.0, 148.0, 100.0, 12.0, false),
        make_span("%", 148.0, 158.0, 100.0, 12.0, false),
        make_span("o", 168.0, 178.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        super::bidi_line::build_rtl_runs_from_visual_spans(&wrap(&pct_after_latin)).0[0].text,
        "o 85% \u{062f}\u{0631}"
    );
    let pct_hebrew = [
        make_span("\u{05d1}\u{05d0}", 100.0, 120.0, 100.0, 12.0, false),
        make_span("85", 130.0, 148.0, 100.0, 12.0, false),
        make_span("%", 148.0, 158.0, 100.0, 12.0, false),
        make_span("\u{05d3}\u{05d2}", 180.0, 210.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        super::bidi_line::build_rtl_runs_from_visual_spans(&wrap(&pct_hebrew)).0[0].text,
        "\u{05d2}\u{05d3} 85% \u{05d0}\u{05d1}"
    );
    let pct_after_al = [
        make_span("33/8%", 100.0, 140.0, 100.0, 12.0, false),
        make_span("\u{062f}\u{0648}\u{0628}", 150.0, 180.0, 100.0, 12.0, false),
    ];
    assert_eq!(
        super::bidi_line::build_rtl_runs_from_visual_spans(&wrap(&pct_after_al)).0[0].text,
        "\u{0628}\u{0648}\u{062f} %33/8"
    );

    // 2. Wrapped RTL paragraph whose short flush-right tail line has more LTR chars ("IMRT").
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            // Line 1 visual left->right: [tail_rtl] [head_rtl] flush right at x1=520
            make_span(
                "\u{06cc}\u{0644}\u{0627}\u{062d} \u{0631}\u{062f}",
                300.0,
                520.0,
                100.0,
                12.0,
                false,
            ),
            // Line 2 visual left->right: [IMRT] [که] flush right at x1=520 (shorter x0=440!)
            make_span("IMRT", 440.0, 480.0, 116.0, 12.0, false),
            make_span("\u{0647}\u{06a9}", 486.0, 520.0, 116.0, 12.0, false),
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
        texts.len(),
        1,
        "wrapped RTL tail must stay merged: {texts:?}"
    );
    assert_eq!(
        texts[0],
        "\u{062f}\u{0631} \u{062d}\u{0627}\u{0644}\u{06cc} \u{06a9}\u{0647} IMRT"
    );
}

#[test]
fn infer_page_margins_keeps_85pt_a4_and_clamps_full_bleed_images() {
    use crate::pdf_import::collector::ExtractedImage;

    let a4 = ExtractedPage {
        page_index: 0,
        width_pt: 595.0,
        height_pt: 842.0,
        spans: vec![
            make_span("Body start", 85.0, 510.0, 90.0, 11.0, false),
            make_span("Body end", 85.0, 510.0, 750.0, 11.0, false),
        ],
        rules: Vec::new(),
        images: Vec::new(),
    };
    let doc_a4 = reconstruct_document(&[a4], &CancellationToken::new()).expect("a4");
    let m_a4 = doc_a4.margins_pt.expect("margins inferred");
    assert!(
        (m_a4.left - 85.0).abs() <= 1.0 && (m_a4.right - 85.0).abs() <= 1.0,
        "A4 3cm margins must not cap at 72pt: {m_a4:?}"
    );

    let full_bleed = ExtractedPage {
        page_index: 0,
        width_pt: 595.0,
        height_pt: 842.0,
        spans: Vec::new(),
        rules: Vec::new(),
        images: vec![ExtractedImage {
            x0: -2.0,
            y0: -1.0,
            x1: 597.0,
            y1: 844.0,
            width_px: 100,
            height_px: 100,
            png_bytes: Vec::new(),
        }],
    };
    let doc_bleed = reconstruct_document(&[full_bleed], &CancellationToken::new()).expect("bleed");
    let m_bleed = doc_bleed.margins_pt.expect("full-bleed margins inferred");
    assert!(
        (m_bleed.left - 18.0).abs() <= 0.1 && (m_bleed.top - 18.0).abs() <= 0.1,
        "full-bleed image must clamp to min margin: {m_bleed:?}"
    );
}

#[test]
fn rotated_vertical_down_and_persian_up_reconstruct_cleanly() {
    let make_vert = |text: &str, x0: f64, y0: f64, y1: f64, dir: i8| ExtractedGlyphSpan {
        text: text.to_owned(),
        x0,
        y0,
        x1: x0 + 9.0,
        y1,
        baseline_y: if dir == 1 { y1 } else { y0 },
        baseline_x: x0 + 7.0,
        vertical_dir: dir,
        font_size_pt: 10.0,
        font_family: "Carlito".to_owned(),
        bold: false,
        italic: false,
        color: Rgba8::BLACK,
        preceded_by_space: false,
        followed_by_space: false,
        from_actual_text: false,
        invisible: false,
    };

    // Horizontal line at y=200 plus 90° CCW bottom-to-top Persian spans and 90° CW top-to-bottom label.
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans: vec![
            make_span("Hello world", 72.0, 200.0, 200.0, 11.0, false),
            make_vert("ا", 14.0, 203.0, 210.0, 1),
            make_vert("ب", 14.0, 195.0, 202.0, 1),
            make_vert("Top", 590.0, 100.0, 120.0, -1),
            make_vert("Bot", 590.0, 130.0, 150.0, -1),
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
    assert!(
        texts.iter().any(|t| t == "Hello world"),
        "horizontal line must not be shredded: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "با"),
        "90 deg CCW Persian margin spans must reorder logically: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "Top Bot"),
        "90 deg CW vertical spans must read top-to-bottom: {texts:?}"
    );
}

#[test]
fn query_question_mark_before_ampersand_joins_without_space() {
    assert!(super::is_no_space_boundary("PortalAction?", "&MODE=MAIN"));
    assert!(!super::is_no_space_boundary("Why?", "&more"));
}
