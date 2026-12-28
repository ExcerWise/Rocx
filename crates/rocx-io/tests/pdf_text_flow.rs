//! Regression coverage for text fragmented across PDF line boundaries.
use rocx_io::CancellationToken;
use rocx_io::pdf_import::collector::{ExtractedGlyphSpan, ExtractedPage};
use rocx_io::pdf_import::structure::{DocBlock, reconstruct_document};
use rocx_paint_ir::Rgba8;

#[test]
fn closing_punctuation_and_parentheses_survive_line_wrapping() {
    let text = reconstruct(&["A long phrase (", "term", ", ending"]);
    assert_eq!(text, "A long phrase (term, ending");
    assert_eq!(reconstruct(&["quoted “", "‘nested"]), "quoted “ ‘nested");
}

#[test]
fn numbered_items_do_not_join_a_preceding_hyphenated_line() {
    assert_eq!(
        reconstruct(&["regulatory re-", "(1) The Department"]),
        "regulatory re- (1) The Department"
    );
    assert_eq!(
        reconstruct(&["Institu-", "(b) Applicability"]),
        "Institu- (b) Applicability"
    );
    assert_eq!(reconstruct(&["non-", "metal"]), "non-metal");
}

fn reconstruct(lines: &[&str]) -> String {
    let spans = lines
        .iter()
        .enumerate()
        .map(|(i, text)| {
            let y = 100.0 + 14.0 * i as f64;
            ExtractedGlyphSpan {
                text: (*text).into(),
                x0: 72.0,
                x1: 165.0,
                y0: y - 9.0,
                y1: y + 2.0,
                baseline_y: y,
                baseline_x: 72.0,
                vertical_dir: 0,
                font_size_pt: 11.0,
                font_family: "Carlito".into(),
                bold: false,
                italic: false,
                color: Rgba8::BLACK,
                preceded_by_space: false,
                followed_by_space: false,
                from_actual_text: false,
                invisible: false,
            }
        })
        .collect();
    let page = ExtractedPage {
        page_index: 0,
        width_pt: 612.0,
        height_pt: 792.0,
        spans,
        rules: Vec::new(),
        images: Vec::new(),
    };
    let doc = reconstruct_document(&[page], &CancellationToken::new()).unwrap();
    doc.blocks
        .iter()
        .map(|block| {
            let DocBlock::Paragraph(para) = block else {
                panic!("expected paragraph");
            };
            para.runs
                .iter()
                .map(|r| r.text.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join(" ")
}
