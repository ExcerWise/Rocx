use rocx_contracts::PrintCommentsMode;
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_paint_ir::{DisplayCommand, PageDisplayList, Rgba8, kurbo};

use super::{PrintableCommentItem, apply_print_comments_mode};

fn sample_pages() -> Vec<PageDisplayList> {
    (0..2)
        .map(|idx| {
            let mut page = PageDisplayList::new(idx, 612.0, 792.0).unwrap();
            page.push(DisplayCommand::FillRect {
                rect: kurbo::Rect::new(0.0, 0.0, 612.0, 792.0),
                color: Rgba8::WHITE,
            });
            page
        })
        .collect()
}

fn sample_comments() -> Vec<PrintableCommentItem> {
    vec![
        PrintableCommentItem {
            index: 1,
            page_index: 0,
            anchor_y_pt: 140.0,
            author: "Alice".to_owned(),
            timestamp: "2026-11-27".to_owned(),
            text: "Verify revenue figure against Q4 audit ledger.".to_owned(),
            resolved: false,
        },
        PrintableCommentItem {
            index: 2,
            page_index: 1,
            anchor_y_pt: 260.0,
            author: "Bob".to_owned(),
            timestamp: "2026-11-28".to_owned(),
            text: "Updated appendix reference per legal review.".to_owned(),
            resolved: true,
        },
    ]
}

#[test]
fn print_comments_mode_emits_in_margins_end_of_page_and_end_of_document() {
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let pages = sample_pages();
    let comments = sample_comments();

    // None: exact page count and commands preserved.
    let none_out = apply_print_comments_mode(&pages, &comments, PrintCommentsMode::None, &fonts);
    assert_eq!(none_out.len(), pages.len());
    assert_eq!(none_out[0].content_hash(), pages[0].content_hash());
    assert_eq!(none_out[1].content_hash(), pages[1].content_hash());

    // EndOfDocument: appends summary page with bordered cards & shaped glyphs.
    let eod_a =
        apply_print_comments_mode(&pages, &comments, PrintCommentsMode::EndOfDocument, &fonts);
    let eod_b =
        apply_print_comments_mode(&pages, &comments, PrintCommentsMode::EndOfDocument, &fonts);
    assert_eq!(eod_a, eod_b);
    assert_eq!(eod_a.len(), 3);
    let summary_page = &eod_a[2];
    assert!(
        summary_page
            .commands
            .iter()
            .any(|c| matches!(c, DisplayCommand::StrokeRect { .. }))
    );
    assert!(summary_page.commands.iter().any(|c| matches!(
        c,
        DisplayCommand::DrawGlyphRun { glyphs, .. }
            | DisplayCommand::DrawGlyphRunStyled { glyphs, .. }
        if !glyphs.is_empty()
    )));

    // EndOfPage: inserts a dedicated comment sheet immediately after each commented page.
    let eop_out =
        apply_print_comments_mode(&pages, &comments, PrintCommentsMode::EndOfPage, &fonts);
    assert_eq!(eop_out.len(), 4);
    assert_eq!(eop_out[0].commands.len(), 1);
    assert!(
        eop_out[1]
            .commands
            .iter()
            .any(|c| matches!(c, DisplayCommand::StrokeRect { .. }))
    );
    assert!(eop_out[3].commands.iter().any(|c| matches!(
        c,
        DisplayCommand::DrawGlyphRun { glyphs, .. }
            | DisplayCommand::DrawGlyphRunStyled { glyphs, .. }
        if !glyphs.is_empty()
    )));

    // InMargins: expands margin strip & emits bordered callout cards + leader lines + glyphs.
    let margins_a =
        apply_print_comments_mode(&pages, &comments, PrintCommentsMode::InMargins, &fonts);
    let margins_b =
        apply_print_comments_mode(&pages, &comments, PrintCommentsMode::InMargins, &fonts);
    assert_eq!(margins_a, margins_b);
    assert_eq!(margins_a.len(), 2);
    assert!(margins_a[0].width_pt > 612.0);
    assert!(
        margins_a[0]
            .commands
            .iter()
            .any(|c| matches!(c, DisplayCommand::StrokeRect { .. }))
    );
    assert!(margins_a[0].commands.iter().any(|c| matches!(
        c,
        DisplayCommand::StrokePath { .. } | DisplayCommand::StrokePathStyled { .. }
    )));
    assert!(margins_a[0].commands.iter().any(|c| matches!(
        c,
        DisplayCommand::DrawGlyphRun { glyphs, .. }
            | DisplayCommand::DrawGlyphRunStyled { glyphs, .. }
        if !glyphs.is_empty()
    )));
}

#[test]
fn comments_mode_handles_empty_comments_wrapping_and_pagination() {
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let pages = sample_pages();

    assert_eq!(
        apply_print_comments_mode(&pages, &[], PrintCommentsMode::EndOfDocument, &fonts),
        pages
    );
    assert!(
        apply_print_comments_mode(
            &[],
            &sample_comments(),
            PrintCommentsMode::InMargins,
            &fonts
        )
        .is_empty()
    );

    // Many comments with long tokens trigger deterministic wrapping & multi-page pagination.
    let many: Vec<PrintableCommentItem> = (1..=30)
            .map(|idx| PrintableCommentItem {
                index: idx,
                page_index: 0,
                anchor_y_pt: 50.0,
                author: String::new(),
                timestamp: String::new(),
                text: format!(
                    "Comment #{idx} https://example.com/{} needs careful verification across paragraphs.\nSecond line.",
                    "x".repeat(40)
                ),
                resolved: idx % 2 == 0,
            })
            .collect();

    let eod_many =
        apply_print_comments_mode(&pages, &many, PrintCommentsMode::EndOfDocument, &fonts);
    assert!(eod_many.len() > 3, "30 comments must paginate cleanly");
    for (i, p) in eod_many.iter().enumerate() {
        assert_eq!(p.page_index, i);
    }

    let margin_overflow =
        apply_print_comments_mode(&pages, &many, PrintCommentsMode::InMargins, &fonts);
    assert!(
        margin_overflow.len() > 2,
        "margin overflow must spill cleanly"
    );
}
