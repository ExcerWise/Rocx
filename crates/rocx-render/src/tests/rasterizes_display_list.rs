use super::*;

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
