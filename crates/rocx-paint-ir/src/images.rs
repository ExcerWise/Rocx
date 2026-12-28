//! Bounded offline raster decoding and strict SVG-to-display-command translation.

use std::io::Cursor;
use std::sync::Arc;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilterType, PngEncoder};
use image::imageops::{FilterType as ResizeFilter, crop_imm, resize};
use image::{
    ExtendedColorType, ImageBuffer, ImageDecoder as _, ImageEncoder as _, ImageFormat, ImageReader,
    Limits, Rgba,
};
use rocx_contracts::{
    ArtisticImageEffect, EngineError, ImageColorMode, ImageCompressionFormat,
    ImageCompressionPreset, ImageEffectsSpec,
};
use rocx_layout::{
    CropRectFraction, MAX_IMAGE_ALLOC_BYTES, MAX_IMAGE_BYTES, MAX_IMAGE_DIMENSION_PX,
    MAX_SVG_BYTES, MAX_SVG_XML_NODES, is_jxl_signature,
};
use sha2::{Digest, Sha256};

use crate::{
    BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipPathCommand, DisplayCommand,
    MAX_BRUSH_STOPS, MAX_CUSTOM_DASH_ELEMENTS, MAX_PAINT_COORD_PT, MAX_PAINT_STROKE_WIDTH_PT,
    MAX_PATTERN_TILE_DIM_PT, PaintBrush, PaintError, PaintFillRule, PaintGradientStop,
    RasterImageData, Rgba8, StrokeCap, StrokeDash, StrokeJoin,
};

/// Hard cap on decoded raster pixels (single source of truth in `rocx-layout`).
pub use rocx_layout::MAX_RASTER_PIXELS;

/// Maximum nested group / sub-SVG recursion depth during `usvg` translation.
const MAX_SVG_WALK_DEPTH: usize = 64;

mod artistic_filter;
pub(crate) use self::artistic_filter::compute_raster_id;
use self::artistic_filter::{
    apply_artistic_filter, apply_bounded_blur, apply_pixel_color_mode, build_gamma_lut,
    decode_jxl_image, hsl_to_rgb, rgb_to_hsl, validate_raster_dimensions,
};
pub use self::artistic_filter::{
    decode_raster_image, decode_raster_image_scaled, hash_image_effects, scaled_raster_dimensions,
};

mod image_effects;
use self::image_effects::emit_svg_tree_fitted;
pub use self::image_effects::{
    apply_image_effects, compress_raster_image, translate_svg_intrinsic, translate_svg_to_commands,
};
pub(crate) use self::image_effects::{
    drawing_placement_transform, parse_svg_tree, translate_svg_tree_to_commands,
};

mod svg_stroke;
use self::svg_stroke::emit_usvg_group;

/// Configuration for [`compress_raster_image`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImageCompressionOptions {
    /// Target resolution in pixels per inch (`None` preserves existing pixel dimensions).
    pub target_ppi: Option<u16>,
    /// Target JPEG quality (`10..=100`, default `85`).
    pub jpeg_quality: u8,
    /// Optional target JPEG XL quality (`10..=100`; `100` encodes losslessly).
    /// When `None`, falls back to `jpeg_quality`.
    pub jxl_quality: Option<u8>,
    /// Output container format (`Auto` preserves PNG when transparent pixels exist).
    pub format: ImageCompressionFormat,
    /// Displayed box width on the page in typographic points (`0.0` skips PPI downsampling).
    pub display_width_pt: f64,
    /// Displayed box height on the page in typographic points (`0.0` skips PPI downsampling).
    pub display_height_pt: f64,
    /// Normalized `<a:srcRect>` crop fractions (`0.0..=1.0`).
    pub crop: CropRectFraction,
    /// When `true` and `crop` is non-zero, physically crops pixels so `<a:srcRect>` can be cleared.
    pub delete_cropped_areas: bool,
}

impl ImageCompressionOptions {
    /// Effective JPEG XL compression quality (`10..=100`, where `100` is lossless).
    #[must_use]
    pub const fn effective_jxl_quality(&self) -> u8 {
        match self.jxl_quality {
            Some(q) => q,
            None => self.jpeg_quality,
        }
    }
}

impl Default for ImageCompressionOptions {
    fn default() -> Self {
        Self {
            target_ppi: ImageCompressionPreset::Print220.target_ppi(),
            jpeg_quality: 85,
            jxl_quality: None,
            format: ImageCompressionFormat::Auto,
            display_width_pt: 0.0,
            display_height_pt: 0.0,
            crop: CropRectFraction::default(),
            delete_cropped_areas: false,
        }
    }
}

/// Output payload returned by [`compress_raster_image`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressedImageResult {
    /// Re-encoded compressed raster bytes.
    pub bytes: Vec<u8>,
    /// Output MIME type (`"image/jpeg"` or `"image/png"`).
    pub content_type: &'static str,
    /// Resulting pixel width.
    pub width_px: u32,
    /// Resulting pixel height.
    pub height_px: u32,
    /// Original input byte length.
    pub original_bytes: usize,
    /// Whether `<a:srcRect>` crop bounds were baked into `bytes`.
    pub crop_baked: bool,
}

type ClipLeafList = Vec<(kurbo::BezPath, PaintFillRule)>;
type ClipChildEntry = (ClipLeafList, Vec<ClipPathCommand>);

#[cfg(test)]
mod tests;
