use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use kurbo::{Affine, BezPath, Join, PathEl, Shape, Stroke, StrokeOpts};
use rocx_contracts::FontVariationCoord;
use sha2::{Digest, Sha256};
use unicode_script::Script;

use crate::FontError;
use crate::limits::{DEFAULT_SHAPE_CACHE_CAPACITY, MAX_SHAPE_CACHE_TEXT_BYTES};
use crate::math_metrics::{MathFontMetrics, MathStretchAxis, MathStretchedGlyph};
use crate::metrics::word_line_metrics_override;
use crate::registry::{FontKey, FontRegistry, FontResolveQuery, FontWeight};
use crate::script::FontFallbackSpec;
use crate::shaper::{
    GlyphSynthesis, ShapedRun, ShapingOptions, compute_line_metrics_from_meta, shape_run,
};

const OBLIQUE_SLANT_DEG: f64 = 12.0;
const FAUX_BOLD_STROKE_RATIO: f64 = 0.035;
const QUANTIZE_SCALE: f64 = 1_000_000.0;

/// UI-free text measurement and shaping contract consumed by Layer 2 layout.
pub trait TextMeasurer: Send + Sync {
    /// Shapes `text` with the supplied font fallback spec, direction, script, and shaping options.
    fn shape_text(
        &self,
        text: &str,
        font_spec: &FontFallbackSpec<'_>,
        is_rtl: bool,
        script: Script,
        opts: &ShapingOptions,
    ) -> Result<ShapedRun, FontError>;

    /// Returns Word-calibrated `(ascent_pt, descent_pt, line_gap_pt)` in typographic points.
    fn font_line_metrics(&self, family: &str, size_pt: f64, bold: bool) -> (f64, f64, f64);

    /// Returns the advance width of an ASCII space `' '` in `family` at `size_pt`.
    fn space_width_pt(&self, family: &str, size_pt: f64) -> f64;

    /// Returns true if the resolved font for `ch` substitutes a distinct vertical form under OpenType `vert`.
    fn supports_vert_subst(
        &self,
        ch: char,
        font_spec: &FontFallbackSpec<'_>,
        script: Script,
        opts: &ShapingOptions,
    ) -> bool {
        let mut utf8 = [0u8; 4];
        let text = ch.encode_utf8(&mut utf8);
        let horz_opts = ShapingOptions {
            vertical: false,
            use_vrt2: false,
            optional_ligatures: false,
            kerning_min_pt: None,
            ..*opts
        };
        let vert_opts = ShapingOptions {
            vertical: true,
            use_vrt2: false,
            ..horz_opts
        };
        let Ok(horz) = self.shape_text(text, font_spec, false, script, &horz_opts) else {
            return false;
        };
        let Ok(vert) = self.shape_text(text, font_spec, false, script, &vert_opts) else {
            return false;
        };
        horz.glyphs.len() == 1
            && vert.glyphs.len() == 1
            && vert.glyphs[0].glyph_id != 0
            && vert.glyphs[0].glyph_id != horz.glyphs[0].glyph_id
    }

    /// Returns scaled OpenType `MATH` constants for `font_spec` at `size_pt` (or heuristic fallback).
    fn math_metrics(&self, font_spec: &FontFallbackSpec<'_>, size_pt: f64) -> MathFontMetrics {
        let _ = font_spec;
        MathFontMetrics::heuristic(size_pt)
    }

    /// Looks up a stretched OpenType `MATH` size variant or piecewise glyph assembly for `ch`.
    fn stretch_math_glyph(
        &self,
        font_key: FontKey,
        ch: char,
        axis: MathStretchAxis,
        size_pt: f64,
        target_extent_pt: f64,
    ) -> Option<MathStretchedGlyph> {
        let _ = (font_key, ch, axis, size_pt, target_extent_pt);
        None
    }

    /// Returns the OpenType `MATH` italics correction for `glyph_id` at `size_pt`, or `0.0`.
    fn math_glyph_italic_correction(&self, font_key: FontKey, glyph_id: u32, size_pt: f64) -> f64 {
        let _ = (font_key, glyph_id, size_pt);
        0.0
    }

    /// Returns the OpenType `MATH` horizontal top-accent anchor for `glyph_id` at `size_pt`.
    fn math_glyph_top_accent_attachment(
        &self,
        font_key: FontKey,
        glyph_id: u32,
        size_pt: f64,
    ) -> Option<f64> {
        let _ = (font_key, glyph_id, size_pt);
        None
    }
}

/// Thread-safe [`TextMeasurer`] backed by [`FontRegistry`] and a bounded deterministic LRU cache.
#[derive(Debug)]
pub struct ShapedTextMeasurer {
    registry: Arc<FontRegistry>,
    cache: Mutex<ShapeCache>,
}

impl ShapedTextMeasurer {
    /// Creates a measurer wrapping `registry` with [`DEFAULT_SHAPE_CACHE_CAPACITY`].
    #[must_use]
    pub fn new(registry: Arc<FontRegistry>) -> Self {
        Self::with_capacity(registry, DEFAULT_SHAPE_CACHE_CAPACITY)
    }

    /// Creates a measurer wrapping `registry` with a custom bounded LRU capacity.
    #[must_use]
    pub fn with_capacity(registry: Arc<FontRegistry>, max_entries: usize) -> Self {
        Self {
            registry,
            cache: Mutex::new(ShapeCache::new(max_entries)),
        }
    }

    /// Returns a reference to the underlying [`FontRegistry`].
    #[must_use]
    pub fn registry(&self) -> &FontRegistry {
        &self.registry
    }

    /// Returns a shared handle to the underlying [`FontRegistry`].
    #[must_use]
    pub fn registry_arc(&self) -> &Arc<FontRegistry> {
        &self.registry
    }

    /// Returns the current number of cached shaped runs.
    #[must_use]
    pub fn cache_len(&self) -> usize {
        self.cache.lock().map_or(0, |guard| guard.entries.len())
    }
}

fn shape_text_cached(
    registry: &FontRegistry,
    cache: &Mutex<ShapeCache>,
    text: &str,
    font_spec: &FontFallbackSpec<'_>,
    is_rtl: bool,
    script: Script,
    opts: &ShapingOptions,
) -> Result<ShapedRun, FontError> {
    let cacheable = is_cacheable_input(text, opts);

    let key = cacheable.then(|| build_shape_cache_key(text, font_spec, is_rtl, script, opts));
    if let Some(cache_key) = key
        && let Ok(mut guard) = cache.lock()
        && let Some(hit) = guard.get(&cache_key)
    {
        return Ok(hit);
    }

    let shaped = shape_run(registry, text, font_spec, is_rtl, script, opts)?;

    if let Some(cache_key) = key
        && let Ok(mut guard) = cache.lock()
    {
        guard.insert(cache_key, shaped.clone());
    }

    Ok(shaped)
}

impl TextMeasurer for ShapedTextMeasurer {
    fn shape_text(
        &self,
        text: &str,
        font_spec: &FontFallbackSpec<'_>,
        is_rtl: bool,
        script: Script,
        opts: &ShapingOptions,
    ) -> Result<ShapedRun, FontError> {
        shape_text_cached(
            &self.registry,
            &self.cache,
            text,
            font_spec,
            is_rtl,
            script,
            opts,
        )
    }

    fn font_line_metrics(&self, family: &str, size_pt: f64, bold: bool) -> (f64, f64, f64) {
        font_line_metrics_for_registry(&self.registry, family, size_pt, bold)
    }

    fn space_width_pt(&self, family: &str, size_pt: f64) -> f64 {
        space_width_for_measurer(self, family, size_pt)
    }

    fn math_metrics(&self, font_spec: &FontFallbackSpec<'_>, size_pt: f64) -> MathFontMetrics {
        self.registry.math_metrics_for_spec(font_spec, size_pt)
    }

    fn stretch_math_glyph(
        &self,
        font_key: FontKey,
        ch: char,
        axis: MathStretchAxis,
        size_pt: f64,
        target_extent_pt: f64,
    ) -> Option<MathStretchedGlyph> {
        self.registry
            .stretch_math_glyph(font_key, ch, axis, size_pt, target_extent_pt)
    }

    fn math_glyph_italic_correction(&self, font_key: FontKey, glyph_id: u32, size_pt: f64) -> f64 {
        self.registry
            .math_glyph_italic_correction(font_key, glyph_id, size_pt)
    }

    fn math_glyph_top_accent_attachment(
        &self,
        font_key: FontKey,
        glyph_id: u32,
        size_pt: f64,
    ) -> Option<f64> {
        self.registry
            .math_glyph_top_accent_attachment(font_key, glyph_id, size_pt)
    }
}

/// Borrowing [`TextMeasurer`] adapter over a caller-owned `&FontRegistry` with a local
/// bounded deterministic LRU shape cache.
#[derive(Debug)]
pub struct CachedBorrowedTextMeasurer<'a> {
    registry: &'a FontRegistry,
    cache: Mutex<ShapeCache>,
}

impl<'a> CachedBorrowedTextMeasurer<'a> {
    /// Creates a cached borrowing measurer backed by `registry` with [`DEFAULT_SHAPE_CACHE_CAPACITY`].
    #[must_use]
    pub fn new(registry: &'a FontRegistry) -> Self {
        Self::with_capacity(registry, DEFAULT_SHAPE_CACHE_CAPACITY)
    }

    /// Creates a cached borrowing measurer backed by `registry` with a custom bounded LRU capacity.
    #[must_use]
    pub fn with_capacity(registry: &'a FontRegistry, max_entries: usize) -> Self {
        Self {
            registry,
            cache: Mutex::new(ShapeCache::new(max_entries)),
        }
    }

    /// Returns the current number of cached shaped runs.
    #[must_use]
    pub fn cache_len(&self) -> usize {
        self.cache.lock().map_or(0, |guard| guard.entries.len())
    }
}

impl TextMeasurer for CachedBorrowedTextMeasurer<'_> {
    fn shape_text(
        &self,
        text: &str,
        font_spec: &FontFallbackSpec<'_>,
        is_rtl: bool,
        script: Script,
        opts: &ShapingOptions,
    ) -> Result<ShapedRun, FontError> {
        shape_text_cached(
            self.registry,
            &self.cache,
            text,
            font_spec,
            is_rtl,
            script,
            opts,
        )
    }

    fn font_line_metrics(&self, family: &str, size_pt: f64, bold: bool) -> (f64, f64, f64) {
        font_line_metrics_for_registry(self.registry, family, size_pt, bold)
    }

    fn space_width_pt(&self, family: &str, size_pt: f64) -> f64 {
        space_width_for_measurer(self, family, size_pt)
    }

    fn math_metrics(&self, font_spec: &FontFallbackSpec<'_>, size_pt: f64) -> MathFontMetrics {
        self.registry.math_metrics_for_spec(font_spec, size_pt)
    }

    fn stretch_math_glyph(
        &self,
        font_key: FontKey,
        ch: char,
        axis: MathStretchAxis,
        size_pt: f64,
        target_extent_pt: f64,
    ) -> Option<MathStretchedGlyph> {
        self.registry
            .stretch_math_glyph(font_key, ch, axis, size_pt, target_extent_pt)
    }

    fn math_glyph_italic_correction(&self, font_key: FontKey, glyph_id: u32, size_pt: f64) -> f64 {
        self.registry
            .math_glyph_italic_correction(font_key, glyph_id, size_pt)
    }

    fn math_glyph_top_accent_attachment(
        &self,
        font_key: FontKey,
        glyph_id: u32,
        size_pt: f64,
    ) -> Option<f64> {
        self.registry
            .math_glyph_top_accent_attachment(font_key, glyph_id, size_pt)
    }
}

/// Borrowing [`TextMeasurer`] adapter over a caller-owned `&FontRegistry` without shape caching.
#[derive(Debug, Clone, Copy)]
pub struct BorrowedTextMeasurer<'a> {
    registry: &'a FontRegistry,
}

impl<'a> BorrowedTextMeasurer<'a> {
    /// Creates a borrowing measurer backed by `registry`.
    #[must_use]
    pub const fn new(registry: &'a FontRegistry) -> Self {
        Self { registry }
    }
}

impl TextMeasurer for BorrowedTextMeasurer<'_> {
    fn shape_text(
        &self,
        text: &str,
        font_spec: &FontFallbackSpec<'_>,
        is_rtl: bool,
        script: Script,
        opts: &ShapingOptions,
    ) -> Result<ShapedRun, FontError> {
        shape_run(self.registry, text, font_spec, is_rtl, script, opts)
    }

    fn font_line_metrics(&self, family: &str, size_pt: f64, bold: bool) -> (f64, f64, f64) {
        font_line_metrics_for_registry(self.registry, family, size_pt, bold)
    }

    fn space_width_pt(&self, family: &str, size_pt: f64) -> f64 {
        space_width_for_measurer(self, family, size_pt)
    }

    fn math_metrics(&self, font_spec: &FontFallbackSpec<'_>, size_pt: f64) -> MathFontMetrics {
        self.registry.math_metrics_for_spec(font_spec, size_pt)
    }

    fn stretch_math_glyph(
        &self,
        font_key: FontKey,
        ch: char,
        axis: MathStretchAxis,
        size_pt: f64,
        target_extent_pt: f64,
    ) -> Option<MathStretchedGlyph> {
        self.registry
            .stretch_math_glyph(font_key, ch, axis, size_pt, target_extent_pt)
    }

    fn math_glyph_italic_correction(&self, font_key: FontKey, glyph_id: u32, size_pt: f64) -> f64 {
        self.registry
            .math_glyph_italic_correction(font_key, glyph_id, size_pt)
    }

    fn math_glyph_top_accent_attachment(
        &self,
        font_key: FontKey,
        glyph_id: u32,
        size_pt: f64,
    ) -> Option<f64> {
        self.registry
            .math_glyph_top_accent_attachment(font_key, glyph_id, size_pt)
    }
}

fn font_line_metrics_for_registry(
    registry: &FontRegistry,
    family: &str,
    size_pt: f64,
    bold: bool,
) -> (f64, f64, f64) {
    if !size_pt.is_finite() || size_pt <= 0.0 {
        return (0.0, 0.0, 0.0);
    }

    let weight = if bold {
        FontWeight::BOLD
    } else {
        FontWeight::NORMAL
    };
    if let Some(ov) = word_line_metrics_override(family, weight.0) {
        return (
            ov.ascent_ratio * size_pt,
            ov.descent_ratio * size_pt,
            ov.line_gap_ratio * size_pt,
        );
    }

    let classified = crate::shaper::classified_fallback_families(family, registry.mode());
    let mut fallback: Vec<&str> = Vec::with_capacity(crate::limits::MAX_FALLBACK_CHAIN);
    for &cand in classified
        .iter()
        .chain(["Carlito", "Liberation Sans"].iter())
    {
        if fallback.len() >= crate::limits::MAX_FALLBACK_CHAIN {
            break;
        }
        if !fallback.iter().any(|ex| ex.eq_ignore_ascii_case(cand)) {
            fallback.push(cand);
        }
    }
    let Some(face) = registry.resolve(&FontResolveQuery {
        family,
        weight,
        italic: false,
        fallback_chain: &fallback,
    }) else {
        return (size_pt * 0.8, size_pt * 0.2, 0.0);
    };

    let Some(meta) = registry.face_meta(face.key) else {
        return (size_pt * 0.8, size_pt * 0.2, 0.0);
    };
    compute_line_metrics_from_meta(meta, &face, family, weight.0, size_pt)
}

fn space_width_for_measurer(measurer: &dyn TextMeasurer, family: &str, size_pt: f64) -> f64 {
    if !size_pt.is_finite() || size_pt <= 0.0 {
        return 0.0;
    }
    let spec = FontFallbackSpec {
        ascii: Some(family),
        h_ansi: Some(family),
        ..Default::default()
    };
    let opts = ShapingOptions {
        font_size_pt: size_pt,
        ..Default::default()
    };
    measurer
        .shape_text(" ", &spec, false, Script::Latin, &opts)
        .map_or(0.0, |run| run.width_pt)
}

impl FontRegistry {
    /// Extracts a glyph outline in Y-down page point coordinates, applying synthetic oblique
    /// shear (`12°`) for `faux_italic` and contour expansion for `faux_bold`.
    #[must_use]
    pub fn glyph_outline_styled(
        &self,
        key: FontKey,
        glyph_id: u32,
        size_pt: f32,
        synthesis: GlyphSynthesis,
    ) -> Option<BezPath> {
        self.glyph_outline_styled_with_variations(key, glyph_id, size_pt, synthesis, &[])
    }

    /// Extracts a glyph outline instantiated at `variations` in Y-down page point coordinates,
    /// applying synthetic oblique shear (`12°`) for `faux_italic` and contour expansion for
    /// `faux_bold`.
    #[must_use]
    pub fn glyph_outline_styled_with_variations(
        &self,
        key: FontKey,
        glyph_id: u32,
        size_pt: f32,
        synthesis: GlyphSynthesis,
        variations: &[FontVariationCoord],
    ) -> Option<BezPath> {
        let mut path = self.glyph_outline_with_variations(key, glyph_id, size_pt, variations)?;
        if synthesis.faux_bold {
            path = embolden_bezpath(&path, f64::from(size_pt));
        }
        if synthesis.faux_italic {
            let tan_slant = OBLIQUE_SLANT_DEG.to_radians().tan();
            // Page space is Y-down (ascenders have y < 0), so negative X skew tilts tops right.
            path.apply_affine(Affine::skew(-tan_slant, 0.0));
        }
        Some(path)
    }
}

fn embolden_bezpath(path: &BezPath, size_pt: f64) -> BezPath {
    if path.elements().is_empty() {
        return path.clone();
    }
    let outer_area = path.area();
    if outer_area.abs() <= 1e-12 {
        return path.clone();
    }

    let outer_sign = outer_area.signum();
    let stroke_width = (size_pt * FAUX_BOLD_STROKE_RATIO).max(0.05);
    let style = Stroke::new(stroke_width).with_join(Join::Round);
    let stroke_opts = StrokeOpts::default();

    let mut out = BezPath::new();
    for subpath in split_subpaths(path) {
        if subpath.elements().len() <= 1 {
            continue;
        }
        let expanded = kurbo::stroke(
            subpath.elements().iter().copied(),
            &style,
            &stroke_opts,
            0.1,
        );
        out.extend(subpath.elements().iter().copied());
        let expanded_area = expanded.area();
        if expanded_area.abs() > 1e-12 {
            if expanded_area.signum() == outer_sign {
                out.extend(expanded.elements().iter().copied());
            } else {
                let reversed = expanded.reverse_subpaths();
                out.extend(reversed.elements().iter().copied());
            }
        }
    }
    out
}

fn split_subpaths(path: &BezPath) -> Vec<BezPath> {
    let mut subpaths = Vec::new();
    let mut current = BezPath::new();
    for &el in path.elements() {
        if matches!(el, PathEl::MoveTo(_)) && !current.elements().is_empty() {
            subpaths.push(current);
            current = BezPath::new();
        }
        current.push(el);
    }
    if !current.elements().is_empty() {
        subpaths.push(current);
    }
    subpaths
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct ShapeCacheKey([u8; 32]);

#[derive(Debug, Clone)]
struct CacheEntry {
    run: ShapedRun,
    last_used: u64,
}

#[derive(Debug)]
struct ShapeCache {
    capacity: usize,
    tick: u64,
    entries: BTreeMap<ShapeCacheKey, CacheEntry>,
    order: BTreeMap<u64, ShapeCacheKey>,
}

impl ShapeCache {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            tick: 0,
            entries: BTreeMap::new(),
            order: BTreeMap::new(),
        }
    }

    fn get(&mut self, key: &ShapeCacheKey) -> Option<ShapedRun> {
        let entry = self.entries.get_mut(key)?;
        let prev_tick = entry.last_used;
        self.tick = self.tick.saturating_add(1);
        let new_tick = self.tick;
        entry.last_used = new_tick;
        let run = entry.run.clone();
        self.order.remove(&prev_tick);
        self.order.insert(new_tick, *key);
        Some(run)
    }

    fn insert(&mut self, key: ShapeCacheKey, run: ShapedRun) {
        if self.capacity == 0 {
            return;
        }
        if let Some(existing) = self.entries.get(&key) {
            let prev_tick = existing.last_used;
            self.order.remove(&prev_tick);
        } else if self.entries.len() >= self.capacity
            && let Some((_, oldest_key)) = self.order.pop_first()
        {
            self.entries.remove(&oldest_key);
        }

        self.tick = self.tick.saturating_add(1);
        let tick = self.tick;
        self.entries.insert(
            key,
            CacheEntry {
                run,
                last_used: tick,
            },
        );
        self.order.insert(tick, key);
    }
}

fn build_shape_cache_key(
    text: &str,
    font_spec: &FontFallbackSpec<'_>,
    is_rtl: bool,
    script: Script,
    opts: &ShapingOptions,
) -> ShapeCacheKey {
    let mut hasher = Sha256::new();
    hasher.update((text.len() as u64).to_le_bytes());
    hasher.update(text.as_bytes());
    hash_opt_str(&mut hasher, font_spec.ascii);
    hash_opt_str(&mut hasher, font_spec.h_ansi);
    hash_opt_str(&mut hasher, font_spec.east_asia);
    hash_opt_str(&mut hasher, font_spec.cs);
    hash_opt_str(&mut hasher, font_spec.hint);
    hasher.update([u8::from(is_rtl)]);
    hasher.update(script.as_iso15924_tag().to_be_bytes());
    hasher.update(quantize_f64(opts.font_size_pt).to_le_bytes());
    hasher.update(quantize_f64(opts.char_scale_pct).to_le_bytes());
    hasher.update(quantize_f64(opts.tracking_pt).to_le_bytes());
    match opts.kerning_min_pt {
        Some(min_pt) if min_pt.is_finite() => {
            hasher.update([1]);
            hasher.update(quantize_f64(min_pt).to_le_bytes());
        }
        _ => hasher.update([0]),
    }
    let flags = u8::from(opts.optional_ligatures)
        | (u8::from(opts.bold) << 1)
        | (u8::from(opts.italic) << 2)
        | (u8::from(opts.small_caps) << 3)
        | (u8::from(opts.all_caps) << 4)
        | (u8::from(opts.vertical) << 5)
        | (u8::from(opts.use_vrt2) << 6);
    hasher.update([flags]);
    hash_opentype_settings(&mut hasher, &opts.opentype);
    let active_vars = opts.active_variations();
    hasher.update((active_vars.len() as u64).to_le_bytes());
    for coord in active_vars {
        hasher.update(coord.tag);
        hasher.update(quantize_f64(f64::from(coord.value)).to_le_bytes());
    }

    let digest = hasher.finalize();
    let mut key = [0u8; 32];
    key.copy_from_slice(&digest);
    ShapeCacheKey(key)
}

fn hash_opentype_settings(hasher: &mut Sha256, ot: &rocx_contracts::OpenTypeFeatureSettings) {
    match ot.ligatures {
        Some(lig) => hasher.update([1, lig as u8]),
        None => hasher.update([0, 0]),
    }
    hasher.update([ot.num_form as u8, ot.num_spacing as u8]);
    match ot.contextual_alternates {
        Some(val) => hasher.update([1, u8::from(val)]),
        None => hasher.update([0, 0]),
    }
    hasher.update(ot.masked_stylistic_sets().to_le_bytes());
}

fn hash_opt_str(hasher: &mut Sha256, value: Option<&str>) {
    match value {
        Some(s) => {
            hasher.update([1]);
            hasher.update((s.len() as u64).to_le_bytes());
            hasher.update(s.as_bytes());
        }
        None => hasher.update([0]),
    }
}

fn is_cacheable_input(text: &str, opts: &ShapingOptions) -> bool {
    text.len() <= MAX_SHAPE_CACHE_TEXT_BYTES
        && opts.font_size_pt.is_finite()
        && opts.font_size_pt >= 0.0
        && opts.font_size_pt <= 10_000.0
        && opts.char_scale_pct.is_finite()
        && opts.char_scale_pct >= 0.0
        && opts.char_scale_pct <= 10_000.0
        && opts.tracking_pt.is_finite()
        && opts.tracking_pt.abs() <= 10_000.0
        && opts
            .active_variations()
            .iter()
            .all(|coord| coord.value.is_finite())
}

fn quantize_f64(value: f64) -> i64 {
    if value == 0.0 {
        return 0;
    }
    (value * QUANTIZE_SCALE).round() as i64
}

#[cfg(test)]
mod tests;
