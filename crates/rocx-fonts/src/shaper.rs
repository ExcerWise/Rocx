use std::sync::Arc;

use rocx_contracts::{
    EngineError, FontVariationCoord, MAX_VARIATION_AXES, OpenTypeFeatureSettings,
    OpenTypeLigatures, OpenTypeNumForm, OpenTypeNumSpacing,
};
use serde::{Deserialize, Serialize};
use skrifa::{FontRef, MetadataProvider};
use unicode_script::Script;

use crate::FontError;
use crate::limits::{MAX_FALLBACK_CHAIN, MAX_PARAGRAPH_SHAPE_BYTES};
use crate::metrics::word_line_metrics_override;
use crate::registry::{
    DiscoveryMode, FontData, FontKey, FontRegistry, FontResolveQuery, FontWeight, ResolvedFace,
};
use crate::script::FontFallbackSpec;
use crate::symbol::{SymbolEncoding, detect_symbol_encoding, remap_symbol_char};

const MAX_SHAPE_FONT_SIZE_PT: f64 = 10_000.0;
const MAX_CHAR_SCALE_PCT: f64 = 10_000.0;
const MAX_TRACKING_PT: f64 = 10_000.0;
const SMALL_CAPS_SCALE: f64 = 0.8;
const FAUX_BOLD_EM_RATIO: f64 = 0.035;

const BUNDLED_FALLBACK_FAMILIES: &[&str] = &[
    "Carlito",
    "Caladea",
    "Liberation Sans",
    "Liberation Serif",
    "Liberation Mono",
    "Selawik",
    "TeX Gyre Adventor",
];

const SYMBOL_FALLBACK_FAMILIES: &[&str] = &[
    "Liberation Sans",
    "Carlito",
    "Selawik",
    "Caladea",
    "Liberation Serif",
    "Liberation Mono",
    "TeX Gyre Adventor",
];

const SYSTEM_SYMBOL_FALLBACKS: &[&str] = &["Segoe UI Symbol", "Apple Symbols", "DejaVu Sans"];
const SYSTEM_ARABIC_FALLBACKS: &[&str] = &["Tahoma", "Segoe UI", "Arial", "Geeza Pro"];
const SYSTEM_HEBREW_FALLBACKS: &[&str] = &["Arial", "Tahoma", "Segoe UI"];
const SYSTEM_EA_FALLBACKS: &[&str] = &[
    "Yu Gothic",
    "Meiryo",
    "Microsoft YaHei",
    "SimSun",
    "Hiragino Sans",
    "PingFang SC",
];
const SYSTEM_HANGUL_FALLBACKS: &[&str] = &[
    "Malgun Gothic",
    "Apple SD Gothic Neo",
    "Noto Sans CJK KR",
    "Noto Sans KR",
    "NanumGothic",
    "Batang",
    "Gulim",
    "Dotum",
    "UnDotum",
];

/// Synthetic font styling flags applied when a font family lacks native bold or italic faces.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
pub struct GlyphSynthesis {
    /// Synthetic emboldening requested because resolved face lacks requested bold weight.
    pub faux_bold: bool,
    /// Synthetic oblique shear requested because resolved face lacks native italic/oblique.
    pub faux_italic: bool,
}

const ZERO_VARIATION: FontVariationCoord = FontVariationCoord {
    tag: [0; 4],
    value: 0.0,
};

/// Parameters controlling text shaping of a homogeneous run.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ShapingOptions {
    /// Nominal font size in typographic points.
    pub font_size_pt: f64,
    /// Horizontal character width scaling in percent (`100.0` = unscaled).
    pub char_scale_pct: f64,
    /// Additional inter-character tracking in points (`w:spacing`).
    pub tracking_pt: f64,
    /// Enable optional/contextual OpenType ligatures (`+liga`, `+clig`, `+calt`).
    pub optional_ligatures: bool,
    /// Minimum font size in points required to enable OpenType kerning (`w:kern`).
    pub kerning_min_pt: Option<f64>,
    /// Request bold weight (`700`).
    pub bold: bool,
    /// Request italic posture.
    pub italic: bool,
    /// Enable OpenType `smcp` or synthetic `0.8x` uppercase small-caps fallback.
    pub small_caps: bool,
    /// Transform characters to uppercase (`w:caps`) while preserving source UTF-16 clusters.
    pub all_caps: bool,
    /// Word `w14:` OpenType typography settings (ligatures, figures, contextual alternates, stylistic sets).
    pub opentype: OpenTypeFeatureSettings,
    /// Inline variable-font axis coordinates (`0..variation_count`).
    pub variations: [FontVariationCoord; MAX_VARIATION_AXES],
    /// Number of active coordinates in [`Self::variations`].
    pub variation_count: u8,
    /// Shape glyphs upright along a vertical column (`Direction::TopToBottom` + OpenType `vert`).
    #[serde(default)]
    pub vertical: bool,
    /// Enable OpenType `vrt2` vertical alternation/rotation feature in addition to `vert`.
    #[serde(default)]
    pub use_vrt2: bool,
}

impl Default for ShapingOptions {
    fn default() -> Self {
        Self {
            font_size_pt: 11.0,
            char_scale_pct: 100.0,
            tracking_pt: 0.0,
            optional_ligatures: false,
            kerning_min_pt: None,
            bold: false,
            italic: false,
            small_caps: false,
            all_caps: false,
            opentype: OpenTypeFeatureSettings::default(),
            variations: [ZERO_VARIATION; MAX_VARIATION_AXES],
            variation_count: 0,
            vertical: false,
            use_vrt2: false,
        }
    }
}

impl ShapingOptions {
    /// Returns the active variable-font coordinates clamped to [`MAX_VARIATION_AXES`].
    #[must_use]
    pub fn active_variations(&self) -> &[FontVariationCoord] {
        let count = usize::from(self.variation_count).min(MAX_VARIATION_AXES);
        &self.variations[..count]
    }

    /// Replaces active variable-font coordinates, clamping to [`MAX_VARIATION_AXES`].
    pub fn with_variations(&mut self, coords: &[FontVariationCoord]) -> &mut Self {
        self.variations = [ZERO_VARIATION; MAX_VARIATION_AXES];
        let count = coords.len().min(MAX_VARIATION_AXES);
        self.variations[..count].copy_from_slice(&coords[..count]);
        self.variation_count = count as u8;
        self
    }
}

/// Positioned glyph output produced by [`shape_run`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ShapedGlyph {
    /// Font-local glyph index (`0` = `.notdef`).
    pub glyph_id: u32,
    /// Logical UTF-16 code-unit offset of this glyph's cluster within the shaped input string.
    pub cluster_utf16: u32,
    /// Horizontal advance in typographic points after scaling and tracking.
    pub x_advance_pt: f64,
    /// Vertical advance in typographic points.
    pub y_advance_pt: f64,
    /// Horizontal positioning offset in typographic points.
    pub x_offset_pt: f64,
    /// Vertical positioning offset in typographic points (HarfBuzz Y-up convention).
    pub y_offset_pt: f64,
}

/// Per-sub-run font identity for a contiguous glyph range within [`ShapedRun::glyphs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ShapedFontSpan {
    /// Inclusive start index into [`ShapedRun::glyphs`].
    pub glyph_start: usize,
    /// Exclusive end index into [`ShapedRun::glyphs`].
    pub glyph_end: usize,
    /// Content-addressed key of the font face that shaped this glyph slice.
    pub font_key: FontKey,
    /// Synthetic bold/italic metadata for this glyph slice.
    pub synthesis: GlyphSynthesis,
}

/// Complete shaped glyph sequence and vertical line-box metrics for a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShapedRun {
    /// Content-addressed key of the primary resolved font face.
    pub font_key: FontKey,
    /// Synthetic bold/italic metadata for outline rendering.
    pub synthesis: GlyphSynthesis,
    /// True when shaped in vertical column orientation (`Direction::TopToBottom`).
    #[serde(default)]
    pub is_vertical: bool,
    /// Total horizontal advance width of the run in points (`0.0` when [`Self::is_vertical`] is true).
    pub width_pt: f64,
    /// Ascent above baseline in points (positive).
    pub ascent_pt: f64,
    /// Descent below baseline in points (positive magnitude).
    pub descent_pt: f64,
    /// Recommended line gap in points (non-negative).
    pub line_gap_pt: f64,
    /// Shaped glyphs in visual left-to-right order (or top-to-bottom when `is_vertical`).
    pub glyphs: Vec<ShapedGlyph>,
    /// Contiguous per-face font spans covering [`Self::glyphs`] after fallback splitting.
    pub font_spans: Vec<ShapedFontSpan>,
}

impl ShapedRun {
    /// Total downward vertical advance in points across shaped glyphs.
    #[must_use]
    pub fn vertical_advance_pt(&self) -> f64 {
        self.glyphs
            .iter()
            .map(|glyph| (-glyph.y_advance_pt).max(0.0))
            .sum()
    }

    /// Returns inline reading-direction advance (`vertical_advance_pt()` if vertical, else `width_pt`).
    #[must_use]
    pub fn inline_advance_pt(&self) -> f64 {
        if self.is_vertical {
            self.vertical_advance_pt()
        } else {
            self.width_pt
        }
    }
}

struct ArcBytes(Arc<[u8]>);

impl AsRef<[u8]> for ArcBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

struct CandidateFace {
    face: ResolvedFace,
    requested_family: String,
    is_native_symbol: bool,
    supports_smcp: bool,
    upem: u16,
    line_metrics: (f64, f64, f64),
}

struct SubRun {
    cand_idx: usize,
    chars: Vec<(u32, char)>,
}

struct SubRunShapeCtx<'a> {
    cand: &'a CandidateFace,
    hf_font: &'a harfrust::Font,
    is_rtl: bool,
    script: Script,
    opts: &'a ShapingOptions,
}

mod classified_fallback_families;
mod harfrust_shape;
#[cfg(test)]
pub(crate) use self::classified_fallback_families::compute_line_metrics;
use self::classified_fallback_families::is_combining_or_ignorable;
pub use self::classified_fallback_families::shape_run;
#[cfg(test)]
use self::classified_fallback_families::system_fallbacks_for;
pub(crate) use self::classified_fallback_families::{
    classified_fallback_families, compute_line_metrics_from_meta,
};
#[cfg(test)]
use self::harfrust_shape::build_opentype_features;
pub use self::harfrust_shape::font_substitutes_vert;
pub(crate) use self::harfrust_shape::make_harfrust_font;
use self::harfrust_shape::shape_sub_run_into;

struct SmallCapsSegment {
    is_lower: bool,
    chars: Vec<(u32, char)>,
}

#[cfg(test)]
mod tests;
