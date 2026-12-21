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
