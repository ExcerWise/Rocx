#![forbid(unsafe_code)]

//! Layer 3 pure-CPU deterministic HiDPI page-tile rasterizer backed by `vello_cpu`.

use std::collections::BTreeMap;
use std::sync::Arc;

use rocx_contracts::{EngineError, FontVariationCoord, Points};
use rocx_fonts::{FontKey, FontRegistry};
use rocx_paint_ir::kurbo::Shape as _;
use rocx_paint_ir::peniko::color::PremulRgba8;
use rocx_paint_ir::{
    BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipPathCommand, DisplayCommand,
    LayerBlendMode, MAX_BRUSH_STOPS, MAX_CUSTOM_DASH_ELEMENTS, MAX_IMAGE_DIMENSION_PX,
    MAX_LAYER_BLUR_RADIUS_PT, MAX_PATTERN_TILE_DIM_PT, MAX_RASTER_PIXELS, PageDisplayList,
    PaintBrush, PaintFillRule, PaintGradientStop, PositionedGlyph, RasterImageData, Rgba8,
    StrokeCap, StrokeDash, StrokeJoin, StrokedGlyphRun, VariableGlyphRun, double_border_subpaths,
    kurbo, peniko, stroke_dash_intervals, unpack_synthesis_flags,
};
use thiserror::Error;
use vello_cpu::{
    Image as VelloImage, ImageSource, PixelMetadata, Pixmap, RasterizerSettings, RenderContext,
    Resources, TargetInit,
};

/// Maximum pixels allowed per rasterized tile (`4096 x 4096`).
pub const MAX_TILE_PIXELS: usize = 16_777_216;

/// Maximum permitted HiDPI scale factor (`(0.0..=8.0]`).
pub const MAX_SCALE_FACTOR: f64 = 8.0;

/// Maximum permitted absolute drawing coordinate in points before rasterization.
pub const MAX_COORD_PT: f64 = 1_000_000.0;

/// Maximum permitted stroke width in points before rasterization.
pub const MAX_STROKE_WIDTH_PT: f64 = 10_000.0;

/// Maximum distinct raster images retained in per-tile render cache.
const MAX_CACHED_IMAGES: usize = 1_024;

/// Maximum nesting depth for blurred offscreen layers.
const MAX_BLUR_LAYER_DEPTH: usize = 8;

/// Maximum per-edge pixel padding allocated around a tile for Gaussian blur.
const MAX_BLUR_PAD_PX: u32 = 384;

/// Standard deviation cutoff (in pixels) above which separable 3-pass box blur approximates Gaussian.
const EXACT_GAUSSIAN_SIGMA_THRESHOLD: f64 = 12.0;

const SQUIGGLE_HALF_PERIOD_PT: f64 = 2.0;
const SQUIGGLE_AMPLITUDE_PT: f64 = 1.0;
const SQUIGGLE_BASELINE_OFFSET_PT: f64 = 1.5;
const SQUIGGLE_STROKE_WIDTH_PT: f64 = 0.85;
const MAX_SQUIGGLE_HALF_PERIODS: f64 = 16_384.0;

/// Errors returned by [`rasterize_page_tile`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RenderError {
    /// Tile dimensions, page dimensions, or scale factor were invalid or non-finite.
    #[error("invalid render dimensions: {0}")]
    InvalidDimensions(String),
    /// Requested tile pixel area exceeds [`MAX_TILE_PIXELS`].
    #[error("tile budget exceeded for {width_px}x{height_px} (max {max_pixels} pixels)")]
    TileBudgetExceeded {
        /// Requested tile width in pixels.
        width_px: u32,
        /// Requested tile height in pixels.
        height_px: u32,
        /// Maximum permitted pixel count per tile.
        max_pixels: usize,
    },
    /// Embedded raster image payload exceeded dimension or pixel limits.
    #[error("raster image limit exceeded: {0}")]
    ImageLimitExceeded(String),
}

impl From<RenderError> for EngineError {
    fn from(err: RenderError) -> Self {
        match err {
            RenderError::InvalidDimensions(msg) => Self::InvalidDimension(msg),
            RenderError::TileBudgetExceeded { .. } | RenderError::ImageLimitExceeded(_) => {
                Self::ResourceLimitExceeded(err.to_string())
            }
        }
    }
}

/// Request describing a single rectangular HiDPI raster tile in scaled page space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TileRequest {
    /// HiDPI scale factor in `(0.0..=8.0]` (`1.0` = 1 pixel per typographic point).
    pub scale_factor: f64,
    /// Top-left pixel origin of the tile in scaled page space.
    pub origin_px: (u32, u32),
    /// Tile width in pixels.
    pub width_px: u32,
    /// Tile height in pixels.
    pub height_px: u32,
}

/// Rasterized page tile containing straight (non-premultiplied) RGBA8 pixel bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaTile {
    /// Tile width in pixels.
    pub width_px: u32,
    /// Tile height in pixels.
    pub height_px: u32,
    /// Row-major straight RGBA8 bytes (`[r, g, b, a]`, `width_px * height_px * 4` bytes).
    pub pixels: Vec<u8>,
}

impl RgbaTile {
    /// Computes a deterministic fixed-seed 64-bit hash over dimensions and straight RGBA8 pixels.
    #[must_use]
    pub fn pixel_hash(&self) -> u64 {
        const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
        const FNV_PRIME: u64 = 0x0100_0000_01b3;

        let mut hash = FNV_OFFSET_BASIS;
        let mut mix_bytes = |bytes: &[u8]| {
            for &byte in bytes {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(FNV_PRIME);
            }
        };

        mix_bytes(&self.width_px.to_le_bytes());
        mix_bytes(&self.height_px.to_le_bytes());
        mix_bytes(&(self.pixels.len() as u64).to_le_bytes());
        mix_bytes(&self.pixels);

        // SplitMix64 finalizer for strong avalanche across similar tiles.
        let mut z = hash;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

/// Supplies vector glyph outlines in unpositioned local point coordinates.
pub trait GlyphOutlineProvider {
    /// Returns the outline path for `glyph_id` in `font_key` at `size_pt`, or `None` if missing.
    fn glyph_outline(&self, font_key: u64, glyph_id: u32, size_pt: f32) -> Option<kurbo::BezPath>;

    /// Returns a styled glyph outline honoring faux bold/italic synthesis flags (`SYNTHESIS_*`).
    fn glyph_outline_styled(
        &self,
        font_key: u64,
        glyph_id: u32,
        size_pt: f32,
        synthesis_flags: u8,
    ) -> Option<kurbo::BezPath> {
        let _ = synthesis_flags;
        self.glyph_outline(font_key, glyph_id, size_pt)
    }

    /// Returns a styled glyph outline instantiated at variable-font axis coordinates
    /// (`(u32::from_be_bytes(tag), value)`).
    fn glyph_outline_variable(
        &self,
        font_key: u64,
        glyph_id: u32,
        size_pt: f32,
        synthesis_flags: u8,
        variations: &[(u32, f32)],
    ) -> Option<kurbo::BezPath> {
        let _ = variations;
        self.glyph_outline_styled(font_key, glyph_id, size_pt, synthesis_flags)
    }
}

/// [`GlyphOutlineProvider`] backed by [`rocx_fonts::FontRegistry`] with faux bold/italic synthesis.
pub struct FontRegistryGlyphProvider<'a>(pub &'a FontRegistry);

impl GlyphOutlineProvider for FontRegistryGlyphProvider<'_> {
    fn glyph_outline(&self, font_key: u64, glyph_id: u32, size_pt: f32) -> Option<kurbo::BezPath> {
        self.0.glyph_outline(FontKey(font_key), glyph_id, size_pt)
    }

    fn glyph_outline_styled(
        &self,
        font_key: u64,
        glyph_id: u32,
        size_pt: f32,
        synthesis_flags: u8,
    ) -> Option<kurbo::BezPath> {
        self.0.glyph_outline_styled(
            FontKey(font_key),
            glyph_id,
            size_pt,
            unpack_synthesis_flags(synthesis_flags),
        )
    }

    fn glyph_outline_variable(
        &self,
        font_key: u64,
        glyph_id: u32,
        size_pt: f32,
        synthesis_flags: u8,
        variations: &[(u32, f32)],
    ) -> Option<kurbo::BezPath> {
        let coords: Vec<FontVariationCoord> = variations
            .iter()
            .filter_map(|&(tag, value)| FontVariationCoord::new(tag.to_be_bytes(), value).ok())
            .collect();
        self.0.glyph_outline_styled_with_variations(
            FontKey(font_key),
            glyph_id,
            size_pt,
            unpack_synthesis_flags(synthesis_flags),
            &coords,
        )
    }
}

/// Empty [`GlyphOutlineProvider`] that yields `None` for all glyphs.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopGlyphProvider;

impl GlyphOutlineProvider for NoopGlyphProvider {
    fn glyph_outline(
        &self,
        _font_key: u64,
        _glyph_id: u32,
        _size_pt: f32,
    ) -> Option<kurbo::BezPath> {
        None
    }
}

mod stroke_glyph;

mod squiggle_path;
#[cfg(test)]
use self::squiggle_path::compute_tile_bounds_pt;
pub use self::squiggle_path::rasterize_page_tile;
use self::squiggle_path::{
    affine_is_finite, blur_pixmap_separable, bounded_blur_pad, build_squiggle_path,
    build_stroke_plan, compute_rect_bounds_pt, coord_is_bounded, is_renderable_path,
    normalize_gradient_stops, peniko_blend_mode, peniko_extend, peniko_fill_rule, point_is_finite,
    radius_is_bounded, rect_is_finite, stroke_width_is_bounded, tile_dim_is_bounded,
    validate_raster_payload,
};

const MAX_STATE_DEPTH: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq)]
enum RenderPushKind {
    Clip,
    Opacity,
    Layer,
    BlurLayer,
    Transform(kurbo::Affine),
}

struct BlurLayerState {
    ctx: RenderContext,
    base_transform: kurbo::Affine,
    origin_px: (i64, i64),
    width_px: u16,
    height_px: u16,
    saved_tile_bounds_pt: kurbo::Rect,
    blend_mode: LayerBlendMode,
    opacity: f32,
    sigma_px: f64,
}

/// Maximum distinct glyph outlines retained per rasterized tile cache.
const MAX_TILE_GLYPH_OUTLINES: usize = 4_096;

struct RenderSession<'a> {
    root_ctx: &'a mut RenderContext,
    base_transform: kurbo::Affine,
    tile_origin_px: (u32, u32),
    tile_width_px: u16,
    tile_height_px: u16,
    scale_factor: f64,
    tile_bounds_pt: kurbo::Rect,
    glyphs: &'a dyn GlyphOutlineProvider,
    current_local_transform: kurbo::Affine,
    push_stack: Vec<RenderPushKind>,
    blur_layers: Vec<BlurLayerState>,
    pixmap_cache: BTreeMap<u64, Arc<Pixmap>>,
    glyph_outline_cache: BTreeMap<(u64, u32, u32, u8), Option<Arc<kurbo::BezPath>>>,
}

impl Drop for RenderSession<'_> {
    fn drop(&mut self) {
        self.pop_all_state();
    }
}

struct RadialBrushSpec<'a> {
    center0: kurbo::Point,
    radius0: f32,
    center1: kurbo::Point,
    radius1: f32,
    spread: BrushSpread,
    stops: &'a [PaintGradientStop],
    transform: kurbo::Affine,
}

struct StrokePlan {
    stroke: kurbo::Stroke,
    is_double: bool,
}

#[cfg(test)]
mod tests;
