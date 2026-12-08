#![forbid(unsafe_code)]

use std::io::Cursor;
use std::sync::Arc;

use rocx_fonts::{
    DiscoveryMode, FontFallbackSpec, FontRegistry, ShapingOptions, segment_paragraph_runs,
    shape_run,
};
use rocx_paint_ir::images::{decode_raster_image, translate_svg_to_commands};
use rocx_paint_ir::{
    DisplayCommand, PageDisplayList, PositionedGlyph, Rgba8, SYNTHESIS_FAUX_BOLD, StrokeDash,
};
use rocx_render::{FontRegistryGlyphProvider, TileRequest, rasterize_page_tile};

#[test]
fn renders_real_shaped_glyphs_transformed_svg_and_png_to_non_empty_pixels() {
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let fallback = FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Calibri"),
        ..FontFallbackSpec::default()
    };
    let script_runs = segment_paragraph_runs("Hello", false, &fallback);
    let shaped = shape_run(
        &fonts,
        "Hello",
        &fallback,
        false,
        script_runs[0].script,
        &ShapingOptions {
            font_size_pt: 18.0,
            ..ShapingOptions::default()
        },
    )
    .expect("shape bundled font");
    assert!(!shaped.glyphs.is_empty());

    let mut commands = vec![DisplayCommand::FillRect {
        rect: kurbo::Rect::new(0.0, 0.0, 300.0, 300.0),
        color: Rgba8::WHITE,
    }];

    // Styled glyph run with faux bold.
    let font_key = shaped.font_spans[0].font_key.0;
    let mut pen_x = 0.0_f64;
    let glyphs = shaped
        .glyphs
        .iter()
        .map(|g| {
            let pos = PositionedGlyph {
                glyph_id: g.glyph_id,
                x: 20.0 + (pen_x + g.x_offset_pt) as f32,
                y: 40.0 - g.y_offset_pt as f32,
            };
            pen_x += g.x_advance_pt;
            pos
        })
        .collect();
    commands.push(DisplayCommand::DrawGlyphRunStyled {
        font_key,
        size_pt: 18.0,
        color: Rgba8::rgb(10, 20, 30),
        synthesis_flags: SYNTHESIS_FAUX_BOLD,
        glyphs,
    });

    // Transformed SVG placed at y=80..140.
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40" viewBox="0 0 40 40">
        <rect x="4" y="4" width="32" height="32" fill="#1E64C8" stroke="#000000" stroke-width="2" stroke-dasharray="4 2"/>
    </svg>"##;
    let svg_cmds = translate_svg_to_commands(
        svg,
        kurbo::Rect::new(20.0, 80.0, 100.0, 140.0),
        15.0,
        false,
        false,
    )
    .expect("svg translate");
    commands.extend(svg_cmds);

    // Decoded PNG placed at y=160..220.
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 40, 40, 255]));
    let mut png_bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .expect("png");
    let decoded = Arc::new(decode_raster_image(&png_bytes).expect("decode png"));
    commands.push(DisplayCommand::PushOpacity(0.9));
    commands.push(DisplayCommand::DrawImage {
        rect: kurbo::Rect::new(20.0, 160.0, 80.0, 220.0),
        image: decoded,
        opacity: 1.0,
    });
    commands.push(DisplayCommand::PopOpacity);

    // Styled dashed line.
    let mut dash_path = kurbo::BezPath::new();
    dash_path.move_to((20.0, 240.0));
    dash_path.line_to((200.0, 240.0));
    commands.push(DisplayCommand::StrokePathStyled {
        path: dash_path,
        color: Rgba8::rgb(0, 128, 0),
        width_pt: 2.0,
        dash: StrokeDash::Dashed,
    });

    let mut page = PageDisplayList::new(0, 300.0, 300.0).expect("page display list");
    for cmd in commands {
        page.push(cmd);
    }
    let provider = FontRegistryGlyphProvider(&fonts);
    let tile = rasterize_page_tile(
        &page,
        &TileRequest {
            origin_px: (0, 0),
            width_px: 300,
            height_px: 300,
            scale_factor: 1.0,
        },
        &provider,
    )
    .expect("rasterize tile");

    let count_non_white = |y0: u32, y1: u32| -> usize {
        (y0..y1)
            .flat_map(|y| (0..300_u32).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let idx = ((y * 300 + x) * 4) as usize;
                tile.pixels[idx] != 255
                    || tile.pixels[idx + 1] != 255
                    || tile.pixels[idx + 2] != 255
            })
            .count()
    };

    assert!(count_non_white(15, 60) > 0, "glyph band must draw pixels");
    assert!(count_non_white(75, 150) > 0, "SVG band must draw pixels");
    assert!(count_non_white(155, 225) > 0, "PNG band must draw pixels");
    assert!(
        count_non_white(235, 245) > 0,
        "dashed border band must draw pixels"
    );
}

#[test]
fn renders_double_dotted_dashdot_transformed_multicolor_image_and_mismatched_pops() {
    let mut commands = vec![DisplayCommand::FillRect {
        rect: kurbo::Rect::new(0.0, 0.0, 120.0, 120.0),
        color: Rgba8::WHITE,
    }];

    for (idx, dash) in [StrokeDash::Dotted, StrokeDash::DashDot, StrokeDash::Double]
        .into_iter()
        .enumerate()
    {
        let y = 12.0 + (idx as f64) * 10.0;
        let mut p = kurbo::BezPath::new();
        p.move_to((10.0, y));
        p.line_to((100.0, y));
        commands.push(DisplayCommand::StrokePathStyled {
            path: p,
            color: Rgba8::rgb(20, 40, 200),
            width_pt: 3.0,
            dash,
        });
    }

    // 2x2 multi-color RGBA PNG: top-left Red, top-right Green, bottom-left Blue, bottom-right Yellow.
    let mut img = image::RgbaImage::new(2, 2);
    img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
    img.put_pixel(1, 0, image::Rgba([0, 255, 0, 255]));
    img.put_pixel(0, 1, image::Rgba([0, 0, 255, 255]));
    img.put_pixel(1, 1, image::Rgba([255, 255, 0, 255]));
    let mut png_bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .expect("encode 2x2");
    let decoded = Arc::new(decode_raster_image(&png_bytes).expect("decode 2x2"));

    // Translate local image rect (0,0..20,20) into (20,50..40,70), plus mismatched pop guards.
    commands.push(DisplayCommand::PopTransform);
    commands.push(DisplayCommand::PushTransform(kurbo::Affine::translate((
        20.0, 50.0,
    ))));
    commands.push(DisplayCommand::PopClip); // mismatched against top Transform: must not pop Transform!
    commands.push(DisplayCommand::DrawImage {
        rect: kurbo::Rect::new(0.0, 0.0, 20.0, 20.0),
        image: decoded,
        opacity: 1.0,
    });
    // Leave transform unclosed to exercise Drop/pop_all_state unwinding cleanly.

    let mut page = PageDisplayList::new(0, 120.0, 120.0).expect("page");
    for cmd in commands {
        page.push(cmd);
    }

    // Render with scale_factor = 2.0 and non-zero origin_px = (20, 20):
    // Page (20..40, 50..70) maps to scaled pixels x in 40..80, y in 100..140 ->
    // relative to origin_px=(20,20): tile x in 20..60, y in 80..120.
    let tile = rasterize_page_tile(
        &page,
        &TileRequest {
            origin_px: (20, 20),
            width_px: 120,
            height_px: 140,
            scale_factor: 2.0,
        },
        &rocx_render::NoopGlyphProvider,
    )
    .expect("tile");

    let px = |x: u32, y: u32| -> [u8; 4] {
        let i = ((y * 120 + x) * 4) as usize;
        [
            tile.pixels[i],
            tile.pixels[i + 1],
            tile.pixels[i + 2],
            tile.pixels[i + 3],
        ]
    };

    // Quadrant centers inside tile x=20..60, y=80..120:
    let tl = px(25, 85);
    let tr = px(55, 85);
    let bl = px(25, 115);
    let br = px(55, 115);
    assert!(
        tl[0] > 180 && tl[1] < 80 && tl[2] < 80,
        "top-left must be red, got {tl:?}"
    );
    assert!(
        tr[1] > 180 && tr[0] < 80 && tr[2] < 80,
        "top-right must be green, got {tr:?}"
    );
    assert!(
        bl[2] > 180 && bl[0] < 80 && bl[1] < 80,
        "bottom-left must be blue, got {bl:?}"
    );
    assert!(
        br[0] > 180 && br[1] > 180 && br[2] < 80,
        "bottom-right must be yellow, got {br:?}"
    );
}
