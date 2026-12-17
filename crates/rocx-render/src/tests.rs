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

#[test]
fn rasterizes_display_list_deterministically_with_non_white_ink() {
    let mut page = PageDisplayList::new(0, 200.0, 200.0).unwrap();
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(20.0, 20.0, 120.0, 80.0),
        color: Rgba8::rgb(30, 64, 175),
    });
    page.push(DisplayCommand::SpellSquiggle {
        start_x: 20.0,
        end_x: 120.0,
        baseline_y: 100.0,
        color: Rgba8::rgb(220, 38, 38),
    });
    let req = TileRequest {
        scale_factor: 2.0,
        origin_px: (0, 0),
        width_px: 400,
        height_px: 400,
    };
    let t1 = rasterize_page_tile(&page, &req, &NoopGlyphProvider).expect("rasterize 1");
    let t2 = rasterize_page_tile(&page, &req, &NoopGlyphProvider).expect("rasterize 2");
    assert_eq!(t1.pixels.len(), 400 * 400 * 4);
    assert_eq!(t1.pixel_hash(), t2.pixel_hash());
    assert!(
        t1.pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] < 80 && px[2] > 140)
    );
    assert!(
        t1.pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] > 160 && px[1] < 80 && px[2] < 80)
    );
}

#[test]
fn rejects_hostile_scale_and_oversized_tiles() {
    let page = PageDisplayList::new(0, 200.0, 200.0).unwrap();
    for bad_scale in [
        0.0,
        -1.0,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        8.0001,
        100.0,
    ] {
        let req = TileRequest {
            scale_factor: bad_scale,
            origin_px: (0, 0),
            width_px: 64,
            height_px: 64,
        };
        assert!(matches!(
            rasterize_page_tile(&page, &req, &NoopGlyphProvider),
            Err(RenderError::InvalidDimensions(_))
        ));
    }
    for (w, h) in [(0, 64), (64, 0), (70_000, 1), (1, 70_000)] {
        let req = TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: w,
            height_px: h,
        };
        assert!(matches!(
            rasterize_page_tile(&page, &req, &NoopGlyphProvider),
            Err(RenderError::InvalidDimensions(_))
        ));
    }
    for (w, h) in [(10_000, 10_000), (4097, 4096), (u32::MAX, u32::MAX)] {
        let huge = TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: w,
            height_px: h,
        };
        assert!(matches!(
            rasterize_page_tile(&page, &huge, &NoopGlyphProvider),
            Err(RenderError::TileBudgetExceeded {
                max_pixels: MAX_TILE_PIXELS,
                ..
            })
        ));
    }
}

#[test]
fn accepts_max_scale_factor_and_rejects_mutated_invalid_page_dimensions() {
    let mut page = PageDisplayList::new(0, 10.0, 10.0).unwrap();
    let at_limit = TileRequest {
        scale_factor: 8.0,
        origin_px: (0, 0),
        width_px: 80,
        height_px: 80,
    };
    assert!(rasterize_page_tile(&page, &at_limit, &NoopGlyphProvider).is_ok());

    page.width_pt = f64::NAN;
    assert!(matches!(
        rasterize_page_tile(&page, &at_limit, &NoopGlyphProvider),
        Err(RenderError::InvalidDimensions(_))
    ));

    page.width_pt = 0.0;
    assert!(matches!(
        rasterize_page_tile(&page, &at_limit, &NoopGlyphProvider),
        Err(RenderError::InvalidDimensions(_))
    ));
}

#[test]
fn converts_render_errors_into_engine_errors() {
    let dim_err: EngineError = RenderError::InvalidDimensions("bad".to_owned()).into();
    assert!(matches!(dim_err, EngineError::InvalidDimension(_)));

    let budget_err: EngineError = RenderError::TileBudgetExceeded {
        width_px: 5000,
        height_px: 5000,
        max_pixels: MAX_TILE_PIXELS,
    }
    .into();
    assert!(matches!(budget_err, EngineError::ResourceLimitExceeded(_)));
}

#[test]
fn handles_push_and_pop_clip_safely_including_mismatches() {
    let mut page = PageDisplayList::new(0, 100.0, 100.0).unwrap();
    // Strayed PopClip before any PushClip must not panic.
    page.push(DisplayCommand::PopClip);
    // Clipped fill: only (10..30, 10..30) should be blue; (40..80, 10..30) must stay white.
    page.push(DisplayCommand::PushClip(kurbo::Rect::new(
        10.0, 10.0, 30.0, 30.0,
    )));
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(10.0, 10.0, 80.0, 30.0),
        color: Rgba8::rgb(0, 0, 220),
    });
    page.push(DisplayCommand::PopClip);

    // Nested clip with invalid inner clip rect followed by matching PopClip must preserve outer clip.
    page.push(DisplayCommand::PushClip(kurbo::Rect::new(
        10.0, 50.0, 30.0, 70.0,
    )));
    page.push(DisplayCommand::PushClip(kurbo::Rect::new(
        f64::NAN,
        0.0,
        10.0,
        10.0,
    )));
    page.push(DisplayCommand::PopClip);

    // Unclosed PushClip at end of page must cleanly pop without panic and clip subsequent draws.
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(10.0, 50.0, 80.0, 70.0),
        color: Rgba8::rgb(0, 180, 0),
    });

    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 100,
        height_px: 100,
    };
    let tile = rasterize_page_tile(&page, &req, &NoopGlyphProvider).expect("clip tile");

    let pixel = |x: usize, y: usize| -> [u8; 4] {
        let i = (y * 100 + x) * 4;
        [
            tile.pixels[i],
            tile.pixels[i + 1],
            tile.pixels[i + 2],
            tile.pixels[i + 3],
        ]
    };

    // Inside first clip -> blue
    assert_eq!(pixel(20, 20), [0, 0, 220, 255]);
    // Outside first clip -> white page background
    assert_eq!(pixel(50, 20), [255, 255, 255, 255]);
    // Inside unclosed second clip -> green
    assert_eq!(pixel(20, 60), [0, 180, 0, 255]);
    // Outside unclosed second clip -> white page background
    assert_eq!(pixel(50, 60), [255, 255, 255, 255]);
}

#[test]
fn rasterizes_stroke_rect_fill_path_and_stroke_path() {
    let mut page = PageDisplayList::new(0, 120.0, 120.0).unwrap();

    page.push(DisplayCommand::StrokeRect {
        rect: kurbo::Rect::new(10.0, 10.0, 50.0, 50.0),
        color: Rgba8::rgb(20, 140, 40),
        width_pt: 4.0,
    });

    let mut tri = kurbo::BezPath::new();
    tri.move_to((70.0, 10.0));
    tri.line_to((110.0, 10.0));
    tri.line_to((90.0, 50.0));
    tri.close_path();
    page.push(DisplayCommand::FillPath {
        path: tri,
        color: Rgba8::rgb(200, 40, 160),
    });

    let mut line = kurbo::BezPath::new();
    line.move_to((10.0, 85.0));
    line.line_to((110.0, 85.0));
    page.push(DisplayCommand::StrokePath {
        path: line,
        color: Rgba8::rgb(240, 120, 0),
        width_pt: 4.0,
    });

    // Degenerate zero / negative / NaN stroke widths and non-finite geometry are safely skipped.
    page.push(DisplayCommand::StrokeRect {
        rect: kurbo::Rect::new(0.0, 0.0, 120.0, 120.0),
        color: Rgba8::rgb(0, 0, 0),
        width_pt: 0.0,
    });
    page.push(DisplayCommand::StrokePath {
        path: kurbo::BezPath::new(),
        color: Rgba8::rgb(0, 0, 0),
        width_pt: f64::NAN,
    });
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(f64::NAN, 0.0, 10.0, 10.0),
        color: Rgba8::rgb(0, 0, 0),
    });

    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 120,
        height_px: 120,
    };
    let tile = rasterize_page_tile(&page, &req, &NoopGlyphProvider).expect("stroke/path tile");

    // Green rect stroke
    assert!(
        tile.pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[1] > 120 && px[0] < 40 && px[2] < 60)
    );
    // Magenta filled triangle
    assert!(
        tile.pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] > 160 && px[2] > 120 && px[1] < 80)
    );
    // Orange stroked line
    assert!(
        tile.pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] > 200 && px[1] > 80 && px[2] < 40)
    );
    // Center of stroked rect remains white
    let center = (30 * 120 + 30) * 4;
    assert_eq!(&tile.pixels[center..center + 4], &[255, 255, 255, 255]);
}

#[test]
fn rasterizes_glyph_run_using_custom_glyph_outline_provider() {
    struct SquareGlyphProvider;

    impl GlyphOutlineProvider for SquareGlyphProvider {
        fn glyph_outline(
            &self,
            font_key: u64,
            glyph_id: u32,
            size_pt: f32,
        ) -> Option<kurbo::BezPath> {
            if font_key == 42 && glyph_id == 7 {
                let s = f64::from(size_pt);
                let mut p = kurbo::BezPath::new();
                p.move_to((0.0, -s));
                p.line_to((s, -s));
                p.line_to((s, 0.0));
                p.line_to((0.0, 0.0));
                p.close_path();
                Some(p)
            } else {
                None
            }
        }
    }

    let mut page = PageDisplayList::new(0, 100.0, 100.0).unwrap();
    page.push(DisplayCommand::DrawGlyphRun {
        font_key: 42,
        size_pt: 20.0,
        color: Rgba8::rgb(10, 20, 30),
        glyphs: vec![
            PositionedGlyph {
                glyph_id: 7,
                x: 20.0,
                y: 60.0,
            },
            PositionedGlyph {
                glyph_id: 999,
                x: 50.0,
                y: 60.0,
            },
        ],
    });
    // Subsequent FillRect verifies transform was restored after DrawGlyphRun.
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(70.0, 70.0, 90.0, 90.0),
        color: Rgba8::rgb(5, 6, 7),
    });

    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 100,
        height_px: 100,
    };
    let tile = rasterize_page_tile(&page, &req, &SquareGlyphProvider).expect("glyph tile");

    // Glyph square spans x: 20..40, y: 40..60
    let i = (50 * 100 + 30) * 4;
    assert_eq!(&tile.pixels[i..i + 4], &[10, 20, 30, 255]);

    // Missing glyph at x: 50..70, y: 40..60 remains white
    let j = (50 * 100 + 60) * 4;
    assert_eq!(&tile.pixels[j..j + 4], &[255, 255, 255, 255]);

    // Rect after glyph run lands at exact expected location
    let k = (80 * 100 + 80) * 4;
    assert_eq!(&tile.pixels[k..k + 4], &[5, 6, 7, 255]);
}

#[test]
fn tile_origin_px_translates_and_handles_seam_and_hostile_squiggle_bounds() {
    let mut page = PageDisplayList::new(0, 200.0, 200.0).unwrap();
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(60.0, 60.0, 90.0, 90.0),
        color: Rgba8::rgb(15, 160, 140),
    });
    page.push(DisplayCommand::SpellSquiggle {
        start_x: 10.0,
        end_x: 150.0,
        baseline_y: 40.0,
        color: Rgba8::rgb(220, 38, 38),
    });
    // Hostile massive squiggle spans must clamp safely in O(1) without OOM, overflow, or hang.
    page.push(DisplayCommand::SpellSquiggle {
        start_x: -1e9,
        end_x: 1e9,
        baseline_y: 180.0,
        color: Rgba8::rgb(20, 20, 20),
    });
    page.push(DisplayCommand::SpellSquiggle {
        start_x: -1e20,
        end_x: 1e20,
        baseline_y: 190.0,
        color: Rgba8::rgb(20, 20, 20),
    });

    let req = TileRequest {
        scale_factor: 2.0,
        origin_px: (100, 100),
        width_px: 100,
        height_px: 100,
    };
    let tile = rasterize_page_tile(&page, &req, &NoopGlyphProvider).expect("sub-tile");
    let inside = (50 * 100 + 50) * 4;
    assert_eq!(&tile.pixels[inside..inside + 4], &[15, 160, 140, 255]);

    let outside = (5 * 100 + 5) * 4;
    assert_eq!(&tile.pixels[outside..outside + 4], &[255, 255, 255, 255]);

    // Huge origin_px near u32::MAX must not overflow when computing tile bounds.
    let far_tile = TileRequest {
        scale_factor: 1.0,
        origin_px: (u32::MAX, u32::MAX),
        width_px: 16,
        height_px: 16,
    };
    let far = rasterize_page_tile(&page, &far_tile, &NoopGlyphProvider).expect("far tile");
    assert!(
        far.pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|px| *px == [255, 255, 255, 255])
    );

    // Bounded maximum-coordinate squiggle in visible y-range renders without overflow or hang.
    let mut extreme_page = PageDisplayList::new(0, 200.0, 200.0).unwrap();
    extreme_page.push(DisplayCommand::SpellSquiggle {
        start_x: -MAX_COORD_PT,
        end_x: MAX_COORD_PT,
        baseline_y: 70.0,
        color: Rgba8::rgb(20, 20, 20),
    });
    let extreme_tile =
        rasterize_page_tile(&extreme_page, &req, &NoopGlyphProvider).expect("extreme tile");
    // baseline_y 70.0 + 1.5 offset = 71.5 pt; tile origin_px (100, 100) @ 2x -> y_px = 43.
    assert!(
        extreme_tile.pixels[43 * 100 * 4..44 * 100 * 4]
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] < 100 && px[1] < 100 && px[2] < 100),
        "expected non-white ink for visible -MAX_COORD_PT..MAX_COORD_PT squiggle"
    );
    // Defense-in-depth fallback inside build_squiggle_path remains intact at extreme spans.
    let fallback_path =
        build_squiggle_path(-1e20, 1e20, 70.0, compute_tile_bounds_pt(&req)).expect("fallback");
    assert_eq!(fallback_path.elements().len(), 2);

    // Long visible squiggle at micro-zoom exceeds MAX_SQUIGGLE_HALF_PERIODS and falls back cleanly.
    let mut micro_page = PageDisplayList::new(0, 100_000.0, 2_000.0).unwrap();
    micro_page.push(DisplayCommand::SpellSquiggle {
        start_x: 0.0,
        end_x: 100_000.0,
        baseline_y: 500.0,
        color: Rgba8::rgb(20, 20, 20),
    });
    let micro_req = TileRequest {
        scale_factor: 0.01,
        origin_px: (0, 0),
        width_px: 1_000,
        height_px: 20,
    };
    let micro_tile =
        rasterize_page_tile(&micro_page, &micro_req, &NoopGlyphProvider).expect("micro tile");
    assert!(
        micro_tile
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| *px != [255, 255, 255, 255]),
        "expected non-white fallback ink for micro-zoom long squiggle"
    );

    // Seam check: squiggle rendered across left and right tiles matches a full-width render.
    let full_req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 160,
        height_px: 60,
    };
    let left_req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 80,
        height_px: 60,
    };
    let right_req = TileRequest {
        scale_factor: 1.0,
        origin_px: (80, 0),
        width_px: 80,
        height_px: 60,
    };
    let full = rasterize_page_tile(&page, &full_req, &NoopGlyphProvider).expect("full");
    let left = rasterize_page_tile(&page, &left_req, &NoopGlyphProvider).expect("left");
    let right = rasterize_page_tile(&page, &right_req, &NoopGlyphProvider).expect("right");
    for row in 0..60 {
        let full_row = &full.pixels[row * 160 * 4..(row + 1) * 160 * 4];
        let left_row = &left.pixels[row * 80 * 4..(row + 1) * 80 * 4];
        let right_row = &right.pixels[row * 80 * 4..(row + 1) * 80 * 4];
        assert_eq!(&full_row[..80 * 4], left_row, "left mismatch at row {row}");
        assert_eq!(
            &full_row[80 * 4..],
            right_row,
            "right mismatch at row {row}"
        );
    }

    // Pixel hash differs when dimensions differ even for identical pixel byte vectors.
    let a = RgbaTile {
        width_px: 2,
        height_px: 1,
        pixels: vec![255; 8],
    };
    let b = RgbaTile {
        width_px: 1,
        height_px: 2,
        pixels: vec![255; 8],
    };
    assert_ne!(a.pixel_hash(), b.pixel_hash());
}

#[test]
fn blends_translucent_colors_over_white_and_keeps_out_of_page_bounds_white() {
    let mut page = PageDisplayList::new(0, 50.0, 50.0).unwrap();
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(10.0, 10.0, 30.0, 30.0),
        color: Rgba8::rgba(255, 0, 0, 128),
    });

    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 80,
        height_px: 80,
    };
    let tile = rasterize_page_tile(&page, &req, &NoopGlyphProvider).expect("translucent tile");

    let blended = (20 * 80 + 20) * 4;
    let px = &tile.pixels[blended..blended + 4];
    assert_eq!(px[0], 255);
    assert!((120..=135).contains(&px[1]), "unexpected g={}", px[1]);
    assert!((120..=135).contains(&px[2]), "unexpected b={}", px[2]);
    assert_eq!(px[3], 255);

    // Outside page bounds (50..80, 50..80) stays crisp opaque white.
    let outer = (70 * 80 + 70) * 4;
    assert_eq!(&tile.pixels[outer..outer + 4], &[255, 255, 255, 255]);
}

#[test]
fn skips_malformed_paths_without_leading_moveto() {
    fn malformed_path(elements: &[kurbo::PathEl]) -> kurbo::BezPath {
        let mut path = kurbo::BezPath::new();
        for _ in 0..elements.len() {
            path.move_to((0.0, 0.0));
        }
        path.elements_mut().copy_from_slice(elements);
        path
    }

    struct MalformedGlyphProvider;

    impl GlyphOutlineProvider for MalformedGlyphProvider {
        fn glyph_outline(
            &self,
            _font_key: u64,
            glyph_id: u32,
            size_pt: f32,
        ) -> Option<kurbo::BezPath> {
            match glyph_id {
                1 => Some(malformed_path(&[
                    kurbo::PathEl::LineTo(kurbo::Point::new(10.0, 10.0)),
                    kurbo::PathEl::ClosePath,
                ])),
                2 => Some(malformed_path(&[kurbo::PathEl::ClosePath])),
                3 => {
                    let s = f64::from(size_pt);
                    let mut p = kurbo::BezPath::new();
                    p.move_to((0.0, -s));
                    p.line_to((s, -s));
                    p.line_to((s, 0.0));
                    p.line_to((0.0, 0.0));
                    p.close_path();
                    Some(p)
                }
                _ => None,
            }
        }
    }

    let leading_line_to = malformed_path(&[
        kurbo::PathEl::LineTo(kurbo::Point::new(40.0, 40.0)),
        kurbo::PathEl::LineTo(kurbo::Point::new(60.0, 40.0)),
        kurbo::PathEl::ClosePath,
    ]);
    let leading_close = malformed_path(&[kurbo::PathEl::ClosePath]);

    let mut page = PageDisplayList::new(0, 100.0, 100.0).unwrap();
    page.push(DisplayCommand::FillPath {
        path: leading_line_to.clone(),
        color: Rgba8::rgb(200, 0, 0),
    });
    page.push(DisplayCommand::FillPath {
        path: leading_close.clone(),
        color: Rgba8::rgb(200, 0, 0),
    });
    page.push(DisplayCommand::StrokePath {
        path: leading_line_to,
        color: Rgba8::rgb(0, 200, 0),
        width_pt: 2.0,
    });
    page.push(DisplayCommand::StrokePath {
        path: leading_close,
        color: Rgba8::rgb(0, 200, 0),
        width_pt: 2.0,
    });
    page.push(DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 16.0,
        color: Rgba8::rgb(12, 34, 56),
        glyphs: vec![
            PositionedGlyph {
                glyph_id: 1,
                x: 10.0,
                y: 40.0,
            },
            PositionedGlyph {
                glyph_id: 2,
                x: 30.0,
                y: 40.0,
            },
            PositionedGlyph {
                glyph_id: 3,
                x: 60.0,
                y: 60.0,
            },
        ],
    });

    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 100,
        height_px: 100,
    };
    let tile = rasterize_page_tile(&page, &req, &MalformedGlyphProvider)
        .expect("must skip malformed paths safely without debug_assert panic");

    // Valid glyph 3 at (60..76, 44..60) renders cleanly.
    let valid_px = (52 * 100 + 68) * 4;
    assert_eq!(&tile.pixels[valid_px..valid_px + 4], &[12, 34, 56, 255]);
    // Malformed glyph/path regions remain crisp white.
    let skipped_px = (35 * 100 + 15) * 4;
    assert_eq!(
        &tile.pixels[skipped_px..skipped_px + 4],
        &[255, 255, 255, 255]
    );
}

#[test]
fn skips_extreme_coordinates_and_quadto_blowup_without_oom_or_panic() {
    struct ExtremeGlyphProvider;

    impl GlyphOutlineProvider for ExtremeGlyphProvider {
        fn glyph_outline(
            &self,
            _font_key: u64,
            glyph_id: u32,
            _size_pt: f32,
        ) -> Option<kurbo::BezPath> {
            let mut p = kurbo::BezPath::new();
            if glyph_id == 1 {
                p.move_to((0.0, 0.0));
                p.line_to((20.0, 20.0));
                p.close_path();
            } else {
                p.move_to((0.0, 0.0));
                p.quad_to((1e38, 1.0), (10.0, 10.0));
                p.close_path();
            }
            Some(p)
        }
    }

    let blank_page = PageDisplayList::new(0, 100.0, 100.0).unwrap();
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 100,
        height_px: 100,
    };
    let blank_tile =
        rasterize_page_tile(&blank_page, &req, &NoopGlyphProvider).expect("blank tile");

    let mut quad_blowup = kurbo::BezPath::new();
    quad_blowup.move_to((0.0, 0.0));
    quad_blowup.quad_to((1e38, 1.0), (10.0, 10.0));
    quad_blowup.close_path();

    let mut curve_extreme = kurbo::BezPath::new();
    curve_extreme.move_to((0.0, 0.0));
    curve_extreme.curve_to((1e40, 0.0), (0.0, -1e40), (10.0, 10.0));
    curve_extreme.close_path();

    let mut valid_path = kurbo::BezPath::new();
    valid_path.move_to((10.0, 10.0));
    valid_path.line_to((80.0, 80.0));

    let mut page = PageDisplayList::new(0, 100.0, 100.0).unwrap();
    page.push(DisplayCommand::FillPath {
        path: quad_blowup.clone(),
        color: Rgba8::rgb(200, 0, 0),
    });
    page.push(DisplayCommand::StrokePath {
        path: quad_blowup,
        color: Rgba8::rgb(0, 200, 0),
        width_pt: 2.0,
    });
    page.push(DisplayCommand::FillPath {
        path: curve_extreme,
        color: Rgba8::rgb(0, 0, 200),
    });
    page.push(DisplayCommand::StrokePath {
        path: valid_path,
        color: Rgba8::rgb(0, 0, 0),
        width_pt: MAX_STROKE_WIDTH_PT + 1.0,
    });
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(0.0, 0.0, 1e40, 50.0),
        color: Rgba8::rgb(0, 0, 200),
    });
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(-(MAX_COORD_PT + 1.0), 0.0, 50.0, 50.0),
        color: Rgba8::rgb(0, 0, 200),
    });
    page.push(DisplayCommand::StrokeRect {
        rect: kurbo::Rect::new(0.0, 0.0, 1e40, 50.0),
        color: Rgba8::rgb(0, 0, 0),
        width_pt: 2.0,
    });
    page.push(DisplayCommand::StrokeRect {
        rect: kurbo::Rect::new(10.0, 10.0, 80.0, 80.0),
        color: Rgba8::rgb(0, 0, 0),
        width_pt: MAX_STROKE_WIDTH_PT + 1.0,
    });
    page.push(DisplayCommand::StrokeRect {
        rect: kurbo::Rect::new(10.0, 10.0, 80.0, 80.0),
        color: Rgba8::rgb(0, 0, 0),
        width_pt: 1e40,
    });
    page.push(DisplayCommand::SpellSquiggle {
        start_x: 10.0,
        end_x: 1e40,
        baseline_y: 50.0,
        color: Rgba8::rgb(220, 38, 38),
    });
    page.push(DisplayCommand::SpellSquiggle {
        start_x: -1e20,
        end_x: 1e20,
        baseline_y: 50.0,
        color: Rgba8::rgb(220, 38, 38),
    });
    page.push(DisplayCommand::SpellSquiggle {
        start_x: 10.0,
        end_x: 50.0,
        baseline_y: 1e40,
        color: Rgba8::rgb(220, 38, 38),
    });
    page.push(DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 1e38,
        color: Rgba8::rgb(0, 0, 0),
        glyphs: vec![PositionedGlyph {
            glyph_id: 1,
            x: 20.0,
            y: 20.0,
        }],
    });
    page.push(DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 16.0,
        color: Rgba8::rgb(0, 0, 0),
        glyphs: vec![
            PositionedGlyph {
                glyph_id: 1,
                x: 1e38,
                y: 20.0,
            },
            PositionedGlyph {
                glyph_id: 1,
                x: 20.0,
                y: -1e38,
            },
            PositionedGlyph {
                glyph_id: 2,
                x: 20.0,
                y: 20.0,
            },
        ],
    });
    // Out-of-bounds PushClip falls back to Rect::ZERO so enclosed ink is clipped cleanly.
    page.push(DisplayCommand::PushClip(kurbo::Rect::new(
        0.0, 0.0, 1e40, 50.0,
    )));
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(10.0, 10.0, 90.0, 90.0),
        color: Rgba8::rgb(255, 0, 0),
    });
    page.push(DisplayCommand::PopClip);

    let tile = rasterize_page_tile(&page, &req, &ExtremeGlyphProvider)
        .expect("extreme coordinates skipped safely");
    assert_eq!(tile.pixel_hash(), blank_tile.pixel_hash());
    assert_eq!(tile.pixels, blank_tile.pixels);
}

#[test]
fn rejects_synthetic_draw_image_exceeding_limits_and_bounds_cache() {
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 32,
        height_px: 32,
    };
    let rect = kurbo::Rect::new(0.0, 0.0, 16.0, 16.0);

    // 1. Pixel count > MAX_RASTER_PIXELS (4097 x 4096 = 16_781_312 > 16_777_216).
    let mut over_pixels_page = PageDisplayList::new(0, 64.0, 64.0).unwrap();
    over_pixels_page.push(DisplayCommand::DrawImage {
        rect,
        image: Arc::new(RasterImageData {
            id: 1001,
            width_px: 4097,
            height_px: 4096,
            rgba8: Arc::from([255_u8; 4]),
        }),
        opacity: 1.0,
    });
    assert!(matches!(
        rasterize_page_tile(&over_pixels_page, &req, &NoopGlyphProvider),
        Err(RenderError::ImageLimitExceeded(_))
    ));

    // 2. Single dimension > MAX_IMAGE_DIMENSION_PX.
    let mut over_dim_page = PageDisplayList::new(0, 64.0, 64.0).unwrap();
    over_dim_page.push(DisplayCommand::DrawImage {
        rect,
        image: Arc::new(RasterImageData {
            id: 1002,
            width_px: MAX_IMAGE_DIMENSION_PX + 1,
            height_px: 1,
            rgba8: Arc::from([255_u8; 4]),
        }),
        opacity: 1.0,
    });
    assert!(matches!(
        rasterize_page_tile(&over_dim_page, &req, &NoopGlyphProvider),
        Err(RenderError::ImageLimitExceeded(_))
    ));

    // 3. Zero dimensions and RGBA8 length mismatch.
    let mut zero_dim_page = PageDisplayList::new(0, 64.0, 64.0).unwrap();
    zero_dim_page.push(DisplayCommand::DrawImage {
        rect,
        image: Arc::new(RasterImageData {
            id: 1003,
            width_px: 0,
            height_px: 4,
            rgba8: Arc::from([]),
        }),
        opacity: 1.0,
    });
    assert!(matches!(
        rasterize_page_tile(&zero_dim_page, &req, &NoopGlyphProvider),
        Err(RenderError::InvalidDimensions(_))
    ));

    let mut bad_len_page = PageDisplayList::new(0, 64.0, 64.0).unwrap();
    bad_len_page.push(DisplayCommand::DrawImage {
        rect,
        image: Arc::new(RasterImageData {
            id: 1004,
            width_px: 2,
            height_px: 2,
            rgba8: Arc::from([255_u8; 4]),
        }),
        opacity: 1.0,
    });
    assert!(matches!(
        rasterize_page_tile(&bad_len_page, &req, &NoopGlyphProvider),
        Err(RenderError::InvalidDimensions(_))
    ));

    // 4. Exceeding MAX_CACHED_IMAGES (1_024) distinct images succeeds cleanly.
    let mut many_page = PageDisplayList::new(0, 64.0, 64.0).unwrap();
    for idx in 1_u64..=1_030 {
        many_page.push(DisplayCommand::DrawImage {
            rect,
            image: Arc::new(RasterImageData {
                id: idx,
                width_px: 1,
                height_px: 1,
                rgba8: Arc::from([10, 20, 30, 255]),
            }),
            opacity: 1.0,
        });
    }
    let tile = rasterize_page_tile(&many_page, &req, &NoopGlyphProvider)
        .expect("many distinct images render cleanly under cache cap");
    assert_eq!(tile.pixels.len(), 32 * 32 * 4);
}

#[test]
fn vello_cpu_rasterizes_markup_change_bars_and_highlights_deterministically() {
    use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_paint_ir::painter::{PaintOptions, paint_document_layout};
    use rocx_store::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS,
        CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlPackage, REL_TYPE_COMMENTS, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use super::FontRegistryGlyphProvider;

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p>
                  <w:commentRangeStart w:id="1"/>
                  <w:r><w:t xml:space="preserve">Base </w:t></w:r>
                  <w:ins w:id="10" w:author="Alice"><w:r><w:t xml:space="preserve">inserted </w:t></w:r></w:ins>
                  <w:del w:id="11" w:author="Bob"><w:r><w:delText>deleted</w:delText></w:r></w:del>
                  <w:commentRangeEnd w:id="1"/>
                  <w:r><w:commentReference w:id="1"/></w:r>
                </w:p>
              </w:body>
            </w:document>"#
    );
    let comments_xml = format!(
        r#"<w:comments xmlns:w="{WML_NS}">
              <w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>Check</w:t></w:r></w:p></w:comment>
            </w:comments>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
              </w:style>
            </w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdComments" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/></Relationships>"#
    );
    let entries = [
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/comments.xml".to_owned(), comments_xml.as_bytes()),
    ];
    let zip = write_zip_deterministic(&entries).expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0;

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));

    let no_layout = layout_document_full(
        &pkg,
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::NoMarkup,
            markup_filter: MarkupFilter::default(),
            ..LayoutOptions::default()
        },
    )
    .expect("no markup layout");
    let all_layout = layout_document_full(
        &pkg,
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            markup_filter: MarkupFilter::default(),
            ..LayoutOptions::default()
        },
    )
    .expect("all markup layout");

    let no_pages =
        paint_document_layout(&no_layout, &pkg, &fonts, &PaintOptions::default()).expect("no");
    let all_pages = paint_document_layout(
        &all_layout,
        &pkg,
        &fonts,
        &PaintOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            show_comment_highlights: true,
            active_comment_id: Some("1".to_owned()),
            ..PaintOptions::default()
        },
    )
    .expect("all");

    let width_px = all_pages[0].width_pt.round() as u32;
    let height_px = all_pages[0].height_pt.round() as u32;
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px,
        height_px,
    };
    let provider = FontRegistryGlyphProvider(&fonts);
    let tile_no = rasterize_page_tile(&no_pages[0], &req, &provider).expect("raster no");
    let tile_all_1 = rasterize_page_tile(&all_pages[0], &req, &provider).expect("raster all 1");
    let tile_all_2 = rasterize_page_tile(&all_pages[0], &req, &provider).expect("raster all 2");

    assert_eq!(tile_all_1.pixel_hash(), tile_all_2.pixel_hash());
    assert_eq!(tile_all_1.pixels, tile_all_2.pixels);
    assert_ne!(tile_no.pixel_hash(), tile_all_1.pixel_hash());

    let margin_limit_px = (all_layout.pages[0].content_rect.x0.floor() as usize).saturating_sub(2);
    let mut all_margin_non_white = 0usize;
    let mut no_margin_non_white = 0usize;
    for y in 0..height_px as usize {
        for x in 0..margin_limit_px {
            let idx = (y * width_px as usize + x) * 4;
            if tile_all_1.pixels[idx..idx + 4] != [255, 255, 255, 255] {
                all_margin_non_white += 1;
            }
            if tile_no.pixels[idx..idx + 4] != [255, 255, 255, 255] {
                no_margin_non_white += 1;
            }
        }
    }
    assert!(
        all_margin_non_white > 0,
        "expected non-white change-bar pixels in outer left margin"
    );
    assert_eq!(
        no_margin_non_white, 0,
        "NoMarkup outer left margin must remain pure white"
    );
}

#[test]
fn rasterizes_table_cell_revisions_with_all_markup_overlays() {
    use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_paint_ir::painter::{PaintOptions, paint_document_layout};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, WML_NS, write_zip_deterministic,
    };

    use super::FontRegistryGlyphProvider;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr>
                        <w:tc><w:tcPr><w:cellIns w:id="1" w:author="Alice"/></w:tcPr><w:p><w:r><w:t>Ins</w:t></w:r></w:p></w:tc>
                        <w:tc><w:tcPr><w:cellDel w:id="2" w:author="Bob"/></w:tcPr><w:p><w:r><w:delText>Del</w:delText></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
            </w:body></w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));

    let no_layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
    let all_layout = layout_document_full(
        &pkg,
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            markup_filter: MarkupFilter::default(),
            ..LayoutOptions::default()
        },
    )
    .unwrap();
    let no_pages =
        paint_document_layout(&no_layout, &pkg, &fonts, &PaintOptions::default()).unwrap();
    let all_pages = paint_document_layout(
        &all_layout,
        &pkg,
        &fonts,
        &PaintOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            ..PaintOptions::default()
        },
    )
    .unwrap();

    let width_px = all_pages[0].width_pt.round() as u32;
    let height_px = all_pages[0].height_pt.round() as u32;
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px,
        height_px,
    };
    let provider = FontRegistryGlyphProvider(&fonts);
    let tile_no = rasterize_page_tile(&no_pages[0], &req, &provider).unwrap();
    let tile_all = rasterize_page_tile(&all_pages[0], &req, &provider).unwrap();
    assert_ne!(tile_no.pixel_hash(), tile_all.pixel_hash());
}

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

#[test]
fn variable_glyph_run_rasterizes_deterministically() {
    use rocx_fonts::{DiscoveryMode, FontRegistry};
    use rocx_paint_ir::{VariableGlyphRun, kurbo::Shape as _};

    use crate::FontRegistryGlyphProvider;

    let mut fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let key = fonts
        .register_font_bytes(None, build_var_sfnt_for_render_test(), 0)
        .expect("register var font");
    let provider = FontRegistryGlyphProvider(&fonts);
    let wght = u32::from_be_bytes(*b"wght");

    let outline_400 = provider
        .glyph_outline_variable(key.0, 1, 24.0, 0, &[(wght, 400.0)])
        .expect("outline 400");
    let outline_700 = provider
        .glyph_outline_variable(key.0, 1, 24.0, 0, &[(wght, 700.0)])
        .expect("outline 700");
    assert!(outline_700.bounding_box().x1 > outline_400.bounding_box().x1);

    let make_tile = |weight_val: f32| {
        let mut page = PageDisplayList::new(0, 120.0, 120.0).expect("page");
        page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
            VariableGlyphRun {
                font_key: key.0,
                size_pt: 24.0,
                color: Rgba8::BLACK,
                synthesis_flags: 0,
                variations: vec![(wght, weight_val)],
                glyphs: vec![PositionedGlyph {
                    glyph_id: 1,
                    x: 20.0,
                    y: 80.0,
                }],
            },
        )));
        let req = TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: 120,
            height_px: 120,
        };
        rasterize_page_tile(&page, &req, &provider).expect("rasterize")
    };

    let tile_400_a = make_tile(400.0);
    let tile_400_b = make_tile(400.0);
    let tile_700 = make_tile(700.0);
    assert_eq!(tile_400_a.pixel_hash(), tile_400_b.pixel_hash());
    assert_ne!(tile_400_a.pixel_hash(), tile_700.pixel_hash());

    assert!(
        NoopGlyphProvider
            .glyph_outline_variable(key.0, 1, 24.0, 0, &[(wght, 700.0)])
            .is_none()
    );
    let mut styled_page = PageDisplayList::new(0, 120.0, 120.0).expect("page");
    styled_page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
        VariableGlyphRun {
            font_key: key.0,
            size_pt: 24.0,
            color: Rgba8::BLACK,
            synthesis_flags: 0b11,
            variations: vec![(wght, 700.0)],
            glyphs: vec![PositionedGlyph {
                glyph_id: 1,
                x: 20.0,
                y: 80.0,
            }],
        },
    )));
    styled_page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
        VariableGlyphRun {
            font_key: key.0,
            size_pt: 0.0,
            color: Rgba8::BLACK,
            synthesis_flags: 0,
            variations: vec![(wght, 700.0)],
            glyphs: vec![PositionedGlyph {
                glyph_id: 1,
                x: 20.0,
                y: 80.0,
            }],
        },
    )));
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 120,
        height_px: 120,
    };
    let styled_tile = rasterize_page_tile(&styled_page, &req, &provider).expect("styled tile");
    assert_ne!(styled_tile.pixel_hash(), tile_700.pixel_hash());
}

#[test]
fn tile_culling_skips_offscreen_glyphs_caches_outlines_and_keeps_rotated_runs() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingProvider(AtomicUsize);
    impl super::GlyphOutlineProvider for CountingProvider {
        fn glyph_outline(
            &self,
            _font_key: u64,
            _glyph_id: u32,
            _size_pt: f32,
        ) -> Option<kurbo::BezPath> {
            self.0.fetch_add(1, Ordering::Relaxed);
            let mut p = kurbo::BezPath::new();
            p.move_to((0.0, 0.0));
            p.line_to((8.0, 0.0));
            p.line_to((8.0, 8.0));
            p.line_to((0.0, 8.0));
            p.close_path();
            Some(p)
        }
    }

    let mut page = PageDisplayList::new(0, 600.0, 800.0).expect("page");
    let mut glyphs = Vec::new();
    // 20 identical visible glyphs at y=20 inside tile [0..100, 0..100].
    for i in 0..20 {
        glyphs.push(PositionedGlyph {
            glyph_id: 7,
            x: 5.0 + (i as f32) * 3.0,
            y: 20.0,
        });
    }
    // Offscreen glyphs far below tile [0..100, 0..100] with distinct glyph_ids.
    for i in 0..30 {
        glyphs.push(PositionedGlyph {
            glyph_id: 100 + i,
            x: 20.0,
            y: 500.0 + (i as f32) * 4.0,
        });
    }
    page.push(DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 12.0,
        color: Rgba8::BLACK,
        glyphs,
    });

    let provider = CountingProvider(AtomicUsize::new(0));
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 100,
        height_px: 100,
    };
    let tile = rasterize_page_tile(&page, &req, &provider).expect("rasterize");
    assert_eq!(
        provider.0.load(Ordering::Relaxed),
        1,
        "off-tile glyph_ids must be culled and repeated in-tile glyph_id must hit cache"
    );
    assert!(tile.pixels.as_chunks::<4>().0.iter().any(|px| px[0] < 255));

    // Under PushTransform rotation, culling is bypassed so transformed glyphs near edge draw.
    let mut rot_page = PageDisplayList::new(0, 600.0, 800.0).expect("rot page");
    rot_page.push(DisplayCommand::PushTransform(kurbo::Affine::translate((
        50.0, -450.0,
    ))));
    rot_page.push(DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 12.0,
        color: Rgba8::BLACK,
        glyphs: vec![PositionedGlyph {
            glyph_id: 200,
            x: 10.0,
            y: 480.0,
        }],
    });
    rot_page.push(DisplayCommand::PopTransform);
    let rot_provider = CountingProvider(AtomicUsize::new(0));
    let rot_tile = rasterize_page_tile(&rot_page, &req, &rot_provider).expect("rot tile");
    assert_eq!(rot_provider.0.load(Ordering::Relaxed), 1);
    assert!(
        rot_tile
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] < 255)
    );
}

#[test]
fn renders_rotated_btlr_and_upright_vertical_columns_to_distinct_ink_regions() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingProvider(AtomicUsize);
    impl super::GlyphOutlineProvider for CountingProvider {
        fn glyph_outline(
            &self,
            _font_key: u64,
            _glyph_id: u32,
            _size_pt: f32,
        ) -> Option<kurbo::BezPath> {
            self.0.fetch_add(1, Ordering::Relaxed);
            let mut p = kurbo::BezPath::new();
            p.move_to((0.0, 0.0));
            p.line_to((8.0, 0.0));
            p.line_to((8.0, 8.0));
            p.line_to((0.0, 8.0));
            p.close_path();
            Some(p)
        }
    }

    let mut page = PageDisplayList::new(0, 200.0, 200.0).expect("page");
    // Left column: rotated -90 deg CCW (`btLr`-style) advancing upward from (40, 120).
    page.push(DisplayCommand::PushTransform(
        kurbo::Affine::translate((40.0, 120.0))
            * kurbo::Affine::rotate(-std::f64::consts::FRAC_PI_2),
    ));
    page.push(DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 12.0,
        color: Rgba8::BLACK,
        glyphs: vec![
            PositionedGlyph {
                glyph_id: 210,
                x: 0.0,
                y: 0.0,
            },
            PositionedGlyph {
                glyph_id: 211,
                x: 12.0,
                y: 0.0,
            },
        ],
    });
    page.push(DisplayCommand::PopTransform);
    // Right column: upright vertical glyphs stacked downward around x=140, y=30..60.
    page.push(DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 12.0,
        color: Rgba8::BLACK,
        glyphs: vec![
            PositionedGlyph {
                glyph_id: 212,
                x: 140.0,
                y: 35.0,
            },
            PositionedGlyph {
                glyph_id: 213,
                x: 140.0,
                y: 55.0,
            },
        ],
    });

    let provider = CountingProvider(AtomicUsize::new(0));
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 200,
        height_px: 200,
    };
    let tile = rasterize_page_tile(&page, &req, &provider).expect("rasterize");
    assert_eq!(provider.0.load(Ordering::Relaxed), 4);
    let has_ink_in = |x0: usize, x1: usize, y0: usize, y1: usize| -> bool {
        (y0..y1).any(|y| {
            (x0..x1).any(|x| {
                let off = (y * 200 + x) * 4;
                tile.pixels[off] < 255 || tile.pixels[off + 1] < 255 || tile.pixels[off + 2] < 255
            })
        })
    };
    assert!(
        has_ink_in(30, 55, 95, 130),
        "expected ink in rotated btLr vertical column region"
    );
    assert!(
        has_ink_in(135, 160, 20, 65),
        "expected ink in upright vertical column region"
    );
}

#[test]
fn push_clip_path_honors_even_odd_and_nonzero_winding_rules() {
    use rocx_paint_ir::{ClipPathCommand, PaintFillRule};

    let mut clip_path = kurbo::BezPath::new();
    // Two concentric clockwise squares.
    clip_path.move_to((20.0, 20.0));
    clip_path.line_to((80.0, 20.0));
    clip_path.line_to((80.0, 80.0));
    clip_path.line_to((20.0, 80.0));
    clip_path.close_path();
    clip_path.move_to((35.0, 35.0));
    clip_path.line_to((65.0, 35.0));
    clip_path.line_to((65.0, 65.0));
    clip_path.line_to((35.0, 65.0));
    clip_path.close_path();

    let render_with_rule = |rule: PaintFillRule| -> RgbaTile {
        let mut page = PageDisplayList::new(0, 100.0, 100.0).expect("page");
        page.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
            path: clip_path.clone(),
            fill_rule: rule,
        })));
        page.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(0.0, 0.0, 100.0, 100.0),
            color: Rgba8::rgb(200, 40, 40),
        });
        page.push(DisplayCommand::PopClip);
        rasterize_page_tile(
            &page,
            &TileRequest {
                scale_factor: 1.0,
                origin_px: (0, 0),
                width_px: 100,
                height_px: 100,
            },
            &NoopGlyphProvider,
        )
        .expect("rasterize")
    };

    let even_odd = render_with_rule(PaintFillRule::EvenOdd);
    let non_zero = render_with_rule(PaintFillRule::NonZero);
    assert_ne!(even_odd.pixel_hash(), non_zero.pixel_hash());

    let px = |tile: &RgbaTile, x: usize, y: usize| -> [u8; 4] {
        let i = (y * 100 + x) * 4;
        [
            tile.pixels[i],
            tile.pixels[i + 1],
            tile.pixels[i + 2],
            tile.pixels[i + 3],
        ]
    };
    // Outer ring (x=25, y=25) is filled in both.
    assert_eq!(px(&even_odd, 25, 25), [200, 40, 40, 255]);
    assert_eq!(px(&non_zero, 25, 25), [200, 40, 40, 255]);
    // Inner square (x=50, y=50) stays white in EvenOdd, red in NonZero.
    assert_eq!(px(&even_odd, 50, 50), [255, 255, 255, 255]);
    assert_eq!(px(&non_zero, 50, 50), [200, 40, 40, 255]);
}

#[test]
fn fill_and_stroke_path_brush_render_gradients_and_tiled_patterns() {
    use rocx_paint_ir::{
        BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, PaintBrush, PaintFillRule,
        PaintGradientStop, StrokeCap, StrokeDash, StrokeJoin,
    };

    let mut rect_path = kurbo::BezPath::new();
    rect_path.move_to((10.0, 10.0));
    rect_path.line_to((110.0, 10.0));
    rect_path.line_to((110.0, 50.0));
    rect_path.line_to((10.0, 50.0));
    rect_path.close_path();

    let mut page = PageDisplayList::new(0, 160.0, 160.0).expect("page");
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: rect_path.clone(),
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::LinearGradient {
            start: kurbo::Point::new(10.0, 0.0),
            end: kurbo::Point::new(110.0, 0.0),
            spread: BrushSpread::Pad,
            stops: vec![
                PaintGradientStop {
                    offset: 0.0,
                    color: Rgba8::rgb(255, 0, 0),
                },
                PaintGradientStop {
                    offset: 1.0,
                    color: Rgba8::rgb(0, 0, 255),
                },
            ],
            transform: kurbo::Affine::IDENTITY,
        },
    })));

    // Radial gradient circle at (40, 100)
    let circle = kurbo::Circle::new((40.0, 100.0), 25.0).to_path(0.1);
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: circle.clone(),
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::RadialGradient {
            center0: kurbo::Point::new(40.0, 100.0),
            radius0: 0.0,
            center1: kurbo::Point::new(40.0, 100.0),
            radius1: 25.0,
            spread: BrushSpread::Pad,
            stops: vec![
                PaintGradientStop {
                    offset: 0.0,
                    color: Rgba8::rgb(0, 255, 0),
                },
                PaintGradientStop {
                    offset: 1.0,
                    color: Rgba8::rgb(255, 255, 0),
                },
            ],
            transform: kurbo::Affine::IDENTITY,
        },
    })));

    // Pattern brush tiled 2x2 pixels over a 40x40 path
    let pat_pixels = Arc::from(vec![
        0_u8, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 255,
    ]);
    let pat_img = Arc::new(RasterImageData {
        id: 42,
        width_px: 2,
        height_px: 2,
        rgba8: pat_pixels,
    });
    let mut pat_path = kurbo::BezPath::new();
    pat_path.move_to((90.0, 80.0));
    pat_path.line_to((130.0, 80.0));
    pat_path.line_to((130.0, 120.0));
    pat_path.line_to((90.0, 120.0));
    pat_path.close_path();
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: pat_path,
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::Pattern {
            image: pat_img,
            tile_width_pt: 8.0,
            tile_height_pt: 8.0,
            opacity: 1.0,
            transform: kurbo::Affine::translate((90.0, 80.0)),
        },
    })));

    // Brushed stroke outline around gradient rect
    page.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
        path: rect_path,
        style: BrushStrokeStyle {
            brush: PaintBrush::Solid(Rgba8::rgb(20, 20, 20)),
            width_pt: 3.0,
            miter_limit: 4.0,
            cap: StrokeCap::Round,
            join: StrokeJoin::Round,
            dash: StrokeDash::Dashed,
            custom_dash: None,
        },
    })));

    let tile = rasterize_page_tile(
        &page,
        &TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: 160,
            height_px: 160,
        },
        &NoopGlyphProvider,
    )
    .expect("rasterize");
    let px = |x: usize, y: usize| -> [u8; 3] {
        let i = (y * 160 + x) * 4;
        [tile.pixels[i], tile.pixels[i + 1], tile.pixels[i + 2]]
    };
    // Linear gradient shifts from red on left to blue on right.
    assert!(px(20, 30)[0] > px(20, 30)[2]);
    assert!(px(100, 30)[2] > px(100, 30)[0]);
    // Radial gradient center is greenish.
    assert!(px(40, 100)[1] > 200);
    // Pattern tile repeats alternating black & white quadrants under bilinear sampling.
    assert!(px(92, 82)[0] < 80);
    assert!(px(96, 82)[0] > 175);
    assert!(px(100, 82)[0] < 80);
    assert!(px(92, 86)[0] > 175);
    let tile_repeat = rasterize_page_tile(
        &page,
        &TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: 160,
            height_px: 160,
        },
        &NoopGlyphProvider,
    )
    .expect("repeat rasterize");
    assert_eq!(tile.pixel_hash(), tile_repeat.pixel_hash());
}

#[test]
fn push_layer_applies_blend_mode_opacity_and_bounded_gaussian_blur() {
    use rocx_paint_ir::LayerBlendMode;

    // 1. Multiply + opacity blend test
    let mut page = PageDisplayList::new(0, 100.0, 100.0).expect("page");
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(10.0, 10.0, 60.0, 60.0),
        color: Rgba8::rgb(0, 200, 200),
    });
    page.push(DisplayCommand::PushLayer {
        blend_mode: LayerBlendMode::Multiply,
        opacity: 1.0,
        blur_radius_pt: 0.0,
    });
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(20.0, 20.0, 70.0, 70.0),
        color: Rgba8::rgb(200, 0, 0),
    });
    page.push(DisplayCommand::PopLayer);

    let tile = rasterize_page_tile(
        &page,
        &TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: 100,
            height_px: 100,
        },
        &NoopGlyphProvider,
    )
    .expect("rasterize");
    let px = |tile: &RgbaTile, x: usize, y: usize| -> [u8; 3] {
        let i = (y * usize::from(tile.width_px as u16) + x) * 4;
        [tile.pixels[i], tile.pixels[i + 1], tile.pixels[i + 2]]
    };
    // Overlap (30, 30) multiplies cyan (0, 200, 200) * red (200, 0, 0) -> near black!
    let overlap = px(&tile, 30, 30);
    assert!(overlap[0] < 10 && overlap[1] < 10 && overlap[2] < 10);

    // 2. Gaussian blur test (both exact sigma<=12 and 3-pass box sigma=20)
    //    plus split-tile seam invariance check.
    for sigma in [4.0_f32, 20.0_f32] {
        let mut blur_page = PageDisplayList::new(0, 120.0, 120.0).expect("page");
        blur_page.push(DisplayCommand::PushLayer {
            blend_mode: LayerBlendMode::Normal,
            opacity: 0.8,
            blur_radius_pt: sigma,
        });
        blur_page.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(45.0, 45.0, 75.0, 75.0),
            color: Rgba8::BLACK,
        });
        blur_page.push(DisplayCommand::PopLayer);

        let full = rasterize_page_tile(
            &blur_page,
            &TileRequest {
                scale_factor: 1.0,
                origin_px: (0, 0),
                width_px: 120,
                height_px: 120,
            },
            &NoopGlyphProvider,
        )
        .expect("full");
        // Blur halo bleeds outside [45, 75] onto (40, 60).
        assert!(px(&full, 40, 60)[0] < 252);

        // Compare right half tile [60..120] against right half of full tile.
        let right = rasterize_page_tile(
            &blur_page,
            &TileRequest {
                scale_factor: 1.0,
                origin_px: (60, 0),
                width_px: 60,
                height_px: 120,
            },
            &NoopGlyphProvider,
        )
        .expect("right");
        assert_eq!(px(&full, 62, 60), px(&right, 2, 60));
    }
}

#[test]
fn stroke_glyph_run_outlines_with_brush_and_double_border() {
    use rocx_paint_ir::{
        BrushSpread, BrushStrokeStyle, PaintBrush, PaintGradientStop, StrokeCap, StrokeDash,
        StrokeJoin, StrokedGlyphRun,
    };

    struct BoxGlyphProvider;
    impl GlyphOutlineProvider for BoxGlyphProvider {
        fn glyph_outline(
            &self,
            _font_key: u64,
            _glyph_id: u32,
            _size_pt: f32,
        ) -> Option<kurbo::BezPath> {
            let mut p = kurbo::BezPath::new();
            p.move_to((0.0, -16.0));
            p.line_to((16.0, -16.0));
            p.line_to((16.0, 0.0));
            p.line_to((0.0, 0.0));
            p.close_path();
            Some(p)
        }
    }

    let mut page = PageDisplayList::new(0, 120.0, 80.0).expect("page");
    page.push(DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
        font_key: 1,
        size_pt: 20.0,
        synthesis_flags: 0,
        variations: Vec::new(),
        glyphs: vec![
            PositionedGlyph {
                glyph_id: 65,
                x: 20.0,
                y: 40.0,
            },
            PositionedGlyph {
                glyph_id: 66,
                x: 60.0,
                y: 40.0,
            },
        ],
        stroke: BrushStrokeStyle {
            brush: PaintBrush::LinearGradient {
                start: kurbo::Point::new(20.0, 0.0),
                end: kurbo::Point::new(80.0, 0.0),
                spread: BrushSpread::Pad,
                stops: vec![
                    PaintGradientStop {
                        offset: 0.0,
                        color: Rgba8::rgb(255, 0, 0),
                    },
                    PaintGradientStop {
                        offset: 1.0,
                        color: Rgba8::rgb(0, 0, 255),
                    },
                ],
                transform: kurbo::Affine::IDENTITY,
            },
            width_pt: 2.5,
            miter_limit: 4.0,
            cap: StrokeCap::Butt,
            join: StrokeJoin::Miter,
            dash: StrokeDash::Double,
            custom_dash: None,
        },
    })));

    let tile = rasterize_page_tile(
        &page,
        &TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: 120,
            height_px: 80,
        },
        &BoxGlyphProvider,
    )
    .expect("rasterize");
    let px = |x: usize, y: usize| -> [u8; 3] {
        let i = (y * 120 + x) * 4;
        [tile.pixels[i], tile.pixels[i + 1], tile.pixels[i + 2]]
    };
    // Interior of glyph box remains white (stroked only, not filled).
    assert_eq!(px(28, 32), [255, 255, 255]);
    // First glyph edge is red-tinted, second glyph edge is blue-tinted.
    let left_edge = px(20, 32);
    let right_edge = px(76, 32);
    assert!(left_edge[0] > left_edge[2]);
    assert!(right_edge[2] > right_edge[0]);
    let tile_repeat = rasterize_page_tile(
        &page,
        &TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: 120,
            height_px: 80,
        },
        &BoxGlyphProvider,
    )
    .expect("repeat rasterize");
    assert_eq!(tile.pixel_hash(), tile_repeat.pixel_hash());

    // Non-rectangular circular "O" glyph outline (outer r=18 + inner hole r=8) with Double stroke:
    // bbox corners stay pure white (NOT collapsed to inset rectangles), while ring edge gets ink.
    struct CircleRingProvider;
    impl GlyphOutlineProvider for CircleRingProvider {
        fn glyph_outline(
            &self,
            _font_key: u64,
            _glyph_id: u32,
            _size_pt: f32,
        ) -> Option<kurbo::BezPath> {
            let mut ring = kurbo::Circle::new((0.0, 0.0), 18.0).to_path(0.1);
            for el in kurbo::Circle::new((0.0, 0.0), 8.0).to_path(0.1).elements() {
                ring.push(*el);
            }
            Some(ring)
        }
    }
    let mut ring_page = PageDisplayList::new(0, 100.0, 100.0).expect("page");
    ring_page.push(DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
        font_key: 2,
        size_pt: 24.0,
        synthesis_flags: 0,
        variations: Vec::new(),
        glyphs: vec![PositionedGlyph {
            glyph_id: 79,
            x: 50.0,
            y: 50.0,
        }],
        stroke: BrushStrokeStyle {
            brush: PaintBrush::Solid(Rgba8::rgb(20, 20, 180)),
            width_pt: 6.0,
            miter_limit: 4.0,
            cap: StrokeCap::Butt,
            join: StrokeJoin::Miter,
            dash: StrokeDash::Double,
            custom_dash: None,
        },
    })));
    let ring_tile = rasterize_page_tile(
        &ring_page,
        &TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: 100,
            height_px: 100,
        },
        &CircleRingProvider,
    )
    .expect("ring rasterize");
    let rpx = |x: usize, y: usize| -> [u8; 3] {
        let i = (y * 100 + x) * 4;
        [
            ring_tile.pixels[i],
            ring_tile.pixels[i + 1],
            ring_tile.pixels[i + 2],
        ]
    };
    // Center hole stays white, bbox corners (31,31) outside circle stay white, circle contour has blue ink.
    assert_eq!(rpx(50, 50), [255, 255, 255]);
    assert_eq!(rpx(31, 31), [255, 255, 255]);
    assert!(rpx(68, 50)[2] > rpx(68, 50)[0]);
    assert!(rpx(58, 50)[2] > rpx(58, 50)[0]);
}

#[test]
fn nested_blur_layers_preserve_split_tile_seams_and_hidpi_transforms_work() {
    use rocx_paint_ir::{
        BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, LayerBlendMode, PaintBrush,
        PaintFillRule, PaintGradientStop, StrokeCap, StrokeDash, StrokeJoin,
    };

    // Nested blur layers crossing tile boundary x=60.
    let mut nested = PageDisplayList::new(0, 120.0, 120.0).expect("page");
    nested.push(DisplayCommand::PushLayer {
        blend_mode: LayerBlendMode::Normal,
        opacity: 1.0,
        blur_radius_pt: 6.0,
    });
    nested.push(DisplayCommand::PushLayer {
        blend_mode: LayerBlendMode::Normal,
        opacity: 0.9,
        blur_radius_pt: 4.0,
    });
    nested.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(40.0, 40.0, 62.0, 80.0),
        color: Rgba8::BLACK,
    });
    nested.push(DisplayCommand::PopLayer);
    nested.push(DisplayCommand::PopLayer);

    let full = rasterize_page_tile(
        &nested,
        &TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: 120,
            height_px: 120,
        },
        &NoopGlyphProvider,
    )
    .expect("full");
    let right = rasterize_page_tile(
        &nested,
        &TileRequest {
            scale_factor: 1.0,
            origin_px: (60, 0),
            width_px: 60,
            height_px: 120,
        },
        &NoopGlyphProvider,
    )
    .expect("right");
    let px_row = |tile: &RgbaTile, x: usize, y: usize| -> [u8; 3] {
        let i = (y * tile.width_px as usize + x) * 4;
        [tile.pixels[i], tile.pixels[i + 1], tile.pixels[i + 2]]
    };
    assert_eq!(px_row(&full, 62, 60), px_row(&right, 2, 60));
    assert_eq!(px_row(&full, 70, 60), px_row(&right, 10, 60));

    // HiDPI scale_factor=2.0 + non-identity PushTransform with FillPathBrush & StrokePathBrush.
    let mut xf_page = PageDisplayList::new(0, 100.0, 100.0).expect("page");
    let mut rect_path = kurbo::BezPath::new();
    rect_path.move_to((0.0, 0.0));
    rect_path.line_to((20.0, 0.0));
    rect_path.line_to((20.0, 20.0));
    rect_path.line_to((0.0, 20.0));
    rect_path.close_path();
    xf_page.push(DisplayCommand::PushTransform(
        kurbo::Affine::translate((30.0, 20.0)) * kurbo::Affine::rotate(0.25),
    ));
    xf_page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: rect_path.clone(),
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::LinearGradient {
            start: kurbo::Point::new(0.0, 0.0),
            end: kurbo::Point::new(20.0, 0.0),
            spread: BrushSpread::Pad,
            stops: vec![
                PaintGradientStop {
                    offset: 0.0,
                    color: Rgba8::rgb(255, 0, 0),
                },
                PaintGradientStop {
                    offset: 1.0,
                    color: Rgba8::rgb(0, 255, 0),
                },
            ],
            transform: kurbo::Affine::IDENTITY,
        },
    })));
    xf_page.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
        path: rect_path,
        style: BrushStrokeStyle {
            brush: PaintBrush::Solid(Rgba8::BLACK),
            width_pt: 2.0,
            miter_limit: 4.0,
            cap: StrokeCap::Square,
            join: StrokeJoin::Miter,
            dash: StrokeDash::Solid,
            custom_dash: None,
        },
    })));
    xf_page.push(DisplayCommand::PopTransform);

    let hidpi_a = rasterize_page_tile(
        &xf_page,
        &TileRequest {
            scale_factor: 2.0,
            origin_px: (0, 0),
            width_px: 200,
            height_px: 200,
        },
        &NoopGlyphProvider,
    )
    .expect("hidpi a");
    let hidpi_b = rasterize_page_tile(
        &xf_page,
        &TileRequest {
            scale_factor: 2.0,
            origin_px: (0, 0),
            width_px: 200,
            height_px: 200,
        },
        &NoopGlyphProvider,
    )
    .expect("hidpi b");
    assert_eq!(hidpi_a.pixel_hash(), hidpi_b.pixel_hash());
    // Translated region around (40pt, 30pt) -> pixel (80, 60) at 2x has non-white ink.
    let sample = px_row(&hidpi_a, 78, 62);
    assert!(sample != [255, 255, 255]);
}

#[test]
fn hostile_new_paint_inputs_stay_bounded_without_panic_or_oom() {
    use rocx_paint_ir::{
        BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipPathCommand,
        LayerBlendMode, PaintBrush, PaintFillRule, PaintGradientStop, StrokeCap, StrokeDash,
        StrokeJoin,
    };

    let mut extreme_path = kurbo::BezPath::new();
    extreme_path.move_to((1e12, 1e12));
    extreme_path.line_to((2e12, 2e12));
    extreme_path.close_path();

    let mut valid_path = kurbo::BezPath::new();
    valid_path.move_to((5.0, 5.0));
    valid_path.line_to((45.0, 5.0));
    valid_path.line_to((45.0, 45.0));
    valid_path.line_to((5.0, 45.0));
    valid_path.close_path();

    let tiny_img = Arc::new(RasterImageData {
        id: 99,
        width_px: 1,
        height_px: 1,
        rgba8: Arc::from(vec![0, 0, 0, 255]),
    });

    let mut page = PageDisplayList::new(0, 64.0, 64.0).expect("page");
    // Unbalanced pop & extreme blur radii
    page.push(DisplayCommand::PopLayer);
    page.push(DisplayCommand::PushLayer {
        blend_mode: LayerBlendMode::Overlay,
        opacity: f32::NAN,
        blur_radius_pt: 1e9,
    });
    page.push(DisplayCommand::PushLayer {
        blend_mode: LayerBlendMode::Darken,
        opacity: 1.0,
        blur_radius_pt: f32::INFINITY,
    });
    page.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
        path: extreme_path.clone(),
        fill_rule: PaintFillRule::EvenOdd,
    })));
    // Oversized pattern tile (> MAX_PATTERN_TILE_DIM_PT)
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: valid_path.clone(),
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::Pattern {
            image: tiny_img,
            tile_width_pt: 1e9,
            tile_height_pt: 1e9,
            opacity: 1.0,
            transform: kurbo::Affine::IDENTITY,
        },
    })));
    // Excessive stops and custom dash intervals
    let stops = vec![
        PaintGradientStop {
            offset: 0.5,
            color: Rgba8::BLACK,
        };
        1_000
    ];
    page.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
        path: valid_path,
        style: BrushStrokeStyle {
            brush: PaintBrush::LinearGradient {
                start: kurbo::Point::new(0.0, 0.0),
                end: kurbo::Point::new(50.0, 50.0),
                spread: BrushSpread::Repeat,
                stops,
                transform: kurbo::Affine::IDENTITY,
            },
            width_pt: 2.0,
            miter_limit: 4.0,
            cap: StrokeCap::Butt,
            join: StrokeJoin::Miter,
            dash: StrokeDash::Solid,
            custom_dash: Some((vec![2.0; 256], 0.0)),
        },
    })));
    // Intentionally leave layers & clips unpopped to test Drop/pop_all_state cleanup.

    let tile = rasterize_page_tile(
        &page,
        &TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: 64,
            height_px: 64,
        },
        &NoopGlyphProvider,
    )
    .expect("bounded hostile rasterization");
    assert_eq!(tile.pixels.len(), 64 * 64 * 4);
}

#[test]
fn rasterizes_text_effects_and_wordart_deterministically_into_non_blank_pixels() {
    use super::FontRegistryGlyphProvider;
    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_paint_ir::painter::{PaintOptions, paint_document_layout};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        DRAWINGML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, W14_NS, WML_NS, WPS_NS, write_zip_deterministic,
    };
    use std::collections::BTreeMap;

    let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:wp="{wp_ns}" xmlns:a="{DRAWINGML_NS}" xmlns:wps="{WPS_NS}">
                <w:body>
                    <w:p>
                        <w:r><w:rPr>
                            <w:sz w:val="44"/>
                            <w14:glow w14:rad="101600"><w14:srgbClr w14:val="FFB300"><w14:alpha w14:val="80000"/></w14:srgbClr></w14:glow>
                            <w14:reflection w14:stA="65000" w14:endA="0" w14:dist="12700"/>
                            <w14:textOutline w14:w="19050"><w14:solidFill><w14:srgbClr w14:val="002266"/></w14:solidFill></w14:textOutline>
                            <w14:textFill><w14:gradFill>
                                <w14:gsLst>
                                    <w14:gs w14:pos="0"><w14:srgbClr w14:val="FF2200"/></w14:gs>
                                    <w14:gs w14:pos="100000"><w14:srgbClr w14:val="0055FF"/></w14:gs>
                                </w14:gsLst>
                                <w14:lin w14:ang="0"/>
                            </w14:gradFill></w14:textFill>
                        </w:rPr><w:t>FX</w:t></w:r>
                    </w:p>
                    <w:p><w:r><w:drawing><wp:inline>
                        <wp:extent cx="3657600" cy="1097280"/>
                        <a:graphic><a:graphicData uri="{WPS_NS}">
                            <wps:wsp>
                                <wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                                <wps:txbx><w:txbxContent><w:p><w:r>
                                    <w:rPr><w:sz w:val="40"/><w14:textOutline w14:w="12700"><w14:solidFill><w14:srgbClr w14:val="116622"/></w14:solidFill></w14:textOutline></w:rPr>
                                    <w:t>ARCH</w:t>
                                </w:r></w:p></w:txbxContent></wps:txbx>
                                <wps:bodyPr><a:prstTxWarp prst="textArchUp"><a:avLst/></a:prstTxWarp></wps:bodyPr>
                            </wps:wsp>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r></w:p>
                    <w:p><w:r><w:drawing><wp:inline>
                        <wp:extent cx="1463040" cy="1828800"/>
                        <a:graphic><a:graphicData uri="{WPS_NS}">
                            <wps:wsp>
                                <wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                                <wps:txbx><w:txbxContent><w:p><w:r>
                                    <w:rPr><w:sz w:val="36"/><w14:textFill><w14:solidFill><w14:srgbClr w14:val="CC1144"/></w14:solidFill></w14:textFill></w:rPr>
                                    <w:t>VW</w:t>
                                </w:r></w:p></w:txbxContent></wps:txbx>
                                <wps:bodyPr vert="vert270"><a:prstTxWarp prst="textWave1"><a:avLst/></a:prstTxWarp></wps:bodyPr>
                            </wps:wsp>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/></w:rPr></w:style></w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let mut parts = BTreeMap::new();
    parts.insert("[Content_Types].xml".to_owned(), ct.into_bytes());
    parts.insert("_rels/.rels".to_owned(), root_rels.into_bytes());
    parts.insert(
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels.into_bytes(),
    );
    parts.insert("word/document.xml".to_owned(), doc_xml.into_bytes());
    parts.insert("word/styles.xml".to_owned(), styles_xml.into_bytes());
    parts.insert("word/settings.xml".to_owned(), settings_xml.into_bytes());
    let borrowed: Vec<(String, &[u8])> = parts
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let pages =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");

    let provider = FontRegistryGlyphProvider(&fonts);
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (50, 50),
        width_px: 360,
        height_px: 360,
    };
    let t1 = rasterize_page_tile(&pages[0], &req, &provider).expect("raster 1");
    let t2 = rasterize_page_tile(&pages[0], &req, &provider).expect("raster 2");
    assert_eq!(
        t1.pixel_hash(),
        t2.pixel_hash(),
        "RGBA rasterization must be deterministic"
    );
    let colored_px = t1
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[0] < 245 || px[1] < 245 || px[2] < 245)
        .count();
    assert!(
        colored_px > 400,
        "expected substantial colored ink for glow/gradient/wordart, got {colored_px}"
    );
    // Verify vertical vert270 WordArt fills distinct reddish pixels inside its page band (y in 210..360).
    let vert_ink = t1
        .pixels
        .as_chunks::<4>()
        .0
        .as_chunks::<360>()
        .0
        .iter()
        .skip(160)
        .flatten()
        .filter(|px| px[0] > 150 && px[1] < 100)
        .count();
    assert!(
        vert_ink > 20,
        "expected reddish vertical WordArt ink inside vert270 tile band, got {vert_ink}"
    );
}

#[test]
fn rasterizes_doughnut_true_hole_and_chart_ex_deterministically() {
    use super::FontRegistryGlyphProvider;
    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{BlockBox, InlineSpacerKind, LayoutOptions, layout_document_full};
    use rocx_paint_ir::painter::{PaintOptions, paint_document_layout};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        CX_NS, CX1_NS, DRAWINGML_NS, MC_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
        REL_TYPE_CHART, REL_TYPE_CHART_EX, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };
    use std::collections::BTreeMap;

    let c_ns = "http://schemas.openxmlformats.org/drawingml/2006/chart";
    let r_ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{r_ns}" xmlns:wp="{wp_ns}" xmlns:a="{DRAWINGML_NS}" xmlns:c="{c_ns}" xmlns:mc="{MC_NS}" xmlns:cx="{CX_NS}" xmlns:cx1="{CX1_NS}">
  <w:body>
    <w:p><w:r><w:drawing><wp:inline>
      <wp:extent cx="3657600" cy="2743200"/>
      <a:graphic><a:graphicData uri="{c_ns}"><c:chart r:id="rIdDoughnut"/></a:graphicData></a:graphic>
    </wp:inline></w:drawing></w:r></w:p>
    <w:p><w:r><w:drawing><wp:inline>
      <wp:extent cx="3657600" cy="2286000"/>
      <a:graphic><a:graphicData uri="{c_ns}">
        <mc:AlternateContent><mc:Choice Requires="cx1"><cx1:chart r:id="rIdFunnel"/></mc:Choice><mc:Fallback><c:chart r:id="rIdMissing"/></mc:Fallback></mc:AlternateContent>
      </a:graphicData></a:graphic>
    </wp:inline></w:drawing></w:r></w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
  </w:body>
</w:document>"#
    );
    let doughnut_xml = format!(
        r#"<c:chartSpace xmlns:c="{c_ns}" xmlns:a="{DRAWINGML_NS}">
  <c:spPr><a:solidFill><a:srgbClr val="00C0B0"/></a:solidFill></c:spPr>
  <c:chart><c:plotArea>
    <c:doughnutChart><c:holeSize val="60"/>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:spPr><a:solidFill><a:srgbClr val="DC2828"/></a:solidFill></c:spPr>
        <c:val><c:numLit><c:ptCount val="1"/><c:pt idx="0"><c:v>100</c:v></c:pt></c:numLit></c:val>
      </c:ser>
    </c:doughnutChart>
  </c:plotArea></c:chart>
</c:chartSpace>"#
    );
    let funnel_xml = format!(
        r#"<cx:chartSpace xmlns:cx="{CX_NS}">
  <cx:chartData><cx:data id="0">
    <cx:strDim type="cat"><cx:lvl ptCount="3"><cx:pt idx="0">Top</cx:pt><cx:pt idx="1">Mid</cx:pt><cx:pt idx="2">Bot</cx:pt></cx:lvl></cx:strDim>
    <cx:numDim type="val"><cx:lvl ptCount="3"><cx:pt idx="0">100</cx:pt><cx:pt idx="1">50</cx:pt><cx:pt idx="2">20</cx:pt></cx:lvl></cx:numDim>
  </cx:data></cx:chartData>
  <cx:chart><cx:plotArea><cx:plotAreaRegion><cx:series layoutId="funnel"><cx:dataId val="0"/></cx:series></cx:plotAreaRegion></cx:plotArea></cx:chart>
</cx:chartSpace>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"/></w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/charts/chart1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawingml.chart+xml"/><Override PartName="/word/charts/chartEx1.xml" ContentType="application/vnd.ms-office.chartex+xml"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdDoughnut" Type="{REL_TYPE_CHART}" Target="charts/chart1.xml"/><Relationship Id="rIdFunnel" Type="{REL_TYPE_CHART_EX}" Target="charts/chartEx1.xml"/></Relationships>"#
    );
    let mut parts = BTreeMap::new();
    parts.insert("[Content_Types].xml".to_owned(), ct.into_bytes());
    parts.insert("_rels/.rels".to_owned(), root_rels.into_bytes());
    parts.insert(
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels.into_bytes(),
    );
    parts.insert("word/document.xml".to_owned(), doc_xml.into_bytes());
    parts.insert("word/styles.xml".to_owned(), styles_xml.into_bytes());
    parts.insert("word/settings.xml".to_owned(), settings_xml.into_bytes());
    parts.insert(
        "word/charts/chart1.xml".to_owned(),
        doughnut_xml.into_bytes(),
    );
    parts.insert(
        "word/charts/chartEx1.xml".to_owned(),
        funnel_xml.into_bytes(),
    );
    let borrowed: Vec<(String, &[u8])> = parts
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let BlockBox::Paragraph(p0) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected paragraph 0");
    };
    let db0 = p0.lines[0]
        .spacers
        .iter()
        .find_map(|sp| match &sp.kind {
            InlineSpacerKind::InlineDrawing(Some(db)) => Some(db),
            _ => None,
        })
        .expect("doughnut box");
    let ring = db0
        .diagram_shapes
        .iter()
        .find(|s| s.fill_color.is_some() && s.vector_path.is_some())
        .expect("ring");
    let cx = ring.rect.center().x.round() as usize;
    let cy = ring.rect.center().y.round() as usize;
    let ring_sample_x = (ring.rect.center().x + ring.rect.width() * 0.4).round() as usize;

    let pages =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");
    let provider = FontRegistryGlyphProvider(&fonts);
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 450,
        height_px: 520,
    };
    let t1 = rasterize_page_tile(&pages[0], &req, &provider).expect("raster 1");
    let t2 = rasterize_page_tile(&pages[0], &req, &provider).expect("raster 2");
    assert_eq!(
        t1.pixel_hash(),
        t2.pixel_hash(),
        "chart rasterization must be deterministic"
    );

    let idx = (cy * 450 + cx) * 4;
    let hole_px = [t1.pixels[idx], t1.pixels[idx + 1], t1.pixels[idx + 2]];
    // Center of doughnut hole exposes teal background (G & B high, R low).
    assert!(
        hole_px[0] < 30 && hole_px[1] > 170 && hole_px[2] > 155,
        "doughnut center hole was filled: {hole_px:?}"
    );

    let r_idx = (cy * 450 + ring_sample_x) * 4;
    let ring_px = [t1.pixels[r_idx], t1.pixels[r_idx + 1], t1.pixels[r_idx + 2]];
    assert!(
        ring_px[0] > 190 && ring_px[1] < 70,
        "expected red doughnut ring at ({ring_sample_x},{cy}): {ring_px:?}"
    );
}

#[test]
fn task_4_3_omml_border_box_strikes_and_colored_runs_rasterize_deterministically() {
    use super::FontRegistryGlyphProvider;
    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_paint_ir::{PaintOptions, paint_document_layout};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    const OMML_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
  <w:body>
    <w:p>
      <m:oMathPara>
        <m:oMath>
          <m:borderBox>
            <m:borderBoxPr>
              <m:hideTop m:val="1"/><m:hideBot m:val="1"/>
              <m:hideLeft m:val="1"/><m:hideRight m:val="1"/>
              <m:strikeBLTR m:val="1"/><m:strikeTLBR m:val="1"/>
            </m:borderBoxPr>
            <m:e>
              <m:r>
                <w:rPr><w:color w:val="CC0000"/><w:highlight w:val="yellow"/><w:sz w:val="48"/></w:rPr>
                <m:t>M</m:t>
              </m:r>
            </m:e>
          </m:borderBox>
        </m:oMath>
      </m:oMathPara>
    </w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".into(), ct.as_bytes()),
        ("_rels/.rels".into(), root_rels.as_bytes()),
        ("word/_rels/document.xml.rels".into(), doc_rels.as_bytes()),
        ("word/document.xml".into(), doc_xml.as_bytes()),
        (
            "word/styles.xml".into(),
            format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
        (
            "word/settings.xml".into(),
            format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
    ])
    .expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let pages =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");
    let provider = FontRegistryGlyphProvider(&fonts);
    let req = TileRequest {
        scale_factor: 2.0,
        origin_px: (0, 0),
        width_px: 1224,
        height_px: 400,
    };
    let t1 = rasterize_page_tile(&pages[0], &req, &provider).expect("raster 1");
    let t2 = rasterize_page_tile(&pages[0], &req, &provider).expect("raster 2");
    assert_eq!(t1.pixel_hash(), t2.pixel_hash());

    let (chunks, _) = t1.pixels.as_chunks::<4>();
    let has_yellow = chunks
        .iter()
        .any(|px| px[0] > 230 && px[1] > 230 && px[2] < 40);
    let has_red = chunks
        .iter()
        .any(|px| px[0] > 160 && px[1] < 40 && px[2] < 40);
    let has_dark_strike = chunks
        .iter()
        .any(|px| px[0] < 40 && px[1] < 40 && px[2] < 40);
    assert!(has_yellow, "expected yellow highlight pixels");
    assert!(has_red, "expected red math glyph pixels");
    assert!(has_dark_strike, "expected dark diagonal strike pixels");
}
