use rocx_contracts::{PrintColorMode, PrintCommentsMode};
use rocx_paint_ir::{DisplayCommand, PageDisplayList, Rgba8, kurbo};

use crate::{
    PrintError, PrintableCommentItem, build_print_pdf_with_comments, render_display_lists_to_pdf,
};

#[test]
fn renders_display_list_to_valid_pdf_bytes_and_rejects_empty() {
    assert!(matches!(
        render_display_lists_to_pdf(&[]),
        Err(PrintError::PdfBuild(_))
    ));

    let mut page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(72.0, 72.0, 540.0, 144.0),
        color: Rgba8::rgb(30, 64, 175),
    });
    let bytes = render_display_lists_to_pdf(&[page]).expect("build pdf");
    assert!(bytes.starts_with(b"%PDF-1."));
    assert!(bytes.windows(5).any(|w| w == b"%%EOF"));
}

#[test]
fn build_print_pdf_handles_collated_and_uncollated_copies_with_imposition() {
    let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
    let p0 = PageDisplayList::new(0, 612.0, 792.0).expect("p0");
    let p1 = PageDisplayList::new(1, 612.0, 792.0).expect("p1");
    let pages = [p0, p1];

    for collate in [true, false] {
        let cfg = crate::PrintPipelineConfig {
            job: crate::PrintJobConfig {
                range_spec: Some("1-2".to_owned()),
                parity: crate::PrintParity::All,
                copies: 2,
                collate,
            },
            imposition: crate::ImpositionMode::NUp {
                pages_per_sheet: crate::NUpCount::Two,
                order: crate::NUpOrder::LeftToRightTopToBottom,
                draw_borders: false,
            },
            sheet_size: Some(crate::SheetSize::LETTER_LANDSCAPE),
            ..Default::default()
        };
        let pdf_bytes = crate::build_print_pdf(&pages, &fonts, &cfg).expect("print pdf");
        assert!(pdf_bytes.starts_with(b"%PDF-1."));
    }

    let err = PrintError::TooManyCopies(1000);
    assert!(err.to_string().contains("1000"));
}

#[test]
fn build_print_pdf_with_comments_applies_comments_and_color_before_imposition() {
    let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
    let mut p0 = PageDisplayList::new(0, 612.0, 792.0).expect("p0");
    p0.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(0.0, 0.0, 612.0, 792.0),
        color: Rgba8::WHITE,
    });
    let mut p1 = PageDisplayList::new(1, 612.0, 792.0).expect("p1");
    p1.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(50.0, 50.0, 200.0, 120.0),
        color: Rgba8::rgb(200, 40, 20),
    });
    let pages = [p0, p1];
    let comments = vec![
        PrintableCommentItem {
            index: 1,
            page_index: 0,
            anchor_y_pt: 120.0,
            author: "Alice".to_owned(),
            timestamp: "2026-11-27".to_owned(),
            text: "Included comment".to_owned(),
            resolved: false,
        },
        PrintableCommentItem {
            index: 2,
            page_index: 1,
            anchor_y_pt: 200.0,
            author: "Bob".to_owned(),
            timestamp: "2026-11-28".to_owned(),
            text: "Filtered out when printing page 1".to_owned(),
            resolved: false,
        },
    ];

    let cfg = crate::PrintPipelineConfig {
        job: crate::PrintJobConfig {
            range_spec: Some("1".to_owned()),
            parity: crate::PrintParity::All,
            copies: 1,
            collate: true,
        },
        color_mode: PrintColorMode::Grayscale,
        comments_mode: PrintCommentsMode::EndOfDocument,
        ..Default::default()
    };
    let pdf_a = build_print_pdf_with_comments(&pages, &comments, &fonts, &cfg).expect("pdf");
    let pdf_b = build_print_pdf_with_comments(&pages, &comments, &fonts, &cfg).expect("pdf");
    assert_eq!(pdf_a, pdf_b);
    assert!(pdf_a.starts_with(b"%PDF-1."));
}

#[test]
fn print_pdf_pipeline_handles_brush_layers_clip_path_and_stroked_glyphs() {
    use rocx_paint_ir::{
        BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipPathCommand,
        LayerBlendMode, PaintBrush, PaintFillRule, PaintGradientStop, PositionedGlyph, StrokeCap,
        StrokeDash, StrokeJoin, StrokedGlyphRun,
    };

    let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
    let mut page = PageDisplayList::new(0, 300.0, 400.0).expect("page");
    let mut p = kurbo::BezPath::new();
    p.move_to((20.0, 20.0));
    p.line_to((200.0, 20.0));
    p.line_to((200.0, 120.0));
    p.line_to((20.0, 120.0));
    p.close_path();

    page.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
        path: p.clone(),
        fill_rule: PaintFillRule::EvenOdd,
    })));
    page.push(DisplayCommand::PushLayer {
        blend_mode: LayerBlendMode::Overlay,
        opacity: 0.75,
        blur_radius_pt: 2.0,
    });
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: p.clone(),
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::LinearGradient {
            start: kurbo::Point::new(20.0, 0.0),
            end: kurbo::Point::new(200.0, 0.0),
            spread: BrushSpread::Pad,
            stops: vec![
                PaintGradientStop {
                    offset: 0.0,
                    color: Rgba8::rgb(200, 50, 50),
                },
                PaintGradientStop {
                    offset: 1.0,
                    color: Rgba8::rgb(50, 50, 200),
                },
            ],
            transform: kurbo::Affine::IDENTITY,
        },
    })));
    page.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
        path: p,
        style: BrushStrokeStyle {
            brush: PaintBrush::Solid(Rgba8::rgb(10, 10, 10)),
            width_pt: 2.0,
            miter_limit: 4.0,
            cap: StrokeCap::Round,
            join: StrokeJoin::Round,
            dash: StrokeDash::Dashed,
            custom_dash: None,
        },
    })));
    page.push(DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
        font_key: 1,
        size_pt: 18.0,
        synthesis_flags: 0,
        variations: Vec::new(),
        glyphs: vec![PositionedGlyph {
            glyph_id: 1,
            x: 40.0,
            y: 80.0,
        }],
        stroke: BrushStrokeStyle {
            brush: PaintBrush::Solid(Rgba8::BLACK),
            width_pt: 1.0,
            miter_limit: 4.0,
            cap: StrokeCap::Butt,
            join: StrokeJoin::Miter,
            dash: StrokeDash::Solid,
            custom_dash: None,
        },
    })));
    page.push(DisplayCommand::PopLayer);
    page.push(DisplayCommand::PopClip);

    let cfg = crate::PrintPipelineConfig {
        color_mode: PrintColorMode::Grayscale,
        imposition: crate::ImpositionMode::NUp {
            pages_per_sheet: crate::NUpCount::Two,
            order: crate::NUpOrder::LeftToRightTopToBottom,
            draw_borders: true,
        },
        sheet_size: Some(crate::SheetSize::LETTER_LANDSCAPE),
        ..Default::default()
    };
    let bytes = crate::build_print_pdf(&[page], &fonts, &cfg).expect("print pdf");
    assert!(bytes.starts_with(b"%PDF-1."));
}
