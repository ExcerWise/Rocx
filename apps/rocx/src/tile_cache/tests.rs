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
