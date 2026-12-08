#![forbid(unsafe_code)]

use std::io::Cursor;
use std::sync::Arc;

use rocx_fonts::{
    DiscoveryMode, FontFallbackSpec, FontRegistry, ShapingOptions, segment_paragraph_runs,
    shape_run,
};
use rocx_paint_ir::images::decode_raster_image;
use rocx_paint_ir::{
    DisplayCommand, PageDisplayList, PositionedGlyph, Rgba8, SYNTHESIS_FAUX_ITALIC, StrokeDash,
};
use rocx_print::render_display_lists_to_pdf_with_fonts;

#[test]
fn pdf_exports_glyphs_dashed_borders_and_images_without_stub_skips() {
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let fallback = FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Calibri"),
        ..FontFallbackSpec::default()
    };
    let script_runs = segment_paragraph_runs("PDF Parity", false, &fallback);
    let shaped = shape_run(
        &fonts,
        "PDF Parity",
        &fallback,
        false,
        script_runs[0].script,
        &ShapingOptions {
            font_size_pt: 14.0,
            ..ShapingOptions::default()
        },
    )
    .expect("shape bundled font");
    assert!(!shaped.glyphs.is_empty());

    let mut commands = Vec::new();
    let font_key = shaped.font_spans[0].font_key.0;
    let mut pen_x = 0.0_f64;
    let glyphs: Vec<PositionedGlyph> = shaped
        .glyphs
        .iter()
        .map(|g| {
            let pos = PositionedGlyph {
                glyph_id: g.glyph_id,
                x: 72.0 + (pen_x + g.x_offset_pt) as f32,
                y: 100.0 - g.y_offset_pt as f32,
            };
            pen_x += g.x_advance_pt;
            pos
        })
        .collect();
    commands.push(DisplayCommand::DrawGlyphRun {
        font_key,
        size_pt: 14.0,
        color: Rgba8::rgb(0, 0, 0),
        glyphs: glyphs.clone(),
    });
    commands.push(DisplayCommand::DrawGlyphRunStyled {
        font_key,
        size_pt: 14.0,
        color: Rgba8::rgb(20, 40, 80),
        synthesis_flags: SYNTHESIS_FAUX_ITALIC,
        glyphs,
    });

    let mut border_path = kurbo::BezPath::new();
    border_path.move_to((72.0, 120.0));
    border_path.line_to((300.0, 120.0));
    commands.push(DisplayCommand::StrokePathStyled {
        path: border_path,
        color: Rgba8::rgb(0x33, 0x66, 0x99),
        width_pt: 2.0,
        dash: StrokeDash::Dashed,
    });

    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([220, 60, 20, 255]));
    let mut png_bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .expect("png");
    let decoded = Arc::new(decode_raster_image(&png_bytes).expect("decode png"));
    commands.push(DisplayCommand::PushTransform(kurbo::Affine::translate((
        72.0, 150.0,
    ))));
    commands.push(DisplayCommand::PushOpacity(0.85));
    commands.push(DisplayCommand::DrawImage {
        rect: kurbo::Rect::new(0.0, 0.0, 48.0, 48.0),
        image: decoded,
        opacity: 1.0,
    });
    commands.push(DisplayCommand::PopOpacity);
    commands.push(DisplayCommand::PopTransform);

    let mut page = PageDisplayList::new(0, 612.0, 792.0).expect("page display list");
    for cmd in commands {
        page.push(cmd);
    }
    let pdf_bytes = render_display_lists_to_pdf_with_fonts(&[page], &fonts).expect("render pdf");

    assert!(pdf_bytes.starts_with(b"%PDF-"));
    let pdf_str = String::from_utf8_lossy(&pdf_bytes);
    assert!(pdf_str.contains("%%EOF"));

    let bare_page = PageDisplayList::new(0, 612.0, 792.0).expect("bare page display list");
    let bare_pdf = render_display_lists_to_pdf_with_fonts(&[bare_page], &fonts).expect("bare pdf");
    assert!(
        pdf_bytes.len() > bare_pdf.len() + 200,
        "PDF with glyphs, dashed borders, and raster image must be substantially larger than blank page ({} vs {})",
        pdf_bytes.len(),
        bare_pdf.len()
    );
    assert!(
        pdf_str.contains("/XObject") || pdf_str.contains("/Subtype /Image"),
        "PDF must embed raster image XObject"
    );
}

#[test]
fn pdf_handles_all_dash_styles_transformed_multicolor_image_stroke_limits_and_determinism() {
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let mut commands = Vec::new();
    for (idx, dash) in [StrokeDash::Dotted, StrokeDash::DashDot, StrokeDash::Double]
        .into_iter()
        .enumerate()
    {
        let y = 80.0 + (idx as f64) * 16.0;
        let mut p = kurbo::BezPath::new();
        p.move_to((72.0, y));
        p.line_to((260.0, y));
        commands.push(DisplayCommand::StrokePathStyled {
            path: p,
            color: Rgba8::rgb(10, 40, 120),
            width_pt: 2.5,
            dash,
        });
    }

    // Excessive stroke width (> 10_000.0pt MAX_STROKE_WIDTH_PT) must be skipped cleanly.
    let mut oversized = kurbo::BezPath::new();
    oversized.move_to((72.0, 200.0));
    oversized.line_to((200.0, 200.0));
    commands.push(DisplayCommand::StrokePathStyled {
        path: oversized,
        color: Rgba8::rgb(255, 0, 0),
        width_pt: 20_000.0,
        dash: StrokeDash::Solid,
    });

    // Multi-color 2x2 RGBA PNG under PushTransform.
    let mut img = image::RgbaImage::new(2, 2);
    img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
    img.put_pixel(1, 0, image::Rgba([0, 255, 0, 255]));
    img.put_pixel(0, 1, image::Rgba([0, 0, 255, 255]));
    img.put_pixel(1, 1, image::Rgba([255, 255, 0, 255]));
    let mut png_bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .expect("png");
    let decoded = Arc::new(decode_raster_image(&png_bytes).expect("decode"));
    commands.push(DisplayCommand::PushTransform(kurbo::Affine::rotate(0.1)));
    commands.push(DisplayCommand::DrawImage {
        rect: kurbo::Rect::new(100.0, 220.0, 140.0, 260.0),
        image: decoded,
        opacity: 0.9,
    });
    commands.push(DisplayCommand::PopTransform);

    let mut page = PageDisplayList::new(0, 612.0, 792.0).expect("page");
    for cmd in commands {
        page.push(cmd);
    }
    let pages = [page];
    let pdf_a = render_display_lists_to_pdf_with_fonts(&pages, &fonts).expect("pdf a");
    let pdf_b = render_display_lists_to_pdf_with_fonts(&pages, &fonts).expect("pdf b");
    assert_eq!(
        pdf_a, pdf_b,
        "PDF output must be byte-for-byte deterministic"
    );
    let pdf_str = String::from_utf8_lossy(&pdf_a);
    assert!(pdf_str.contains("/XObject") || pdf_str.contains("/Subtype /Image"));

    // Verify stroke width > MAX_STROKE_WIDTH_PT produces identical PDF to a blank page.
    let mut only_oversized = PageDisplayList::new(0, 612.0, 792.0).expect("page");
    let mut p = kurbo::BezPath::new();
    p.move_to((72.0, 200.0));
    p.line_to((200.0, 200.0));
    only_oversized.push(DisplayCommand::StrokePath {
        path: p,
        color: Rgba8::rgb(255, 0, 0),
        width_pt: 20_000.0,
    });
    let blank = PageDisplayList::new(0, 612.0, 792.0).expect("blank");
    assert_eq!(
        render_display_lists_to_pdf_with_fonts(&[only_oversized], &fonts).expect("oversized"),
        render_display_lists_to_pdf_with_fonts(&[blank], &fonts).expect("blank")
    );
}

#[test]
fn print_pdf_isolates_black_text_only_and_comments_none_from_annotations() {
    use rocx_contracts::{PrintColorMode, PrintCommentsMode};
    use rocx_print::{
        PrintableCommentItem, apply_print_color_mode, build_print_pdf,
        build_print_pdf_with_comments,
    };

    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let mut page = PageDisplayList::new(0, 612.0, 792.0).expect("page");
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(40.0, 40.0, 300.0, 120.0),
        color: Rgba8::rgb(220, 235, 250),
    });
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(72.0, 90.0, 76.0, 94.0),
        color: Rgba8::rgb(25, 25, 25),
    });

    let bto = apply_print_color_mode(&[page.clone()], PrintColorMode::BlackTextOnly);
    assert_eq!(bto[0].commands.len(), 1);
    assert!(matches!(
        bto[0].commands[0],
        DisplayCommand::FillRect {
            color: Rgba8 {
                r: 0,
                g: 0,
                b: 0,
                a: 255
            },
            ..
        }
    ));

    let config = rocx_print::PrintPipelineConfig {
        comments_mode: PrintCommentsMode::None,
        ..rocx_print::PrintPipelineConfig::default()
    };
    let comments = vec![PrintableCommentItem {
        index: 1,
        page_index: 0,
        anchor_y_pt: 72.0,
        author: "Reviewer".to_owned(),
        timestamp: "2026-11-27T00:00:00Z".to_owned(),
        text: "Hidden margin note".to_owned(),
        resolved: false,
    }];
    let plain_pdf = build_print_pdf(&[page.clone()], &fonts, &config).expect("plain print pdf");
    let no_comments_pdf = build_print_pdf_with_comments(&[page], &comments, &fonts, &config)
        .expect("comments none pdf");
    assert_eq!(
        plain_pdf, no_comments_pdf,
        "PrintCommentsMode::None must isolate print PDF from comment annotations"
    );
}
