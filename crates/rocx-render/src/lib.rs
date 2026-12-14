#![forbid(unsafe_code)]

//! Layer 3 pure-CPU deterministic HiDPI page-tile rasterizer backed by `vello_cpu`.

use std::collections::BTreeMap;
use std::sync::Arc;

use rocx_contracts::{EngineError, FontVariationCoord, Points};
use rocx_fonts::{FontKey, FontRegistry};
use rocx_paint_ir::kurbo::Shape as _;
use rocx_paint_ir::{
    DisplayCommand, MAX_IMAGE_DIMENSION_PX, MAX_RASTER_PIXELS, PageDisplayList, PositionedGlyph,
    RasterImageData, Rgba8, StrokeDash, VariableGlyphRun, double_border_subpaths, kurbo, peniko,
    stroke_dash_intervals, unpack_synthesis_flags,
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
        ctx: &mut ctx,
        base_transform,
        tile_bounds_pt,
        glyphs,
        current_local_transform: kurbo::Affine::IDENTITY,
        push_stack: Vec::new(),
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
    Transform(kurbo::Affine),
}

/// Maximum distinct glyph outlines retained per rasterized tile cache.
const MAX_TILE_GLYPH_OUTLINES: usize = 4_096;

struct RenderSession<'a> {
    ctx: &'a mut RenderContext,
    base_transform: kurbo::Affine,
    tile_bounds_pt: kurbo::Rect,
    glyphs: &'a dyn GlyphOutlineProvider,
    current_local_transform: kurbo::Affine,
    push_stack: Vec<RenderPushKind>,
    pixmap_cache: BTreeMap<u64, Arc<Pixmap>>,
    glyph_outline_cache: BTreeMap<(u64, u32, u32, u8), Option<Arc<kurbo::BezPath>>>,
}

impl Drop for RenderSession<'_> {
    fn drop(&mut self) {
        self.pop_all_state();
    }
}

impl RenderSession<'_> {
    fn current_transform(&self) -> kurbo::Affine {
        self.base_transform * self.current_local_transform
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
            DisplayCommand::PushClip(rect) => self.push_clip(*rect),
            DisplayCommand::PopClip => self.pop_clip(),
            DisplayCommand::PushTransform(affine) => self.push_transform(*affine),
            DisplayCommand::PopTransform => self.pop_transform(),
            DisplayCommand::PushOpacity(opacity) => self.push_opacity(*opacity),
            DisplayCommand::PopOpacity => self.pop_opacity(),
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
        self.ctx.set_paint(color.to_peniko());
        self.ctx.fill_rect(&rect);
    }

    fn draw_stroke_rect(&mut self, rect: kurbo::Rect, color: Rgba8, width_pt: f64) {
        if !rect_is_finite(rect)
            || !stroke_width_is_bounded(width_pt)
            || !self.intersects_tile(rect, width_pt * 0.5 + 1.0)
        {
            return;
        }
        self.ctx.set_paint(color.to_peniko());
        self.ctx
            .set_stroke(kurbo::Stroke::new(width_pt).with_join(kurbo::Join::Miter));
        self.ctx.stroke_rect(&rect);
    }

    fn draw_fill_path(&mut self, path: &kurbo::BezPath, color: Rgba8) {
        if !is_renderable_path(path) || !self.intersects_tile(path.bounding_box(), 1.0) {
            return;
        }
        self.ctx.set_paint(color.to_peniko());
        self.ctx.fill_path(path);
    }

    fn draw_stroke_path(&mut self, path: &kurbo::BezPath, color: Rgba8, width_pt: f64) {
        if !is_renderable_path(path)
            || !stroke_width_is_bounded(width_pt)
            || !self.intersects_tile(path.bounding_box(), width_pt * 0.5 + 1.0)
        {
            return;
        }
        self.ctx.set_paint(color.to_peniko());
        self.ctx.set_stroke(kurbo::Stroke::new(width_pt));
        self.ctx.stroke_path(path);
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
        self.ctx.set_paint(color.to_peniko());
        if dash == StrokeDash::Double {
            let (sub_w, subpaths) = double_border_subpaths(path, width_pt);
            self.ctx.set_stroke(kurbo::Stroke::new(sub_w));
            for sub in &subpaths {
                self.ctx.stroke_path(sub);
            }
            return;
        }
        let mut stroke = kurbo::Stroke::new(width_pt);
        if let Some(intervals) = stroke_dash_intervals(dash, width_pt) {
            stroke = stroke.with_dashes(0.0, intervals);
        }
        self.ctx.set_stroke(stroke);
        self.ctx.stroke_path(path);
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
        self.ctx.set_paint(color.to_peniko());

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
            self.ctx.set_transform(glyph_transform);
            self.ctx.fill_path(&outline);
        }

        self.ctx.set_transform(active_transform);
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
        self.ctx.set_transform(self.current_transform());
    }

    fn pop_transform(&mut self) {
        if let Some(RenderPushKind::Transform(prev)) = self.push_stack.last().copied() {
            self.push_stack.pop();
            self.current_local_transform = prev;
            self.ctx.set_transform(self.current_transform());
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
        self.ctx.push_opacity_layer(clamped);
        self.push_stack.push(RenderPushKind::Opacity);
    }

    fn pop_opacity(&mut self) {
        if matches!(self.push_stack.last(), Some(RenderPushKind::Opacity)) {
            self.push_stack.pop();
            self.ctx.pop_layer();
        }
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
        self.ctx.set_paint(img_paint);
        self.ctx.set_paint_transform(paint_xform);
        self.ctx.fill_rect(&rect);
        self.ctx.reset_paint_transform();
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
        self.ctx.push_clip_rect(&safe_rect);
        self.push_stack.push(RenderPushKind::Clip);
    }

    fn pop_clip(&mut self) {
        if matches!(self.push_stack.last(), Some(RenderPushKind::Clip)) {
            self.push_stack.pop();
            self.ctx.pop_clip();
        }
    }

    fn pop_all_state(&mut self) {
        while let Some(kind) = self.push_stack.pop() {
            match kind {
                RenderPushKind::Clip => self.ctx.pop_clip(),
                RenderPushKind::Opacity => self.ctx.pop_layer(),
                RenderPushKind::Transform(prev) => {
                    self.current_local_transform = prev;
                }
            }
        }
        self.current_local_transform = kurbo::Affine::IDENTITY;
        self.ctx.set_transform(self.base_transform);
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

        self.ctx.set_paint(color.to_peniko());
        self.ctx
            .set_stroke(kurbo::Stroke::new(SQUIGGLE_STROKE_WIDTH_PT));
        self.ctx.stroke_path(&path);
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rocx_contracts::EngineError;
    use rocx_paint_ir::{
        DisplayCommand, MAX_IMAGE_DIMENSION_PX, PageDisplayList, PositionedGlyph, RasterImageData,
        Rgba8, kurbo,
    };

    use super::{
        GlyphOutlineProvider, MAX_COORD_PT, MAX_STROKE_WIDTH_PT, MAX_TILE_PIXELS,
        NoopGlyphProvider, RenderError, RgbaTile, TileRequest, build_squiggle_path,
        compute_tile_bounds_pt, rasterize_page_tile,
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

        let margin_limit_px =
            (all_layout.pages[0].content_rect.x0.floor() as usize).saturating_sub(2);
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
}
