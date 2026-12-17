use std::sync::Arc;

use kurbo::{Point, Rect};
use rocx_layout::{GradientStop, RgbColor, ShadingPattern, ShadingPatternSpec};

use super::{
    build_linear_gradient_brush, build_ooxml_pattern_brush, build_radial_gradient_brush,
    build_tile_image_brush, build_vml_pattern_brush, build_wml_shading_pattern_brush,
    rasterize_linear_gradient, rasterize_ooxml_pattern, rasterize_radial_gradient,
    rasterize_tile_image, rasterize_vml_pattern_page, rasterize_wml_shading_pattern,
};
use crate::{PaintBrush, RasterImageData, Rgba8};

#[test]
fn native_brush_builders_eliminate_raster_caps_and_preserve_stops() {
    let big_rect = Rect::new(0.0, 0.0, 2400.0, 1600.0);
    let stops = [
        GradientStop {
            pos: 1.0,
            color: RgbColor::new(0, 0, 255),
            alpha: 0.5,
        },
        GradientStop {
            pos: 0.0,
            color: RgbColor::new(255, 0, 0),
            alpha: 1.0,
        },
    ];

    let lin = build_linear_gradient_brush(big_rect, 0.0, false, &stops).expect("linear");
    match lin {
        PaintBrush::LinearGradient {
            start, end, stops, ..
        } => {
            assert_eq!(start, Point::new(0.0, 800.0));
            assert_eq!(end, Point::new(2400.0, 800.0));
            assert_eq!(stops[0].color, Rgba8::rgb(255, 0, 0));
            assert_eq!(stops[1].color, Rgba8::rgba(0, 0, 255, 128));
        }
        other => panic!("expected linear gradient, got {other:?}"),
    }

    let rad = build_radial_gradient_brush(big_rect, 0.5, 0.5, &stops).expect("radial");
    assert!(matches!(rad, PaintBrush::RadialGradient { .. }));

    let pat = build_wml_shading_pattern_brush(
        ShadingPatternSpec {
            pattern: ShadingPattern::HorzStripe,
            fg_color: RgbColor::new(255, 0, 0),
        },
        Rgba8::rgb(255, 0, 0),
        Rgba8::rgb(0, 0, 255),
        Point::new(10.0, 20.0),
    );
    match pat {
        PaintBrush::Pattern {
            image,
            tile_width_pt,
            tile_height_pt,
            ..
        } => {
            assert_eq!((image.width_px, image.height_px), (8, 8));
            assert_eq!((tile_width_pt, tile_height_pt), (4.0, 4.0));
        }
        other => panic!("expected pattern brush, got {other:?}"),
    }

    let tile = Arc::new(RasterImageData {
        id: 77,
        width_px: 2,
        height_px: 2,
        rgba8: Arc::from([
            255, 255, 255, 255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255, 255,
        ]),
    });
    let vml_pat = build_vml_pattern_brush(
        &tile,
        Rgba8::rgb(200, 10, 10),
        Rgba8::rgb(10, 200, 10),
        Point::ZERO,
    )
    .expect("vml pattern");
    assert!(matches!(vml_pat, PaintBrush::Pattern { .. }));

    let img_pat = build_tile_image_brush(&tile, 0.75, Point::new(5.0, 6.0)).expect("tile");
    assert!(
        matches!(img_pat, PaintBrush::Pattern { opacity, .. } if (opacity - 0.75).abs() < 1e-6)
    );

    // Legacy raster fallback helpers remain deterministic and bounded.
    assert!(rasterize_linear_gradient(big_rect, 45.0, false, &stops, None).is_some());
    assert!(rasterize_radial_gradient(big_rect, 0.5, 0.5, &stops, None).is_some());
    assert!(rasterize_ooxml_pattern(big_rect, "horz", Rgba8::BLACK, Rgba8::WHITE, None).is_some());
    assert!(
        rasterize_wml_shading_pattern(
            big_rect,
            ShadingPatternSpec {
                pattern: ShadingPattern::DiagCross,
                fg_color: RgbColor::new(0, 0, 0),
            },
            Rgba8::BLACK,
            Rgba8::WHITE,
        )
        .is_some()
    );
    assert!(rasterize_vml_pattern_page(612.0, 792.0, &tile, Rgba8::BLACK, Rgba8::WHITE).is_some());
    assert!(rasterize_tile_image(big_rect, &tile, 1.0, None).is_some());
    let _ = build_ooxml_pattern_brush("pct50", Rgba8::BLACK, Rgba8::WHITE, Point::ZERO);
}

#[test]
fn all_54_preset_patterns_are_distinct_and_non_empty() {
    use std::collections::BTreeSet;

    assert_eq!(super::PRESET_PATTERN_NAMES.len(), 54);
    let mut tiles = BTreeSet::new();
    for name in super::PRESET_PATTERN_NAMES {
        assert!(super::is_supported_preset_pattern(name));
        let tile = super::pattern_tile_8x8(name);
        assert_ne!(tile, [0_u8; 8], "pattern `{name}` tile must not be blank");
        assert!(
            tiles.insert(tile),
            "pattern `{name}` collided with another preset tile: {tile:?}"
        );
        let brush = build_ooxml_pattern_brush(name, Rgba8::BLACK, Rgba8::WHITE, Point::ZERO);
        assert!(matches!(brush, PaintBrush::Pattern { .. }));
    }
    assert_eq!(tiles.len(), 54);
    assert!(!super::is_supported_preset_pattern("notARealPattern"));
}
