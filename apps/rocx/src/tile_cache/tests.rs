use std::sync::Arc;

use gpui_kit::RenderImage;
use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::CommandId;
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_paint_ir::Rgba8;
use rocx_paint_ir::painter::PaintOptions;
use serde_json::json;

use super::{
    PagePaintCache, PlannerPageBounds, TileCache, TileConversionError, TileKey, plan_visible_tiles,
    rgba_to_bgra, rgba_to_bgra_in_place,
};

fn make_synthetic_render_image(width: u32, height: u32, fill: u8) -> (Arc<RenderImage>, usize) {
    let len = (width as usize) * (height as usize) * 4;
    let bytes = vec![fill; len];
    let buffer = image::RgbaImage::from_raw(width, height, bytes).expect("valid raw buffer");
    let frame = image::Frame::new(buffer);
    (Arc::new(RenderImage::new(vec![frame])), len)
}

mod tile_plan_visible;
mod visible_thumbnail_range;

#[test]
fn tile_cache_helpers_and_viewport_edge_cases_behave_deterministically() {
    use super::{
        effective_raster_scale, plan_visible_tiles_with_paint_cache, rgba_tile_into_render_image,
        rgba_tile_to_render_image, scale_key_milli, visible_page_indices_for_viewport,
    };

    assert_eq!(effective_raster_scale(f64::NAN, 1.0), 1.0);
    assert_eq!(effective_raster_scale(0.01, 1.0), 0.125);
    assert!(scale_key_milli(1.5) == 1500);

    let tile = rocx_render::RgbaTile {
        width_px: 2,
        height_px: 2,
        pixels: vec![
            10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 1, 2, 3, 255,
        ],
    };
    let img_borrowed = rgba_tile_to_render_image(&tile).expect("borrowed render image");
    let img_owned = rgba_tile_into_render_image(tile).expect("owned render image");
    assert_eq!(img_borrowed.as_bytes(0), img_owned.as_bytes(0));

    let bad_dim = rocx_render::RgbaTile {
        width_px: 0,
        height_px: 2,
        pixels: Vec::new(),
    };
    assert!(matches!(
        rgba_tile_to_render_image(&bad_dim),
        Err(TileConversionError::InvalidDimensions { .. })
    ));
    let bad_len = rocx_render::RgbaTile {
        width_px: 2,
        height_px: 2,
        pixels: vec![0; 4],
    };
    assert!(matches!(
        rgba_tile_into_render_image(bad_len),
        Err(TileConversionError::LengthMismatch { .. })
    ));

    let bounds = vec![
        PlannerPageBounds {
            page_index: 0,
            width_pt: 612.0,
            height_pt: 792.0,
            content_x_px: 0.0,
            content_y_px: 0.0,
            content_width_px: 612.0,
            content_height_px: 792.0,
            visible_y_min_pt: 0.0,
            visible_y_max_pt: 792.0,
        },
        PlannerPageBounds {
            page_index: 1,
            width_pt: 612.0,
            height_pt: 792.0,
            content_x_px: 0.0,
            content_y_px: 812.0,
            content_width_px: 612.0,
            content_height_px: 792.0,
            visible_y_min_pt: 0.0,
            visible_y_max_pt: 792.0,
        },
    ];
    assert!(visible_page_indices_for_viewport(&[], (0.0, 0.0, 800.0, 600.0), 1.0, 1.0).is_empty());
    assert!(
        visible_page_indices_for_viewport(&bounds, (0.0, 0.0, 0.0, 600.0), 1.0, 1.0).is_empty()
    );
    assert!(
        visible_page_indices_for_viewport(&bounds, (0.0, 0.0, 800.0, 600.0), f64::NAN, 1.0)
            .is_empty()
    );
    assert_eq!(
        visible_page_indices_for_viewport(&bounds, (0.0, 0.0, 800.0, 600.0), 1.0, 1.0),
        vec![0, 1]
    );

    let paint_cache = PagePaintCache::default();
    assert!(
        plan_visible_tiles_with_paint_cache(
            &bounds,
            &paint_cache,
            (0.0, 0.0, 0.0, 600.0),
            1.0,
            1.0
        )
        .is_empty()
    );
    assert!(
        plan_visible_tiles_with_paint_cache(
            &bounds,
            &paint_cache,
            (0.0, 0.0, 800.0, 600.0),
            1.0,
            1.0
        )
        .is_empty()
    );

    let cache = TileCache::default();
    assert!(cache.is_empty());
    assert_eq!(cache.len(), 0);
    assert_eq!(cache.current_bytes(), 0);
    assert!(cache.max_bytes() > 0);
}
