use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use kurbo::{Affine, BezPath, Join, PathEl, Shape, Stroke, StrokeOpts};
use rocx_contracts::FontVariationCoord;
use sha2::{Digest, Sha256};
use skrifa::FontRef;
use skrifa::raw::TableProvider;
use unicode_script::Script;

use crate::FontError;
use crate::limits::{DEFAULT_SHAPE_CACHE_CAPACITY, MAX_SHAPE_CACHE_TEXT_BYTES};
use crate::math_metrics::{MathFontMetrics, MathStretchAxis, MathStretchedGlyph};
use crate::metrics::word_line_metrics_override;
use crate::registry::{FontKey, FontRegistry, FontResolveQuery, FontWeight};
use crate::script::FontFallbackSpec;
use crate::shaper::{GlyphSynthesis, ShapedRun, ShapingOptions, compute_line_metrics, shape_run};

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

impl TextMeasurer for ShapedTextMeasurer {
    fn shape_text(
        &self,
        text: &str,
        font_spec: &FontFallbackSpec<'_>,
        is_rtl: bool,
        script: Script,
        opts: &ShapingOptions,
    ) -> Result<ShapedRun, FontError> {
        let cacheable = is_cacheable_input(text, opts);

        let key = cacheable.then(|| build_shape_cache_key(text, font_spec, is_rtl, script, opts));
        if let Some(cache_key) = key
            && let Ok(mut guard) = self.cache.lock()
            && let Some(hit) = guard.get(&cache_key)
        {
            return Ok(hit);
        }

        let shaped = shape_run(&self.registry, text, font_spec, is_rtl, script, opts)?;

        if let Some(cache_key) = key
            && let Ok(mut guard) = self.cache.lock()
        {
            guard.insert(cache_key, shaped.clone());
        }

        Ok(shaped)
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

    let Some((bytes, face_index)) = registry.font_bytes(face.key) else {
        return (size_pt * 0.8, size_pt * 0.2, 0.0);
    };
    let Ok(font_ref) = FontRef::from_index(bytes.as_slice(), face_index) else {
        return (size_pt * 0.8, size_pt * 0.2, 0.0);
    };
    let upem = font_ref.head().ok().map_or(0, |h| h.units_per_em());
    compute_line_metrics(&font_ref, &face, family, weight.0, size_pt, upem)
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
mod tests {
    use std::sync::Arc;

    use unicode_script::Script;

    use super::{BorrowedTextMeasurer, ShapedTextMeasurer, TextMeasurer};
    use crate::{DiscoveryMode, FontFallbackSpec, FontRegistry, ShapingOptions};

    #[test]
    fn shaped_and_borrowed_measurers_cover_caching_eviction_and_metric_bounds() {
        let reg = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::with_capacity(Arc::clone(&reg), 2);
        assert_eq!(measurer.registry().face_count(), reg.face_count());
        assert_eq!(
            Arc::strong_count(measurer.registry_arc()),
            Arc::strong_count(&reg)
        );

        let spec = FontFallbackSpec {
            ascii: Some("Calibri"),
            h_ansi: Some("Calibri"),
            ..Default::default()
        };
        let opts = ShapingOptions {
            font_size_pt: 12.0,
            kerning_min_pt: Some(8.0),
            ..Default::default()
        };

        let a1 = measurer
            .shape_text("Alpha", &spec, false, Script::Latin, &opts)
            .expect("shape Alpha");
        let a2 = measurer
            .shape_text("Alpha", &spec, false, Script::Latin, &opts)
            .expect("cache hit Alpha");
        assert_eq!(a1, a2);
        let _ = measurer
            .shape_text("Beta", &spec, false, Script::Latin, &opts)
            .expect("shape Beta");
        let _ = measurer
            .shape_text("Gamma", &spec, false, Script::Latin, &opts)
            .expect("evict on Gamma");
        assert_eq!(measurer.cache_len(), 2);

        assert_eq!(
            measurer.font_line_metrics("Calibri", 0.0, false),
            (0.0, 0.0, 0.0)
        );
        assert_eq!(
            measurer.font_line_metrics("Calibri", f64::NAN, true),
            (0.0, 0.0, 0.0)
        );
        let (asc, desc, _) = measurer.font_line_metrics("Calibri", 12.0, false);
        assert!(asc > 0.0 && desc >= 0.0);
        assert!(measurer.space_width_pt("Calibri", 12.0) > 0.0);
        assert_eq!(measurer.space_width_pt("Calibri", 0.0), 0.0);

        let borrowed = BorrowedTextMeasurer::new(&reg);
        let b = borrowed
            .shape_text("Alpha", &spec, false, Script::Latin, &opts)
            .expect("borrowed shape");
        assert_eq!(b.glyphs.len(), a1.glyphs.len());
        assert_eq!(
            borrowed.font_line_metrics("Calibri", 12.0, false),
            measurer.font_line_metrics("Calibri", 12.0, false)
        );
        assert_eq!(
            borrowed.space_width_pt("Calibri", 12.0),
            measurer.space_width_pt("Calibri", 12.0)
        );

        // Missing sans/serif/mono families agree between font_line_metrics and shape_text.
        for missing in ["Vestas Sans Standard", "Custom Serif Pro", "Unknown Mono"] {
            let (m_asc, m_desc, m_gap) = measurer.font_line_metrics(missing, 12.0, false);
            let shaped = measurer
                .shape_text(
                    "Sample",
                    &FontFallbackSpec {
                        ascii: Some(missing),
                        h_ansi: Some(missing),
                        cs: Some("Times New Roman"),
                        ..Default::default()
                    },
                    false,
                    Script::Latin,
                    &opts,
                )
                .expect("missing family shape");
            assert!((m_asc - shaped.ascent_pt).abs() < 1e-6);
            assert!((m_desc - shaped.descent_pt).abs() < 1e-6);
            assert!((m_gap - shaped.line_gap_pt).abs() < 1e-6);
        }

        // Vertical vs horizontal shaping produce distinct cached runs.
        let v_opts = ShapingOptions {
            vertical: true,
            ..opts
        };
        let horz = measurer
            .shape_text("AB", &spec, false, Script::Latin, &opts)
            .expect("horz AB");
        let vert = measurer
            .shape_text("AB", &spec, false, Script::Latin, &v_opts)
            .expect("vert AB");
        assert!(horz.width_pt > 0.0 && horz.vertical_advance_pt() == 0.0);
        assert!(vert.vertical_advance_pt() > 0.0 && vert.width_pt == 0.0);
        assert!(!measurer.supports_vert_subst('A', &spec, Script::Latin, &opts));
    }
}
