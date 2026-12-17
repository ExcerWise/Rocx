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

/// Deterministically rasterizes a rectangular tile of `page` into straight RGBA8 pixels.
pub fn rasterize_page_tile(
    page: &PageDisplayList,
    req: &TileRequest,
    glyphs: &dyn GlyphOutlineProvider,
) -> Result<RgbaTile, RenderError> {
    let (width_u16, height_u16) = validate_request(page, req)?;

    let mut ctx = RenderContext::new(width_u16, height_u16);
    let base_transform =
        kurbo::Affine::translate((-f64::from(req.origin_px.0), -f64::from(req.origin_px.1)))
            * kurbo::Affine::scale(req.scale_factor);
    ctx.set_transform(base_transform);

    // Paint the explicit white page surface within the tile transform so page bounds remain
    // opaque white even before TargetInit::Clear handles regions outside page bounds.
    ctx.set_paint(peniko::Color::WHITE);
    ctx.fill_rect(&kurbo::Rect::new(0.0, 0.0, page.width_pt, page.height_pt));

    let tile_bounds_pt = compute_tile_bounds_pt(req);
    let mut session = RenderSession {
        root_ctx: &mut ctx,
        base_transform,
        tile_origin_px: req.origin_px,
        tile_width_px: width_u16,
        tile_height_px: height_u16,
        scale_factor: req.scale_factor,
        tile_bounds_pt,
        glyphs,
        current_local_transform: kurbo::Affine::IDENTITY,
        push_stack: Vec::new(),
        blur_layers: Vec::new(),
        pixmap_cache: BTreeMap::new(),
        glyph_outline_cache: BTreeMap::new(),
    };

    for cmd in &page.commands {
        session.replay_command(cmd)?;
    }
    session.pop_all_state();
    drop(session);

    ctx.flush();

    let mut pixmap = Pixmap::new(width_u16, height_u16);
    let mut resources = Resources::new();
    let settings = RasterizerSettings {
        target_init: TargetInit::Clear(peniko::Color::WHITE),
        ..Default::default()
    };
    ctx.render_with(&mut pixmap, &mut resources, settings);

    let pixels = pixmap.take_rgba8(peniko::ImageAlphaType::Alpha);
    Ok(RgbaTile {
        width_px: req.width_px,
        height_px: req.height_px,
        pixels,
    })
}

fn validate_request(page: &PageDisplayList, req: &TileRequest) -> Result<(u16, u16), RenderError> {
    let page_w = Points::new_finite(page.width_pt)
        .map_err(|err| RenderError::InvalidDimensions(err.to_string()))?
        .value();
    let page_h = Points::new_finite(page.height_pt)
        .map_err(|err| RenderError::InvalidDimensions(err.to_string()))?
        .value();
    if page_w <= 0.0 || page_h <= 0.0 {
        return Err(RenderError::InvalidDimensions(format!(
            "page dimensions must be positive: width_pt={}, height_pt={}",
            page.width_pt, page.height_pt
        )));
    }

    if !req.scale_factor.is_finite()
        || req.scale_factor <= 0.0
        || req.scale_factor > MAX_SCALE_FACTOR
    {
        return Err(RenderError::InvalidDimensions(format!(
            "scale_factor must be finite and in (0.0..={MAX_SCALE_FACTOR}]: {}",
            req.scale_factor
        )));
    }

    if req.width_px == 0 || req.height_px == 0 {
        return Err(RenderError::InvalidDimensions(format!(
            "tile dimensions must be non-zero: {}x{}",
            req.width_px, req.height_px
        )));
    }

    let pixel_count = u64::from(req.width_px) * u64::from(req.height_px);
    if pixel_count > MAX_TILE_PIXELS as u64 {
        return Err(RenderError::TileBudgetExceeded {
            width_px: req.width_px,
            height_px: req.height_px,
            max_pixels: MAX_TILE_PIXELS,
        });
    }

    let width_u16 = u16::try_from(req.width_px).map_err(|_| {
        RenderError::InvalidDimensions(format!(
            "tile width {} exceeds rasterizer u16 limit ({})",
            req.width_px,
            u16::MAX
        ))
    })?;
    let height_u16 = u16::try_from(req.height_px).map_err(|_| {
        RenderError::InvalidDimensions(format!(
            "tile height {} exceeds rasterizer u16 limit ({})",
            req.height_px,
            u16::MAX
        ))
    })?;

    Ok((width_u16, height_u16))
}

fn compute_tile_bounds_pt(req: &TileRequest) -> kurbo::Rect {
    let x0 = f64::from(req.origin_px.0) / req.scale_factor;
    let y0 = f64::from(req.origin_px.1) / req.scale_factor;
    let x1 = (f64::from(req.origin_px.0) + f64::from(req.width_px)) / req.scale_factor;
    let y1 = (f64::from(req.origin_px.1) + f64::from(req.height_px)) / req.scale_factor;
    kurbo::Rect::new(x0, y0, x1, y1)
}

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

impl RenderSession<'_> {
    fn active_ctx(&mut self) -> &mut RenderContext {
        self.blur_layers
            .last_mut()
            .map_or(&mut *self.root_ctx, |layer| &mut layer.ctx)
    }

    fn active_base_transform(&self) -> kurbo::Affine {
        self.blur_layers
            .last()
            .map_or(self.base_transform, |layer| layer.base_transform)
    }

    fn current_transform(&self) -> kurbo::Affine {
        self.active_base_transform() * self.current_local_transform
    }

    fn replay_command(&mut self, cmd: &DisplayCommand) -> Result<(), RenderError> {
        match cmd {
            DisplayCommand::FillRect { rect, color } => self.draw_fill_rect(*rect, *color),
            DisplayCommand::StrokeRect {
                rect,
                color,
                width_pt,
            } => self.draw_stroke_rect(*rect, *color, *width_pt),
            DisplayCommand::FillPath { path, color } => self.draw_fill_path(path, *color),
            DisplayCommand::FillPathBrush(fill) => return self.draw_fill_path_brush(fill),
            DisplayCommand::StrokePath {
                path,
                color,
                width_pt,
            } => self.draw_stroke_path(path, *color, *width_pt),
            DisplayCommand::StrokePathStyled {
                path,
                color,
                width_pt,
                dash,
            } => self.draw_stroke_path_styled(path, *color, f64::from(*width_pt), *dash),
            DisplayCommand::StrokePathBrush(stroke) => return self.draw_stroke_path_brush(stroke),
            DisplayCommand::DrawGlyphRun {
                font_key,
                size_pt,
                color,
                glyphs,
            } => self.draw_glyph_run(*font_key, *size_pt, *color, 0, glyphs),
            DisplayCommand::DrawGlyphRunStyled {
                font_key,
                size_pt,
                color,
                synthesis_flags,
                glyphs,
            } => self.draw_glyph_run(*font_key, *size_pt, *color, *synthesis_flags, glyphs),
            DisplayCommand::DrawGlyphRunVariable(run) => self.draw_glyph_run_variable(run),
            DisplayCommand::StrokeGlyphRun(run) => return self.draw_stroke_glyph_run(run),
            DisplayCommand::PushClip(rect) => self.push_clip(*rect),
            DisplayCommand::PushClipPath(clip) => self.push_clip_path(clip),
            DisplayCommand::PopClip => self.pop_clip(),
            DisplayCommand::PushTransform(affine) => self.push_transform(*affine),
            DisplayCommand::PopTransform => self.pop_transform(),
            DisplayCommand::PushOpacity(opacity) => self.push_opacity(*opacity),
            DisplayCommand::PopOpacity => self.pop_opacity(),
            DisplayCommand::PushLayer {
                blend_mode,
                opacity,
                blur_radius_pt,
            } => self.push_layer(*blend_mode, *opacity, *blur_radius_pt),
            DisplayCommand::PopLayer => self.pop_layer(),
            DisplayCommand::DrawImage {
                rect,
                image,
                opacity,
            } => return self.draw_image(*rect, image, *opacity),
            DisplayCommand::SpellSquiggle {
                start_x,
                end_x,
                baseline_y,
                color,
            } => self.draw_spell_squiggle(*start_x, *end_x, *baseline_y, *color),
        }
        Ok(())
    }

    fn can_cull_in_page_space(&self) -> bool {
        self.current_local_transform == kurbo::Affine::IDENTITY
    }

    fn intersects_tile(&self, rect: kurbo::Rect, pad: f64) -> bool {
        if !self.can_cull_in_page_space() {
            return true;
        }
        let b = self.tile_bounds_pt;
        let x0 = rect.x0.min(rect.x1);
        let x1 = rect.x0.max(rect.x1);
        let y0 = rect.y0.min(rect.y1);
        let y1 = rect.y0.max(rect.y1);
        x1 >= b.x0 - pad && x0 <= b.x1 + pad && y1 >= b.y0 - pad && y0 <= b.y1 + pad
    }

    fn draw_fill_rect(&mut self, rect: kurbo::Rect, color: Rgba8) {
        if !rect_is_finite(rect) || !self.intersects_tile(rect, 0.5) {
            return;
        }
        let ctx = self.active_ctx();
        ctx.set_paint(color.to_peniko());
        ctx.fill_rect(&rect);
    }

    fn draw_stroke_rect(&mut self, rect: kurbo::Rect, color: Rgba8, width_pt: f64) {
        if !rect_is_finite(rect)
            || !stroke_width_is_bounded(width_pt)
            || !self.intersects_tile(rect, width_pt * 0.5 + 1.0)
        {
            return;
        }
        let ctx = self.active_ctx();
        ctx.set_paint(color.to_peniko());
        ctx.set_stroke(kurbo::Stroke::new(width_pt).with_join(kurbo::Join::Miter));
        ctx.stroke_rect(&rect);
    }

    fn draw_fill_path(&mut self, path: &kurbo::BezPath, color: Rgba8) {
        if !is_renderable_path(path) || !self.intersects_tile(path.bounding_box(), 1.0) {
            return;
        }
        let ctx = self.active_ctx();
        ctx.set_fill_rule(peniko::Fill::NonZero);
        ctx.set_paint(color.to_peniko());
        ctx.fill_path(path);
    }

    fn draw_fill_path_brush(&mut self, fill: &BrushFillPath) -> Result<(), RenderError> {
        if !is_renderable_path(&fill.path) || !self.intersects_tile(fill.path.bounding_box(), 1.0) {
            return Ok(());
        }
        if !self.apply_paint_brush(&fill.brush)? {
            return Ok(());
        }
        let ctx = self.active_ctx();
        ctx.set_fill_rule(peniko_fill_rule(fill.fill_rule));
        ctx.fill_path(&fill.path);
        ctx.set_fill_rule(peniko::Fill::NonZero);
        ctx.reset_paint_transform();
        Ok(())
    }

    fn draw_stroke_path(&mut self, path: &kurbo::BezPath, color: Rgba8, width_pt: f64) {
        if !is_renderable_path(path)
            || !stroke_width_is_bounded(width_pt)
            || !self.intersects_tile(path.bounding_box(), width_pt * 0.5 + 1.0)
        {
            return;
        }
        let ctx = self.active_ctx();
        ctx.set_paint(color.to_peniko());
        ctx.set_stroke(kurbo::Stroke::new(width_pt));
        ctx.stroke_path(path);
    }

    fn draw_stroke_path_styled(
        &mut self,
        path: &kurbo::BezPath,
        color: Rgba8,
        width_pt: f64,
        dash: StrokeDash,
    ) {
        let pad = if dash == StrokeDash::Double {
            width_pt * 1.5 + 1.0
        } else {
            width_pt * 0.5 + 1.0
        };
        if !is_renderable_path(path)
            || !stroke_width_is_bounded(width_pt)
            || color.a == 0
            || !self.intersects_tile(path.bounding_box(), pad)
        {
            return;
        }
        let ctx = self.active_ctx();
        ctx.set_paint(color.to_peniko());
        if dash == StrokeDash::Double {
            let (sub_w, subpaths) = double_border_subpaths(path, width_pt);
            ctx.set_stroke(kurbo::Stroke::new(sub_w));
            for sub in &subpaths {
                ctx.stroke_path(sub);
            }
            return;
        }
        let mut stroke = kurbo::Stroke::new(width_pt);
        if let Some(intervals) = stroke_dash_intervals(dash, width_pt) {
            stroke = stroke.with_dashes(0.0, intervals);
        }
        ctx.set_stroke(stroke);
        ctx.stroke_path(path);
    }

    fn draw_stroke_path_brush(&mut self, stroke_cmd: &BrushStrokePath) -> Result<(), RenderError> {
        let Some(plan) = build_stroke_plan(&stroke_cmd.style) else {
            return Ok(());
        };
        let width_pt = f64::from(stroke_cmd.style.width_pt);
        let pad = if plan.is_double {
            width_pt * 1.5 + 1.0
        } else {
            width_pt * (f64::from(stroke_cmd.style.miter_limit).clamp(1.0, 100.0) * 0.5) + 1.0
        };
        if !is_renderable_path(&stroke_cmd.path)
            || !self.intersects_tile(stroke_cmd.path.bounding_box(), pad)
        {
            return Ok(());
        }
        if !self.apply_paint_brush(&stroke_cmd.style.brush)? {
            return Ok(());
        }
        let ctx = self.active_ctx();
        if plan.is_double {
            let (sub_w, subpaths) = double_border_subpaths(&stroke_cmd.path, width_pt);
            let mut sub_stroke = plan.stroke;
            sub_stroke.width = sub_w;
            ctx.set_stroke(sub_stroke);
            for sub in &subpaths {
                ctx.stroke_path(sub);
            }
        } else {
            ctx.set_stroke(plan.stroke);
            ctx.stroke_path(&stroke_cmd.path);
        }
        ctx.reset_paint_transform();
        Ok(())
    }

    fn draw_glyph_run(
        &mut self,
        font_key: u64,
        size_pt: f32,
        color: Rgba8,
        synthesis_flags: u8,
        glyphs: &[PositionedGlyph],
    ) {
        self.draw_glyph_run_inner(font_key, size_pt, color, synthesis_flags, &[], glyphs);
    }

    fn draw_glyph_run_variable(&mut self, run: &VariableGlyphRun) {
        self.draw_glyph_run_inner(
            run.font_key,
            run.size_pt,
            run.color,
            run.synthesis_flags,
            &run.variations,
            &run.glyphs,
        );
    }

    fn resolve_cached_glyph_outline(
        &mut self,
        font_key: u64,
        glyph_id: u32,
        size_pt: f32,
        synthesis_flags: u8,
        variations: &[(u32, f32)],
    ) -> Option<Arc<kurbo::BezPath>> {
        if !variations.is_empty() {
            return self
                .glyphs
                .glyph_outline_variable(font_key, glyph_id, size_pt, synthesis_flags, variations)
                .filter(is_renderable_path)
                .map(Arc::new);
        }
        let cache_key = (font_key, glyph_id, size_pt.to_bits(), synthesis_flags);
        if let Some(cached) = self.glyph_outline_cache.get(&cache_key) {
            return cached.clone();
        }
        let loaded = if synthesis_flags == 0 {
            self.glyphs.glyph_outline(font_key, glyph_id, size_pt)
        } else {
            self.glyphs
                .glyph_outline_styled(font_key, glyph_id, size_pt, synthesis_flags)
        }
        .filter(is_renderable_path)
        .map(Arc::new);
        if self.glyph_outline_cache.len() < MAX_TILE_GLYPH_OUTLINES {
            self.glyph_outline_cache.insert(cache_key, loaded.clone());
        }
        loaded
    }

    fn draw_glyph_run_inner(
        &mut self,
        font_key: u64,
        size_pt: f32,
        color: Rgba8,
        synthesis_flags: u8,
        variations: &[(u32, f32)],
        glyphs: &[PositionedGlyph],
    ) {
        let size_f64 = f64::from(size_pt);
        if !size_f64.is_finite() || size_pt <= 0.0 || size_f64 > MAX_COORD_PT || glyphs.is_empty() {
            return;
        }
        let active_transform = self.current_transform();
        let can_cull = self.can_cull_in_page_space();
        let cull_margin = size_f64.mul_add(2.0, 2.0);
        let min_x = self.tile_bounds_pt.x0 - cull_margin;
        let max_x = self.tile_bounds_pt.x1 + cull_margin;
        let min_y = self.tile_bounds_pt.y0 - cull_margin;
        let max_y = self.tile_bounds_pt.y1 + cull_margin;
        self.active_ctx().set_paint(color.to_peniko());

        for glyph in glyphs {
            let gx = f64::from(glyph.x);
            let gy = f64::from(glyph.y);
            if !coord_is_bounded(gx) || !coord_is_bounded(gy) {
                continue;
            }
            if can_cull && (gx < min_x || gx > max_x || gy < min_y || gy > max_y) {
                continue;
            }
            let Some(outline) = self.resolve_cached_glyph_outline(
                font_key,
                glyph.glyph_id,
                size_pt,
                synthesis_flags,
                variations,
            ) else {
                continue;
            };
            let glyph_transform = active_transform * kurbo::Affine::translate((gx, gy));
            let ctx = self.active_ctx();
            ctx.set_transform(glyph_transform);
            ctx.fill_path(&outline);
        }

        self.active_ctx().set_transform(active_transform);
    }

    fn draw_stroke_glyph_run(&mut self, run: &StrokedGlyphRun) -> Result<(), RenderError> {
        let size_f64 = f64::from(run.size_pt);
        if !size_f64.is_finite()
            || run.size_pt <= 0.0
            || size_f64 > MAX_COORD_PT
            || run.glyphs.is_empty()
        {
            return Ok(());
        }
        let Some(plan) = build_stroke_plan(&run.stroke) else {
            return Ok(());
        };
        if !self.apply_paint_brush(&run.stroke.brush)? {
            return Ok(());
        }
        let width_pt = f64::from(run.stroke.width_pt);
        let active_transform = self.current_transform();
        let can_cull = self.can_cull_in_page_space();
        let cull_margin = size_f64.mul_add(2.0, width_pt + 2.0);
        let min_x = self.tile_bounds_pt.x0 - cull_margin;
        let max_x = self.tile_bounds_pt.x1 + cull_margin;
        let min_y = self.tile_bounds_pt.y0 - cull_margin;
        let max_y = self.tile_bounds_pt.y1 + cull_margin;

        {
            let ctx = self.active_ctx();
            ctx.set_transform(active_transform);
            if !plan.is_double {
                ctx.set_stroke(plan.stroke.clone());
            }
        }

        for glyph in &run.glyphs {
            let gx = f64::from(glyph.x);
            let gy = f64::from(glyph.y);
            if !coord_is_bounded(gx) || !coord_is_bounded(gy) {
                continue;
            }
            if can_cull && (gx < min_x || gx > max_x || gy < min_y || gy > max_y) {
                continue;
            }
            let Some(outline) = self.resolve_cached_glyph_outline(
                run.font_key,
                glyph.glyph_id,
                run.size_pt,
                run.synthesis_flags,
                &run.variations,
            ) else {
                continue;
            };
            let mut positioned = (*outline).clone();
            positioned.apply_affine(kurbo::Affine::translate((gx, gy)));
            let ctx = self.active_ctx();
            if plan.is_double {
                let (sub_w, subpaths) = double_border_subpaths(&positioned, width_pt);
                let mut sub_stroke = plan.stroke.clone();
                sub_stroke.width = sub_w;
                ctx.set_stroke(sub_stroke);
                for sub in &subpaths {
                    ctx.stroke_path(sub);
                }
            } else {
                ctx.stroke_path(&positioned);
            }
        }

        self.active_ctx().reset_paint_transform();
        Ok(())
    }

    fn apply_paint_brush(&mut self, brush: &PaintBrush) -> Result<bool, RenderError> {
        match brush {
            PaintBrush::Solid(color) => {
                if color.a == 0 {
                    return Ok(false);
                }
                let ctx = self.active_ctx();
                ctx.set_paint(color.to_peniko());
                ctx.reset_paint_transform();
                Ok(true)
            }
            PaintBrush::LinearGradient {
                start,
                end,
                spread,
                stops,
                transform,
            } => Ok(self.apply_linear_gradient_brush(*start, *end, *spread, stops, *transform)),
            PaintBrush::RadialGradient {
                center0,
                radius0,
                center1,
                radius1,
                spread,
                stops,
                transform,
            } => Ok(self.apply_radial_gradient_brush(&RadialBrushSpec {
                center0: *center0,
                radius0: *radius0,
                center1: *center1,
                radius1: *radius1,
                spread: *spread,
                stops,
                transform: *transform,
            })),
            PaintBrush::Pattern {
                image,
                tile_width_pt,
                tile_height_pt,
                opacity,
                transform,
            } => self.apply_pattern_brush(image, *tile_width_pt, *tile_height_pt, *opacity, *transform),
        }
    }

    fn apply_linear_gradient_brush(
        &mut self,
        start: kurbo::Point,
        end: kurbo::Point,
        spread: BrushSpread,
        stops: &[PaintGradientStop],
        transform: kurbo::Affine,
    ) -> bool {
        if !point_is_finite(start) || !point_is_finite(end) || !affine_is_finite(transform) {
            return false;
        }
        let normalized = normalize_gradient_stops(stops);
        let Some(last) = normalized.last().copied() else {
            return false;
        };
        let ctx = self.active_ctx();
        if normalized.len() == 1 || start.distance(end) <= 1e-6 {
            ctx.set_paint(last.color);
            ctx.reset_paint_transform();
            return true;
        }
        let grad = peniko::Gradient::new_linear(start, end)
            .with_extend(peniko_extend(spread))
            .with_stops(normalized.as_slice());
        ctx.set_paint(grad);
        ctx.set_paint_transform(transform);
        true
    }

    fn apply_radial_gradient_brush(&mut self, spec: &RadialBrushSpec<'_>) -> bool {
        if !point_is_finite(spec.center0)
            || !point_is_finite(spec.center1)
            || !radius_is_bounded(spec.radius0)
            || !radius_is_bounded(spec.radius1)
            || !affine_is_finite(spec.transform)
        {
            return false;
        }
        let normalized = normalize_gradient_stops(spec.stops);
        let Some(last) = normalized.last().copied() else {
            return false;
        };
        let ctx = self.active_ctx();
        let degenerate = spec.center0.distance(spec.center1) <= 1e-6
            && f64::from((spec.radius1 - spec.radius0).abs()) <= 1e-6;
        if normalized.len() == 1 || degenerate {
            ctx.set_paint(last.color);
            ctx.reset_paint_transform();
            return true;
        }
        let grad = peniko::Gradient::new_two_point_radial(
            spec.center0,
            spec.radius0,
            spec.center1,
            spec.radius1,
        )
        .with_extend(peniko_extend(spec.spread))
        .with_stops(normalized.as_slice());
        ctx.set_paint(grad);
        ctx.set_paint_transform(spec.transform);
        true
    }

    fn apply_pattern_brush(
        &mut self,
        image: &Arc<RasterImageData>,
        tile_width_pt: f64,
        tile_height_pt: f64,
        opacity: f32,
        transform: kurbo::Affine,
    ) -> Result<bool, RenderError> {
        validate_raster_payload(image)?;
        let alpha = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            return Ok(false);
        };
        if alpha <= 0.0
            || !tile_dim_is_bounded(tile_width_pt)
            || !tile_dim_is_bounded(tile_height_pt)
            || !affine_is_finite(transform)
        {
            return Ok(false);
        }
        let pixmap = self.cached_pixmap(image)?;
        let img_paint = VelloImage {
            image: ImageSource::Pixmap(pixmap),
            sampler: peniko::ImageSampler::new()
                .with_extend(peniko::Extend::Repeat)
                .with_alpha(alpha),
        };
        let paint_xform = transform
            * kurbo::Affine::scale_non_uniform(
                tile_width_pt / f64::from(image.width_px),
                tile_height_pt / f64::from(image.height_px),
            );
        let ctx = self.active_ctx();
        ctx.set_paint(img_paint);
        ctx.set_paint_transform(paint_xform);
        Ok(true)
    }

    fn push_transform(&mut self, affine: kurbo::Affine) {
        if self.push_stack.len() >= MAX_STATE_DEPTH {
            return;
        }
        let coeffs = affine.as_coeffs();
        let prev = self.current_local_transform;
        let next = if coeffs.iter().all(|c| c.is_finite()) {
            prev * affine
        } else {
            prev
        };
        self.push_stack.push(RenderPushKind::Transform(prev));
        self.current_local_transform = next;
        let xform = self.current_transform();
        self.active_ctx().set_transform(xform);
    }

    fn pop_transform(&mut self) {
        if let Some(RenderPushKind::Transform(prev)) = self.push_stack.last().copied() {
            self.push_stack.pop();
            self.current_local_transform = prev;
            let xform = self.current_transform();
            self.active_ctx().set_transform(xform);
        }
    }

    fn push_opacity(&mut self, opacity: f32) {
        if self.push_stack.len() >= MAX_STATE_DEPTH {
            return;
        }
        let clamped = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        self.active_ctx().push_opacity_layer(clamped);
        self.push_stack.push(RenderPushKind::Opacity);
    }

    fn pop_opacity(&mut self) {
        if matches!(self.push_stack.last(), Some(RenderPushKind::Opacity)) {
            self.push_stack.pop();
            self.active_ctx().pop_layer();
        }
    }

    fn push_layer(&mut self, blend_mode: LayerBlendMode, opacity: f32, blur_radius_pt: f32) {
        if self.push_stack.len() >= MAX_STATE_DEPTH {
            return;
        }
        let alpha = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let radius_pt = if blur_radius_pt.is_finite() && blur_radius_pt > 0.0 {
            blur_radius_pt.min(MAX_LAYER_BLUR_RADIUS_PT)
        } else {
            0.0
        };
        if radius_pt > 0.0
            && self.blur_layers.len() < MAX_BLUR_LAYER_DEPTH
            && let Some(layer) = self.build_blur_layer_state(blend_mode, alpha, radius_pt)
        {
            self.tile_bounds_pt = compute_rect_bounds_pt(
                layer.origin_px,
                layer.width_px,
                layer.height_px,
                self.scale_factor,
            );
            self.blur_layers.push(layer);
            let xform = self.current_transform();
            self.active_ctx().set_transform(xform);
            self.push_stack.push(RenderPushKind::BlurLayer);
            return;
        }
        self.active_ctx()
            .push_layer(None, Some(peniko_blend_mode(blend_mode)), Some(alpha), None, None);
        self.push_stack.push(RenderPushKind::Layer);
    }

    fn build_blur_layer_state(
        &self,
        blend_mode: LayerBlendMode,
        opacity: f32,
        radius_pt: f32,
    ) -> Option<BlurLayerState> {
        let sigma_px = (f64::from(radius_pt) * self.scale_factor).min(f64::from(MAX_BLUR_PAD_PX));
        if sigma_px <= 0.25 {
            return None;
        }
        let requested_pad = (3.0 * sigma_px).ceil().min(f64::from(MAX_BLUR_PAD_PX)) as u32;
        let (base_origin, base_w, base_h) = self.blur_layers.last().map_or(
            (
                (
                    i64::from(self.tile_origin_px.0),
                    i64::from(self.tile_origin_px.1),
                ),
                u32::from(self.tile_width_px),
                u32::from(self.tile_height_px),
            ),
            |outer| {
                (
                    outer.origin_px,
                    u32::from(outer.width_px),
                    u32::from(outer.height_px),
                )
            },
        );
        let pad_px = bounded_blur_pad(base_w, base_h, requested_pad);
        let padded_w = u16::try_from(base_w.saturating_add(pad_px.saturating_mul(2))).ok()?;
        let padded_h = u16::try_from(base_h.saturating_add(pad_px.saturating_mul(2))).ok()?;
        let origin_x = base_origin.0 - i64::from(pad_px);
        let origin_y = base_origin.1 - i64::from(pad_px);
        let ctx = RenderContext::new(padded_w, padded_h);
        let base_transform =
            kurbo::Affine::translate((-(origin_x as f64), -(origin_y as f64)))
                * kurbo::Affine::scale(self.scale_factor);
        Some(BlurLayerState {
            ctx,
            base_transform,
            origin_px: (origin_x, origin_y),
            width_px: padded_w,
            height_px: padded_h,
            saved_tile_bounds_pt: self.tile_bounds_pt,
            blend_mode,
            opacity,
            sigma_px,
        })
    }

    fn pop_layer(&mut self) {
        match self.push_stack.last().copied() {
            Some(RenderPushKind::Layer) => {
                self.push_stack.pop();
                self.active_ctx().pop_layer();
            }
            Some(RenderPushKind::BlurLayer) => {
                self.push_stack.pop();
                self.finish_blur_layer();
            }
            _ => {}
        }
    }

    fn finish_blur_layer(&mut self) {
        let Some(mut layer) = self.blur_layers.pop() else {
            return;
        };
        self.tile_bounds_pt = layer.saved_tile_bounds_pt;
        layer.ctx.flush();
        let mut pixmap = Pixmap::new(layer.width_px, layer.height_px);
        let mut resources = Resources::new();
        let settings = RasterizerSettings {
            target_init: TargetInit::Clear(peniko::Color::TRANSPARENT),
            ..Default::default()
        };
        layer.ctx.render_with(&mut pixmap, &mut resources, settings);
        blur_pixmap_separable(&mut pixmap, layer.sigma_px);

        let parent_origin_px = self.blur_layers.last().map_or(
            (
                i64::from(self.tile_origin_px.0),
                i64::from(self.tile_origin_px.1),
            ),
            |outer| outer.origin_px,
        );
        let dx = (layer.origin_px.0 - parent_origin_px.0) as f64;
        let dy = (layer.origin_px.1 - parent_origin_px.1) as f64;
        let dest_rect = kurbo::Rect::new(
            dx,
            dy,
            dx + f64::from(layer.width_px),
            dy + f64::from(layer.height_px),
        );
        let restore_xform = self.current_transform();
        let parent_ctx = self.active_ctx();
        let needs_blend_layer = layer.blend_mode != LayerBlendMode::Normal || layer.opacity < 1.0;
        parent_ctx.set_transform(kurbo::Affine::IDENTITY);
        if needs_blend_layer {
            parent_ctx.push_layer(
                None,
                Some(peniko_blend_mode(layer.blend_mode)),
                Some(layer.opacity),
                None,
                None,
            );
        }
        let img_paint = VelloImage {
            image: ImageSource::Pixmap(Arc::new(pixmap)),
            sampler: peniko::ImageSampler::new().with_quality(peniko::ImageQuality::Low),
        };
        parent_ctx.set_paint(img_paint);
        parent_ctx.set_paint_transform(kurbo::Affine::translate((dx, dy)));
        parent_ctx.fill_rect(&dest_rect);
        parent_ctx.reset_paint_transform();
        if needs_blend_layer {
            parent_ctx.pop_layer();
        }
        parent_ctx.set_transform(restore_xform);
    }

    fn draw_image(
        &mut self,
        rect: kurbo::Rect,
        image: &Arc<RasterImageData>,
        opacity: f32,
    ) -> Result<(), RenderError> {
        validate_raster_payload(image)?;
        let alpha = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            return Ok(());
        };
        if alpha <= 0.0 || !rect_is_finite(rect) || rect.width() <= 0.0 || rect.height() <= 0.0 {
            return Ok(());
        }
        let pixmap = self.cached_pixmap(image)?;
        let img_paint = VelloImage {
            image: ImageSource::Pixmap(pixmap),
            sampler: peniko::ImageSampler::default().with_alpha(alpha),
        };
        let paint_xform = kurbo::Affine::translate((rect.x0, rect.y0))
            * kurbo::Affine::scale_non_uniform(
                rect.width() / f64::from(image.width_px),
                rect.height() / f64::from(image.height_px),
            );
        let ctx = self.active_ctx();
        ctx.set_paint(img_paint);
        ctx.set_paint_transform(paint_xform);
        ctx.fill_rect(&rect);
        ctx.reset_paint_transform();
        Ok(())
    }

    fn cached_pixmap(&mut self, image: &Arc<RasterImageData>) -> Result<Arc<Pixmap>, RenderError> {
        let (w, h, expected_len) = validate_raster_payload(image)?;
        if let Some(existing) = self.pixmap_cache.get(&image.id) {
            return Ok(Arc::clone(existing));
        }
        let mut owned = Vec::with_capacity(expected_len);
        owned.extend_from_slice(&image.rgba8);
        let pixmap = Arc::new(Pixmap::from_parts(
            owned,
            w,
            h,
            PixelMetadata {
                may_have_transparency: true,
                alpha_type: peniko::ImageAlphaType::Alpha,
            },
        ));
        if self.pixmap_cache.len() < MAX_CACHED_IMAGES {
            self.pixmap_cache.insert(image.id, Arc::clone(&pixmap));
        }
        Ok(pixmap)
    }

    fn push_clip(&mut self, rect: kurbo::Rect) {
        if self.push_stack.len() >= MAX_STATE_DEPTH {
            return;
        }
        // Keep clip depth balanced on malformed coordinates by clipping to an empty rectangle.
        let safe_rect = if rect_is_finite(rect) {
            rect
        } else {
            kurbo::Rect::ZERO
        };
        let ctx = self.active_ctx();
        ctx.set_fill_rule(peniko::Fill::NonZero);
        ctx.push_clip_rect(&safe_rect);
        self.push_stack.push(RenderPushKind::Clip);
    }

    fn push_clip_path(&mut self, clip: &ClipPathCommand) {
        if self.push_stack.len() >= MAX_STATE_DEPTH {
            return;
        }
        let ctx = self.active_ctx();
        if is_renderable_path(&clip.path) {
            ctx.set_fill_rule(peniko_fill_rule(clip.fill_rule));
            ctx.push_clip_path(&clip.path);
            ctx.set_fill_rule(peniko::Fill::NonZero);
        } else {
            ctx.push_clip_rect(&kurbo::Rect::ZERO);
        }
        self.push_stack.push(RenderPushKind::Clip);
    }

    fn pop_clip(&mut self) {
        if matches!(self.push_stack.last(), Some(RenderPushKind::Clip)) {
            self.push_stack.pop();
            self.active_ctx().pop_clip();
        }
    }

    fn pop_all_state(&mut self) {
        while let Some(kind) = self.push_stack.pop() {
            match kind {
                RenderPushKind::Clip => self.active_ctx().pop_clip(),
                RenderPushKind::Opacity | RenderPushKind::Layer => self.active_ctx().pop_layer(),
                RenderPushKind::BlurLayer => self.finish_blur_layer(),
                RenderPushKind::Transform(prev) => {
                    self.current_local_transform = prev;
                    let xform = self.current_transform();
                    self.active_ctx().set_transform(xform);
                }
            }
        }
        self.current_local_transform = kurbo::Affine::IDENTITY;
        self.root_ctx.set_transform(self.base_transform);
    }

    fn draw_spell_squiggle(&mut self, start_x: f64, end_x: f64, baseline_y: f64, color: Rgba8) {
        if !coord_is_bounded(start_x)
            || !coord_is_bounded(end_x)
            || !coord_is_bounded(baseline_y)
            || end_x <= start_x
        {
            return;
        }

        let Some(path) = build_squiggle_path(start_x, end_x, baseline_y, self.tile_bounds_pt)
        else {
            return;
        };

        let ctx = self.active_ctx();
        ctx.set_paint(color.to_peniko());
        ctx.set_stroke(kurbo::Stroke::new(SQUIGGLE_STROKE_WIDTH_PT));
        ctx.stroke_path(&path);
    }
}

fn build_squiggle_path(
    start_x: f64,
    end_x: f64,
    baseline_y: f64,
    tile_bounds_pt: kurbo::Rect,
) -> Option<kurbo::BezPath> {
    let y_mid = baseline_y + SQUIGGLE_BASELINE_OFFSET_PT;
    let y_margin = SQUIGGLE_AMPLITUDE_PT + SQUIGGLE_STROKE_WIDTH_PT;
    if y_mid + y_margin < tile_bounds_pt.y0 || y_mid - y_margin > tile_bounds_pt.y1 {
        return None;
    }

    let x_margin = SQUIGGLE_HALF_PERIOD_PT + SQUIGGLE_STROKE_WIDTH_PT;
    let vis_min_x = tile_bounds_pt.x0 - x_margin;
    let vis_max_x = tile_bounds_pt.x1 + x_margin;
    if end_x <= vis_min_x || start_x >= vis_max_x {
        return None;
    }

    let vis_start = start_x.max(vis_min_x);
    let vis_end = end_x.min(vis_max_x);
    let k_start_f = ((vis_start - start_x) / SQUIGGLE_HALF_PERIOD_PT)
        .floor()
        .max(0.0);
    let k_end_f = ((vis_end - start_x) / SQUIGGLE_HALF_PERIOD_PT)
        .ceil()
        .max(0.0);

    let mut path = kurbo::BezPath::new();
    let max_exact_step = (1_u64 << 50) as f64;
    if k_end_f > max_exact_step || (k_end_f - k_start_f) > MAX_SQUIGGLE_HALF_PERIODS {
        // Bound geometry allocation and avoid u64 saturation at extreme coordinates/zooms.
        path.move_to((vis_start, y_mid));
        path.line_to((vis_end, y_mid));
        return Some(path);
    }

    let k_start = k_start_f as u64;
    let k_end = k_end_f as u64;
    let first_x = start_x + k_start as f64 * SQUIGGLE_HALF_PERIOD_PT;
    if first_x >= end_x || k_end <= k_start {
        return None;
    }

    path.move_to((first_x, squiggle_y_at(k_start, y_mid)));

    for k in (k_start + 1)..=k_end {
        let prev_x = start_x + (k - 1) as f64 * SQUIGGLE_HALF_PERIOD_PT;
        let prev_y = squiggle_y_at(k - 1, y_mid);
        let next_x = start_x + k as f64 * SQUIGGLE_HALF_PERIOD_PT;
        let next_y = squiggle_y_at(k, y_mid);

        if next_x >= end_x {
            let t = ((end_x - prev_x) / SQUIGGLE_HALF_PERIOD_PT).clamp(0.0, 1.0);
            let y = prev_y + (next_y - prev_y) * t;
            path.line_to((end_x, y));
            break;
        }
        path.line_to((next_x, next_y));
    }

    Some(path)
}

fn squiggle_y_at(step_index: u64, y_mid: f64) -> f64 {
    if step_index == 0 {
        y_mid
    } else if step_index.is_multiple_of(2) {
        y_mid + SQUIGGLE_AMPLITUDE_PT
    } else {
        y_mid - SQUIGGLE_AMPLITUDE_PT
    }
}

fn validate_raster_payload(image: &RasterImageData) -> Result<(u16, u16, usize), RenderError> {
    if image.width_px == 0 || image.height_px == 0 {
        return Err(RenderError::InvalidDimensions(
            "raster image must have non-zero width and height".to_owned(),
        ));
    }
    if image.width_px > MAX_IMAGE_DIMENSION_PX || image.height_px > MAX_IMAGE_DIMENSION_PX {
        return Err(RenderError::ImageLimitExceeded(format!(
            "raster image dimensions {}x{} exceed max edge {MAX_IMAGE_DIMENSION_PX}",
            image.width_px, image.height_px
        )));
    }
    let pixels = u64::from(image.width_px).saturating_mul(u64::from(image.height_px));
    if pixels > MAX_RASTER_PIXELS {
        return Err(RenderError::ImageLimitExceeded(format!(
            "raster image pixel count {pixels} exceeds {MAX_RASTER_PIXELS}"
        )));
    }
    let w = u16::try_from(image.width_px).map_err(|_| {
        RenderError::ImageLimitExceeded(format!(
            "raster image width {} exceeds u16 limit",
            image.width_px
        ))
    })?;
    let h = u16::try_from(image.height_px).map_err(|_| {
        RenderError::ImageLimitExceeded(format!(
            "raster image height {} exceeds u16 limit",
            image.height_px
        ))
    })?;
    let expected_len = usize::from(w)
        .checked_mul(usize::from(h))
        .and_then(|p| p.checked_mul(4))
        .ok_or_else(|| {
            RenderError::ImageLimitExceeded("raster pixel buffer overflow".to_owned())
        })?;
    if image.rgba8.len() != expected_len {
        return Err(RenderError::InvalidDimensions(format!(
            "raster image RGBA8 length {} does not match {}x{} ({expected_len} bytes)",
            image.rgba8.len(),
            image.width_px,
            image.height_px
        )));
    }
    Ok((w, h, expected_len))
}

fn coord_is_bounded(value: f64) -> bool {
    value.is_finite() && value.abs() <= MAX_COORD_PT
}

fn stroke_width_is_bounded(width_pt: f64) -> bool {
    width_pt.is_finite() && width_pt > 0.0 && width_pt <= MAX_STROKE_WIDTH_PT
}

fn point_is_finite(pt: kurbo::Point) -> bool {
    coord_is_bounded(pt.x) && coord_is_bounded(pt.y)
}

fn rect_is_finite(rect: kurbo::Rect) -> bool {
    coord_is_bounded(rect.x0)
        && coord_is_bounded(rect.y0)
        && coord_is_bounded(rect.x1)
        && coord_is_bounded(rect.y1)
}

fn is_renderable_path(path: &kurbo::BezPath) -> bool {
    matches!(path.elements().first(), Some(kurbo::PathEl::MoveTo(_))) && path_is_finite(path)
}

fn path_is_finite(path: &kurbo::BezPath) -> bool {
    path.elements().iter().all(|el| match *el {
        kurbo::PathEl::MoveTo(p) | kurbo::PathEl::LineTo(p) => point_is_finite(p),
        kurbo::PathEl::QuadTo(c, p) => point_is_finite(c) && point_is_finite(p),
        kurbo::PathEl::CurveTo(c1, c2, p) => {
            point_is_finite(c1) && point_is_finite(c2) && point_is_finite(p)
        }
        kurbo::PathEl::ClosePath => true,
    })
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

fn affine_is_finite(affine: kurbo::Affine) -> bool {
    affine
        .as_coeffs()
        .iter()
        .all(|c| c.is_finite() && c.abs() <= MAX_COORD_PT)
}

fn radius_is_bounded(radius: f32) -> bool {
    let r = f64::from(radius);
    r.is_finite() && (0.0..=MAX_COORD_PT).contains(&r)
}

fn tile_dim_is_bounded(dim_pt: f64) -> bool {
    dim_pt.is_finite() && dim_pt > 0.0 && dim_pt <= MAX_PATTERN_TILE_DIM_PT
}

const fn peniko_fill_rule(rule: PaintFillRule) -> peniko::Fill {
    match rule {
        PaintFillRule::NonZero => peniko::Fill::NonZero,
        PaintFillRule::EvenOdd => peniko::Fill::EvenOdd,
    }
}

const fn peniko_extend(spread: BrushSpread) -> peniko::Extend {
    match spread {
        BrushSpread::Pad => peniko::Extend::Pad,
        BrushSpread::Repeat => peniko::Extend::Repeat,
        BrushSpread::Reflect => peniko::Extend::Reflect,
    }
}

fn peniko_blend_mode(mode: LayerBlendMode) -> peniko::BlendMode {
    let mix = match mode {
        LayerBlendMode::Normal => peniko::Mix::Normal,
        LayerBlendMode::Multiply => peniko::Mix::Multiply,
        LayerBlendMode::Screen => peniko::Mix::Screen,
        LayerBlendMode::Overlay => peniko::Mix::Overlay,
        LayerBlendMode::Darken => peniko::Mix::Darken,
        LayerBlendMode::Lighten => peniko::Mix::Lighten,
        LayerBlendMode::ColorDodge => peniko::Mix::ColorDodge,
        LayerBlendMode::ColorBurn => peniko::Mix::ColorBurn,
        LayerBlendMode::HardLight => peniko::Mix::HardLight,
        LayerBlendMode::SoftLight => peniko::Mix::SoftLight,
        LayerBlendMode::Difference => peniko::Mix::Difference,
        LayerBlendMode::Exclusion => peniko::Mix::Exclusion,
        LayerBlendMode::Hue => peniko::Mix::Hue,
        LayerBlendMode::Saturation => peniko::Mix::Saturation,
        LayerBlendMode::Color => peniko::Mix::Color,
        LayerBlendMode::Luminosity => peniko::Mix::Luminosity,
    };
    peniko::BlendMode::from(mix)
}

const fn peniko_cap(cap: StrokeCap) -> kurbo::Cap {
    match cap {
        StrokeCap::Butt => kurbo::Cap::Butt,
        StrokeCap::Round => kurbo::Cap::Round,
        StrokeCap::Square => kurbo::Cap::Square,
    }
}

const fn peniko_join(join: StrokeJoin) -> kurbo::Join {
    match join {
        StrokeJoin::Miter => kurbo::Join::Miter,
        StrokeJoin::Round => kurbo::Join::Round,
        StrokeJoin::Bevel => kurbo::Join::Bevel,
    }
}

fn normalize_gradient_stops(stops: &[PaintGradientStop]) -> Vec<peniko::ColorStop> {
    let mut out = Vec::with_capacity(stops.len().min(MAX_BRUSH_STOPS));
    for stop in stops.iter().take(MAX_BRUSH_STOPS) {
        if stop.offset.is_finite() {
            out.push((stop.offset.clamp(0.0, 1.0), stop.color.to_peniko()));
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.into_iter()
        .map(|(offset, color)| peniko::ColorStop::from((offset, color)))
        .collect()
}

struct StrokePlan {
    stroke: kurbo::Stroke,
    is_double: bool,
}

fn build_stroke_plan(style: &BrushStrokeStyle) -> Option<StrokePlan> {
    let width_pt = f64::from(style.width_pt);
    if !stroke_width_is_bounded(width_pt) {
        return None;
    }
    let miter = if style.miter_limit.is_finite() && style.miter_limit >= 1.0 {
        f64::from(style.miter_limit).min(1_000.0)
    } else {
        4.0
    };
    let mut stroke = kurbo::Stroke::new(width_pt)
        .with_caps(peniko_cap(style.cap))
        .with_join(peniko_join(style.join))
        .with_miter_limit(miter);

    if let Some((intervals, offset)) = &style.custom_dash {
        let mut clean = Vec::with_capacity(intervals.len().min(MAX_CUSTOM_DASH_ELEMENTS));
        let mut total = 0.0_f64;
        for &val in intervals.iter().take(MAX_CUSTOM_DASH_ELEMENTS) {
            let d = f64::from(val);
            if d.is_finite() && (0.0..=MAX_STROKE_WIDTH_PT).contains(&d) {
                clean.push(d);
                total += d;
            }
        }
        if !clean.is_empty() && total > 0.0 {
            let off = if offset.is_finite() {
                f64::from(*offset).clamp(-MAX_STROKE_WIDTH_PT, MAX_STROKE_WIDTH_PT)
            } else {
                0.0
            };
            stroke = stroke.with_dashes(off, clean);
        }
        return Some(StrokePlan {
            stroke,
            is_double: false,
        });
    }

    if style.dash == StrokeDash::Double {
        return Some(StrokePlan {
            stroke,
            is_double: true,
        });
    }
    if let Some(intervals) = stroke_dash_intervals(style.dash, width_pt) {
        stroke = stroke.with_dashes(0.0, intervals);
    }
    Some(StrokePlan {
        stroke,
        is_double: false,
    })
}

fn compute_rect_bounds_pt(
    origin_px: (i64, i64),
    width_px: u16,
    height_px: u16,
    scale_factor: f64,
) -> kurbo::Rect {
    let inv = 1.0 / scale_factor;
    let x0 = (origin_px.0 as f64) * inv;
    let y0 = (origin_px.1 as f64) * inv;
    let x1 = ((origin_px.0 + i64::from(width_px)) as f64) * inv;
    let y1 = ((origin_px.1 + i64::from(height_px)) as f64) * inv;
    kurbo::Rect::new(x0, y0, x1, y1)
}

fn bounded_blur_pad(base_w: u32, base_h: u32, requested_pad: u32) -> u32 {
    let mut lo = 0_u32;
    let mut hi = requested_pad.min(MAX_BLUR_PAD_PX);
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        let w = u64::from(base_w).saturating_add(u64::from(mid) * 2);
        let h = u64::from(base_h).saturating_add(u64::from(mid) * 2);
        let fits_u16 = w <= u64::from(u16::MAX) && h <= u64::from(u16::MAX);
        let fits_budget = w.saturating_mul(h) <= MAX_TILE_PIXELS as u64;
        if fits_u16 && fits_budget {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo
}

fn blur_pixmap_separable(pixmap: &mut Pixmap, sigma_px: f64) {
    let w = usize::from(pixmap.width());
    let h = usize::from(pixmap.height());
    if w == 0 || h == 0 || !sigma_px.is_finite() || sigma_px <= 0.25 {
        return;
    }
    let len = w.saturating_mul(h);
    let data = pixmap.data_mut();
    if data.len() != len {
        return;
    }
    let mut buf: Vec<[f32; 4]> = data
        .iter()
        .map(|px| [f32::from(px.r), f32::from(px.g), f32::from(px.b), f32::from(px.a)])
        .collect();
    let mut scratch = vec![[0.0_f32; 4]; len];

    if sigma_px <= EXACT_GAUSSIAN_SIGMA_THRESHOLD {
        let weights = gaussian_kernel_1d(sigma_px);
        convolve_gaussian_axis(&buf, &mut scratch, w, h, &weights, true);
        convolve_gaussian_axis(&scratch, &mut buf, w, h, &weights, false);
    } else {
        for radius in boxes_for_gauss(sigma_px) {
            if radius > 0 {
                box_blur_axis(&buf, &mut scratch, w, h, radius, true);
                box_blur_axis(&scratch, &mut buf, w, h, radius, false);
            }
        }
    }

    for (dst, src) in data.iter_mut().zip(buf.iter()) {
        let a = src[3].round().clamp(0.0, 255.0) as u8;
        let r = (src[0].round().clamp(0.0, 255.0) as u8).min(a);
        let g = (src[1].round().clamp(0.0, 255.0) as u8).min(a);
        let b = (src[2].round().clamp(0.0, 255.0) as u8).min(a);
        *dst = PremulRgba8 { r, g, b, a };
    }
}

fn gaussian_kernel_1d(sigma_px: f64) -> Vec<f32> {
    let radius = (sigma_px * 3.0).ceil().clamp(1.0, 36.0) as isize;
    let len = (radius * 2 + 1) as usize;
    let mut weights = Vec::with_capacity(len);
    let inv_two_sigma2 = 1.0 / (2.0 * sigma_px * sigma_px);
    let mut sum = 0.0_f64;
    for d in -radius..=radius {
        let w = (-(d as f64 * d as f64) * inv_two_sigma2).exp();
        sum += w;
        weights.push(w);
    }
    let norm = if sum > 0.0 { 1.0 / sum } else { 1.0 };
    weights.into_iter().map(|w| (w * norm) as f32).collect()
}

fn convolve_gaussian_axis(
    src: &[[f32; 4]],
    dst: &mut [[f32; 4]],
    w: usize,
    h: usize,
    weights: &[f32],
    horizontal: bool,
) {
    let radius = (weights.len() / 2) as isize;
    let (outer_len, line_len, step, outer_step) = if horizontal {
        (h, w, 1, w)
    } else {
        (w, h, w, 1)
    };
    let max_idx = (line_len - 1) as isize;
    for outer in 0..outer_len {
        let base = outer * outer_step;
        for i in 0..line_len {
            let mut acc = [0.0_f32; 4];
            for (k_idx, &weight) in weights.iter().enumerate() {
                let sample = (i as isize + k_idx as isize - radius).clamp(0, max_idx) as usize;
                let px = src[base + sample * step];
                acc[0] += px[0] * weight;
                acc[1] += px[1] * weight;
                acc[2] += px[2] * weight;
                acc[3] += px[3] * weight;
            }
            dst[base + i * step] = acc;
        }
    }
}

fn boxes_for_gauss(sigma: f64) -> [usize; 3] {
    let n = 3.0_f64;
    let w_ideal = ((12.0 * sigma * sigma / n) + 1.0).sqrt();
    let mut wl = w_ideal.floor() as usize;
    if wl.is_multiple_of(2) {
        wl = wl.saturating_sub(1);
    }
    let wl = wl.max(1);
    let wu = wl + 2;
    let m_ideal = (12.0 * sigma * sigma - n * (wl * wl) as f64 - 4.0 * n * wl as f64 - 3.0 * n)
        / (-4.0 * wl as f64 - 4.0);
    let m = m_ideal.round().clamp(0.0, n) as usize;
    let mut radii = [0_usize; 3];
    for (idx, radius) in radii.iter_mut().enumerate() {
        let width = if idx < m { wl } else { wu };
        *radius = (width.saturating_sub(1)) / 2;
    }
    radii
}

fn box_blur_axis(
    src: &[[f32; 4]],
    dst: &mut [[f32; 4]],
    w: usize,
    h: usize,
    radius: usize,
    horizontal: bool,
) {
    let (outer_len, line_len, step, outer_step) = if horizontal {
        (h, w, 1, w)
    } else {
        (w, h, w, 1)
    };
    let max_idx = (line_len - 1) as isize;
    let r = radius as isize;
    let inv = 1.0 / (2 * radius + 1) as f64;
    for outer in 0..outer_len {
        let base = outer * outer_step;
        let mut acc = [0.0_f64; 4];
        for k in -r..=r {
            let px = src[base + (k.clamp(0, max_idx) as usize) * step];
            for ch in 0..4 {
                acc[ch] += f64::from(px[ch]);
            }
        }
        dst[base] = [
            (acc[0] * inv) as f32,
            (acc[1] * inv) as f32,
            (acc[2] * inv) as f32,
            (acc[3] * inv) as f32,
        ];
        for i in 1..line_len {
            let rem = ((i as isize - 1 - r).clamp(0, max_idx) as usize) * step + base;
            let add = ((i as isize + r).clamp(0, max_idx) as usize) * step + base;
            for ch in 0..4 {
                acc[ch] += f64::from(src[add][ch]) - f64::from(src[rem][ch]);
            }
            dst[base + i * step] = [
                (acc[0] * inv) as f32,
                (acc[1] * inv) as f32,
                (acc[2] * inv) as f32,
                (acc[3] * inv) as f32,
            ];
        }
    }
}

#[cfg(test)]
mod tests;
