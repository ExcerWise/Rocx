use std::sync::Arc;

use rocx_contracts::EngineError;
use rocx_paint_ir::kurbo::Shape as _;
use rocx_paint_ir::{
    DisplayCommand, MAX_IMAGE_DIMENSION_PX, PageDisplayList, PositionedGlyph, RasterImageData,
    Rgba8, kurbo,
};

use super::{
    GlyphOutlineProvider, MAX_COORD_PT, MAX_STROKE_WIDTH_PT, MAX_TILE_PIXELS, NoopGlyphProvider,
    RenderError, RgbaTile, TileRequest, build_squiggle_path, compute_tile_bounds_pt,
    rasterize_page_tile,
};

fn build_var_sfnt_for_render_test() -> Vec<u8> {
    let p16 = |b: &mut Vec<u8>, v: i16| b.extend_from_slice(&v.to_be_bytes());
    let u16b = |b: &mut Vec<u8>, v: u16| b.extend_from_slice(&v.to_be_bytes());
    let u32b = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_be_bytes());

    let mut head = Vec::new();
    u32b(&mut head, 0x0001_0000);
    u32b(&mut head, 0x0001_0000);
    u32b(&mut head, 0);
    u32b(&mut head, 0x5F0F_3CF5);
    u16b(&mut head, 0x000B);
    u16b(&mut head, 1000);
    head.resize(44, 0);
    p16(&mut head, 700);
    p16(&mut head, 700);
    head.resize(54, 0);

    let mut hhea = Vec::new();
    u32b(&mut hhea, 0x0001_0000);
    p16(&mut hhea, 800);
    p16(&mut hhea, -200);
    hhea.resize(34, 0);
    u16b(&mut hhea, 2);

    let mut hmtx = Vec::new();
    u16b(&mut hmtx, 500);
    p16(&mut hmtx, 0);
    u16b(&mut hmtx, 600);
    p16(&mut hmtx, 100);

    let mut maxp = Vec::new();
    u32b(&mut maxp, 0x0001_0000);
    u16b(&mut maxp, 2);
    u16b(&mut maxp, 4);
    u16b(&mut maxp, 1);
    maxp.resize(32, 0);

    let mut fvar = Vec::new();
    u32b(&mut fvar, 0x0001_0000);
    u16b(&mut fvar, 16);
    u16b(&mut fvar, 2);
    u16b(&mut fvar, 1);
    u16b(&mut fvar, 20);
    u16b(&mut fvar, 0);
    u16b(&mut fvar, 4);
    fvar.extend_from_slice(b"wght");
    u32b(&mut fvar, 100 << 16);
    u32b(&mut fvar, 400 << 16);
    u32b(&mut fvar, 900 << 16);
    u16b(&mut fvar, 0);
    u16b(&mut fvar, 256);

    let mut glyf = Vec::new();
    p16(&mut glyf, 1);
    p16(&mut glyf, 100);
    p16(&mut glyf, 0);
    p16(&mut glyf, 500);
    p16(&mut glyf, 700);
    u16b(&mut glyf, 3);
    u16b(&mut glyf, 0);
    glyf.extend_from_slice(&[0x01; 4]);
    for dx in [100i16, 0, 400, 0] {
        p16(&mut glyf, dx);
    }
    for dy in [0i16, 700, 0, -700] {
        p16(&mut glyf, dy);
    }

    let mut loca = Vec::new();
    u16b(&mut loca, 0);
    u16b(&mut loca, 0);
    u16b(&mut loca, (glyf.len() / 2) as u16);

    let mut ser = vec![0x00, 0x47];
    for dx in [0i16, 0, 200, 200, 0, 200, 0, 0] {
        p16(&mut ser, dx);
    }
    ser.push(0x87);
    let mut g1 = Vec::new();
    u16b(&mut g1, 1);
    u16b(&mut g1, 10);
    u16b(&mut g1, ser.len() as u16);
    u16b(&mut g1, 0xA000);
    u16b(&mut g1, 0x4000);
    g1.extend_from_slice(&ser);
    if g1.len() % 2 != 0 {
        g1.push(0);
    }
    let mut gvar = Vec::new();
    u32b(&mut gvar, 0x0001_0000);
    u16b(&mut gvar, 1);
    u16b(&mut gvar, 0);
    u32b(&mut gvar, 0);
    u16b(&mut gvar, 2);
    u16b(&mut gvar, 0);
    u32b(&mut gvar, 26);
    u16b(&mut gvar, 0);
    u16b(&mut gvar, 0);
    u16b(&mut gvar, (g1.len() / 2) as u16);
    gvar.extend_from_slice(&g1);

    let mut cmap = Vec::new();
    u16b(&mut cmap, 0);
    u16b(&mut cmap, 1);
    u16b(&mut cmap, 3);
    u16b(&mut cmap, 1);
    u32b(&mut cmap, 12);
    u16b(&mut cmap, 4);
    u16b(&mut cmap, 32);
    u16b(&mut cmap, 0);
    u16b(&mut cmap, 4);
    u16b(&mut cmap, 4);
    u16b(&mut cmap, 1);
    u16b(&mut cmap, 0);
    u16b(&mut cmap, 0x41);
    u16b(&mut cmap, 0xFFFF);
    u16b(&mut cmap, 0);
    u16b(&mut cmap, 0x41);
    u16b(&mut cmap, 0xFFFF);
    p16(&mut cmap, -64);
    u16b(&mut cmap, 1);
    u32b(&mut cmap, 0);

    let mut name = Vec::new();
    let fam: Vec<u16> = "VarRenderTest".encode_utf16().collect();
    u16b(&mut name, 0);
    u16b(&mut name, 1);
    u16b(&mut name, 18);
    u16b(&mut name, 3);
    u16b(&mut name, 1);
    u16b(&mut name, 0x0409);
    u16b(&mut name, 1);
    u16b(&mut name, (fam.len() * 2) as u16);
    u16b(&mut name, 0);
    for u in fam {
        u16b(&mut name, u);
    }

    let mut os2 = Vec::new();
    u16b(&mut os2, 4);
    os2.resize(96, 0);
    let mut post = Vec::new();
    u32b(&mut post, 0x0003_0000);
    post.resize(32, 0);

    let tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"OS/2", os2),
        (b"cmap", cmap),
        (b"fvar", fvar),
        (b"glyf", glyf),
        (b"gvar", gvar),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", loca),
        (b"maxp", maxp),
        (b"name", name),
        (b"post", post),
    ];
    let mut out = Vec::new();
    u32b(&mut out, 0x0001_0000);
    u16b(&mut out, tables.len() as u16);
    u16b(&mut out, 128);
    u16b(&mut out, 3);
    u16b(&mut out, 64);
    let mut off = 12 + tables.len() * 16;
    let mut payload = Vec::new();
    for (tag, mut data) in tables {
        let len = data.len() as u32;
        while data.len() % 4 != 0 {
            data.push(0);
        }
        out.extend_from_slice(tag);
        u32b(&mut out, 0);
        u32b(&mut out, off as u32);
        u32b(&mut out, len);
        off += data.len();
        payload.extend_from_slice(&data);
    }
    out.extend_from_slice(&payload);
    out
}

mod layer_blend_mode;
mod rasterizes_display_list;
mod synthetic_image_exceeding;

#[test]
fn nan_miter_limit_stroke_and_transformed_squiggle_and_off_tile_image_behave_correctly() {
    use rocx_paint_ir::{
        BrushStrokePath, BrushStrokeStyle, PaintBrush, StrokeCap, StrokeDash, StrokeJoin,
    };

    // 1. StrokePathBrush with NaN miter_limit must fall back to default 4.0 and NOT be culled.
    let mut path = kurbo::BezPath::new();
    path.move_to((5.0, 20.0));
    path.line_to((35.0, 20.0));
    let page_stroke = PageDisplayList {
        page_index: 0,
        width_pt: 40.0,
        height_pt: 40.0,
        commands: vec![DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
            path,
            style: BrushStrokeStyle {
                brush: PaintBrush::Solid(Rgba8::rgb(220, 0, 0)),
                width_pt: 4.0,
                cap: StrokeCap::Butt,
                join: StrokeJoin::Miter,
                miter_limit: f32::NAN,
                dash: StrokeDash::Solid,
                custom_dash: None,
            },
        }))],
        paper_tray_id: None,
    };
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 40,
        height_px: 40,
    };
    let tile = rasterize_page_tile(&page_stroke, &req, &NoopGlyphProvider).expect("stroke renders");
    let has_red = tile
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[0] > 180 && px[1] < 40 && px[2] < 40);
    assert!(has_red, "NaN miter_limit stroke must not be culled");

    // 2. SpellSquiggle positioned outside tile in local coords, translated into tile via PushTransform.
    let page_squiggle = PageDisplayList {
        page_index: 0,
        width_pt: 40.0,
        height_pt: 40.0,
        commands: vec![
            DisplayCommand::PushTransform(kurbo::Affine::translate((-200.0, -200.0))),
            DisplayCommand::SpellSquiggle {
                start_x: 205.0,
                end_x: 235.0,
                baseline_y: 220.0,
                color: Rgba8::rgb(200, 0, 0),
            },
            DisplayCommand::PopTransform,
        ],
        paper_tray_id: None,
    };
    let sq_tile =
        rasterize_page_tile(&page_squiggle, &req, &NoopGlyphProvider).expect("squiggle renders");
    let sq_red = sq_tile
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[0] > 120 && px[1] < 180 && px[2] < 180);
    assert!(
        sq_red,
        "transformed SpellSquiggle must not be falsely culled"
    );

    // 3. Off-tile invalid image still returns validation error; off-tile valid image renders cleanly white.
    let valid_img = Arc::new(RasterImageData {
        id: 42,
        width_px: 2,
        height_px: 2,
        rgba8: Arc::from([0, 0, 255, 255].repeat(4)),
    });
    let off_tile_page = PageDisplayList {
        page_index: 0,
        width_pt: 400.0,
        height_pt: 400.0,
        commands: vec![DisplayCommand::DrawImage {
            rect: kurbo::Rect::new(200.0, 200.0, 250.0, 250.0),
            image: valid_img,
            opacity: 1.0,
        }],
        paper_tray_id: None,
    };
    let off_tile = rasterize_page_tile(&off_tile_page, &req, &NoopGlyphProvider).expect("off-tile");
    assert!(
        off_tile
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|px| *px == [255, 255, 255, 255])
    );

    let bad_img = Arc::new(RasterImageData {
        id: 43,
        width_px: 2,
        height_px: 2,
        rgba8: Arc::from(vec![0u8; 3]),
    });
    let off_tile_bad = PageDisplayList {
        page_index: 0,
        width_pt: 400.0,
        height_pt: 400.0,
        commands: vec![DisplayCommand::DrawImage {
            rect: kurbo::Rect::new(200.0, 200.0, 250.0, 250.0),
            image: bad_img,
            opacity: 1.0,
        }],
        paper_tray_id: None,
    };
    assert!(matches!(
        rasterize_page_tile(&off_tile_bad, &req, &NoopGlyphProvider),
        Err(RenderError::InvalidDimensions(_))
    ));

    // 4. Transformed DrawImage positioned outside tile in local coords, translated into tile via PushTransform.
    let blue_img = Arc::new(RasterImageData {
        id: 44,
        width_px: 2,
        height_px: 2,
        rgba8: Arc::from([0, 0, 255, 255].repeat(4)),
    });
    let xform_img_page = PageDisplayList {
        page_index: 0,
        width_pt: 400.0,
        height_pt: 400.0,
        commands: vec![
            DisplayCommand::PushTransform(kurbo::Affine::translate((-200.0, -200.0))),
            DisplayCommand::DrawImage {
                rect: kurbo::Rect::new(205.0, 205.0, 235.0, 235.0),
                image: blue_img,
                opacity: 1.0,
            },
            DisplayCommand::PopTransform,
        ],
        paper_tray_id: None,
    };
    let xform_tile =
        rasterize_page_tile(&xform_img_page, &req, &NoopGlyphProvider).expect("xform img");
    let has_blue = xform_tile
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[2] > 200 && px[0] < 40 && px[1] < 40);
    assert!(has_blue, "transformed DrawImage must not be falsely culled");

    // 5. Double-stroked glyph run renders visible pixels using hoisted stroke setup.
    struct BoxGlyphProvider;
    impl GlyphOutlineProvider for BoxGlyphProvider {
        fn glyph_outline(&self, _: u64, _: u32, _: f32) -> Option<kurbo::BezPath> {
            let mut p = kurbo::BezPath::new();
            p.move_to((0.0, 0.0));
            p.line_to((18.0, 0.0));
            p.line_to((18.0, 18.0));
            p.line_to((0.0, 18.0));
            p.close_path();
            Some(p)
        }
    }
    let dbl_glyph_page = PageDisplayList {
        page_index: 0,
        width_pt: 40.0,
        height_pt: 40.0,
        commands: vec![DisplayCommand::StrokeGlyphRun(Box::new(
            rocx_paint_ir::StrokedGlyphRun {
                font_key: 1,
                size_pt: 18.0,
                synthesis_flags: 0,
                variations: Vec::new(),
                glyphs: vec![PositionedGlyph {
                    glyph_id: 1,
                    x: 10.0,
                    y: 10.0,
                }],
                stroke: BrushStrokeStyle {
                    brush: PaintBrush::Solid(Rgba8::rgb(0, 180, 0)),
                    width_pt: 3.0,
                    cap: StrokeCap::Butt,
                    join: StrokeJoin::Miter,
                    miter_limit: 4.0,
                    dash: StrokeDash::Double,
                    custom_dash: None,
                },
            },
        ))],
        paper_tray_id: None,
    };
    let dbl_tile =
        rasterize_page_tile(&dbl_glyph_page, &req, &BoxGlyphProvider).expect("double glyph");
    let has_green = dbl_tile
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[1] > 140 && px[0] < 60 && px[2] < 60);
    assert!(has_green, "double-stroked glyph run must render visibly");
}
