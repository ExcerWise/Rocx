use std::sync::Arc;

use rocx_contracts::{
    EngineError, FontVariationCoord, MAX_VARIATION_AXES, OpenTypeFeatureSettings,
    OpenTypeLigatures, OpenTypeNumForm, OpenTypeNumSpacing,
};
use serde::{Deserialize, Serialize};
use skrifa::raw::TableProvider;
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

/// Shapes `text` deterministically using `harfrust` with symbol PUA remapping, per-codepoint
/// fallback splitting, OpenType feature control, and Word line-metric overrides.
pub fn shape_run(
    registry: &FontRegistry,
    text: &str,
    font_spec: &FontFallbackSpec<'_>,
    is_rtl: bool,
    script: Script,
    opts: &ShapingOptions,
) -> Result<ShapedRun, FontError> {
    validate_shape_inputs(text, opts)?;

    let primary_slot = font_spec.effective_slot_for_run(text, script, is_rtl);
    let primary_requested = font_spec.family_for_slot(primary_slot);
    let symbol_encoding = detect_symbol_encoding(primary_requested);
    let candidates = resolve_candidates(
        registry,
        font_spec,
        primary_slot,
        script,
        symbol_encoding,
        opts,
    )?;

    if text.is_empty() {
        return Ok(empty_shaped_run(&candidates[0]));
    }

    let primary = &candidates[0];
    let remap_enc = symbol_encoding.filter(|_| !primary.is_native_symbol);
    let mut sub_runs = build_sub_runs(registry, &candidates, text, remap_enc, opts.all_caps);

    let primary_idx = sub_runs.first().map_or(0, |sr| sr.cand_idx);
    let run_face = &candidates[primary_idx];
    let mut run = ShapedRun {
        font_key: run_face.face.key,
        synthesis: GlyphSynthesis {
            faux_bold: run_face.face.faux_bold,
            faux_italic: run_face.face.faux_italic,
        },
        is_vertical: opts.vertical,
        width_pt: 0.0,
        ascent_pt: run_face.line_metrics.0,
        descent_pt: run_face.line_metrics.1,
        line_gap_pt: run_face.line_metrics.2,
        glyphs: Vec::with_capacity(text.chars().count()),
        font_spans: Vec::with_capacity(sub_runs.len()),
    };

    if is_rtl && sub_runs.len() > 1 {
        sub_runs.reverse();
    }

    for sub in &sub_runs {
        let cand = &candidates[sub.cand_idx];
        run.ascent_pt = run.ascent_pt.max(cand.line_metrics.0);
        run.descent_pt = run.descent_pt.max(cand.line_metrics.1);
        run.line_gap_pt = run.line_gap_pt.max(cand.line_metrics.2);
        let glyph_start = run.glyphs.len();
        shape_sub_run_into(registry, cand, sub, is_rtl, script, opts, &mut run)?;
        let glyph_end = run.glyphs.len();
        if glyph_end > glyph_start {
            push_font_span(
                &mut run.font_spans,
                ShapedFontSpan {
                    glyph_start,
                    glyph_end,
                    font_key: cand.face.key,
                    synthesis: GlyphSynthesis {
                        faux_bold: cand.face.faux_bold,
                        faux_italic: cand.face.faux_italic,
                    },
                },
            );
        }
    }

    Ok(run)
}

fn push_font_span(spans: &mut Vec<ShapedFontSpan>, span: ShapedFontSpan) {
    if let Some(last) = spans.last_mut()
        && last.glyph_end == span.glyph_start
        && last.font_key == span.font_key
        && last.synthesis == span.synthesis
    {
        last.glyph_end = span.glyph_end;
        return;
    }
    spans.push(span);
}

fn empty_shaped_run(primary: &CandidateFace) -> ShapedRun {
    ShapedRun {
        font_key: primary.face.key,
        synthesis: GlyphSynthesis {
            faux_bold: primary.face.faux_bold,
            faux_italic: primary.face.faux_italic,
        },
        is_vertical: false,
        width_pt: 0.0,
        ascent_pt: primary.line_metrics.0,
        descent_pt: primary.line_metrics.1,
        line_gap_pt: primary.line_metrics.2,
        glyphs: Vec::new(),
        font_spans: Vec::new(),
    }
}

fn validate_shape_inputs(text: &str, opts: &ShapingOptions) -> Result<(), FontError> {
    if text.len() > MAX_PARAGRAPH_SHAPE_BYTES {
        return Err(FontError::ResourceLimitExceeded(format!(
            "paragraph shape input ({} bytes) exceeds MAX_PARAGRAPH_SHAPE_BYTES ({MAX_PARAGRAPH_SHAPE_BYTES})",
            text.len()
        )));
    }
    if !opts.font_size_pt.is_finite()
        || opts.font_size_pt < 0.0
        || opts.font_size_pt > MAX_SHAPE_FONT_SIZE_PT
    {
        return Err(FontError::Contract(EngineError::InvalidDimension(format!(
            "invalid shaping font_size_pt: {}",
            opts.font_size_pt
        ))));
    }
    if !opts.char_scale_pct.is_finite()
        || opts.char_scale_pct < 0.0
        || opts.char_scale_pct > MAX_CHAR_SCALE_PCT
    {
        return Err(FontError::Contract(EngineError::InvalidDimension(format!(
            "invalid char_scale_pct: {}",
            opts.char_scale_pct
        ))));
    }
    if !opts.tracking_pt.is_finite() || opts.tracking_pt.abs() > MAX_TRACKING_PT {
        return Err(FontError::Contract(EngineError::InvalidDimension(format!(
            "invalid tracking_pt: {}",
            opts.tracking_pt
        ))));
    }
    for coord in opts.active_variations() {
        if !coord.value.is_finite() {
            return Err(FontError::Contract(EngineError::InvalidDimension(format!(
                "invalid non-finite variation coordinate for `{}`",
                coord.tag_str()
            ))));
        }
    }
    Ok(())
}

fn has_latin_slot(font_spec: &FontFallbackSpec<'_>) -> bool {
    font_spec
        .ascii
        .map(str::trim)
        .is_some_and(|s| !s.is_empty())
        || font_spec
            .h_ansi
            .map(str::trim)
            .is_some_and(|s| !s.is_empty())
}

fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return false;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

/// Returns ordered fallback family names matching the typographic classification of `requested`.
///
/// Checks sans-serif before serif so names like `"Vestas Sans Standard"` or `"sans-serif"` do not
/// falsely match `"serif"`.
pub(crate) fn classified_fallback_families(
    requested: &str,
    mode: DiscoveryMode,
) -> &'static [&'static str] {
    const MONO_SYS: &[&str] = &["Courier New", "Consolas", "Liberation Mono"];
    const MONO_BUNDLED: &[&str] = &["Liberation Mono"];
    const SANS_SYS: &[&str] = &["Calibri", "Arial", "Carlito", "Liberation Sans"];
    const SANS_BUNDLED: &[&str] = &["Carlito", "Liberation Sans"];
    const SERIF_SYS: &[&str] = &["Times New Roman", "Cambria", "Liberation Serif", "Caladea"];
    const SERIF_BUNDLED: &[&str] = &["Liberation Serif", "Caladea"];

    const MONO_TOKENS: &[&str] = &[
        "mono",
        "courier",
        "consolas",
        "console",
        "code",
        "menlo",
        "inconsolata",
        "fixed",
        "typewriter",
    ];
    const SANS_TOKENS: &[&str] = &[
        "sans",
        "gothic",
        "grotesk",
        "grotesque",
        "helvetica",
        "arial",
        "calibri",
        "segoe",
        "tahoma",
        "verdana",
        "trebuchet",
        "roboto",
        "inter",
        "lato",
        "montserrat",
        "futura",
        "avenir",
        "frutiger",
        "myriad",
        "gill",
        "din",
        "aptos",
        "carlito",
        "selawik",
    ];
    const SERIF_TOKENS: &[&str] = &[
        "serif",
        "roman",
        "times",
        "georgia",
        "cambria",
        "garamond",
        "palatino",
        "baskerville",
        "caslon",
        "minion",
        "century",
        "didot",
        "bodoni",
        "caladea",
        "book antiqua",
        "bookman",
    ];

    if MONO_TOKENS
        .iter()
        .any(|tok| contains_ascii_ci(requested, tok))
    {
        return if mode == DiscoveryMode::BundledAndSystem {
            MONO_SYS
        } else {
            MONO_BUNDLED
        };
    }
    if SANS_TOKENS
        .iter()
        .any(|tok| contains_ascii_ci(requested, tok))
    {
        return if mode == DiscoveryMode::BundledAndSystem {
            SANS_SYS
        } else {
            SANS_BUNDLED
        };
    }
    if SERIF_TOKENS
        .iter()
        .any(|tok| contains_ascii_ci(requested, tok))
    {
        return if mode == DiscoveryMode::BundledAndSystem {
            SERIF_SYS
        } else {
            SERIF_BUNDLED
        };
    }
    &[]
}

fn resolve_candidates(
    registry: &FontRegistry,
    font_spec: &FontFallbackSpec<'_>,
    primary_slot: crate::script::WordFontSlot,
    script: Script,
    symbol_encoding: Option<SymbolEncoding>,
    opts: &ShapingOptions,
) -> Result<Vec<CandidateFace>, FontError> {
    use crate::script::WordFontSlot;

    let custom_families = registry.registered_custom_families();
    let fallback_tail = build_fallback_tail(registry.mode(), script, symbol_encoding);
    let mut family_names: Vec<&str> = Vec::new();
    if matches!(primary_slot, WordFontSlot::Ascii | WordFontSlot::HighAnsi)
        && has_latin_slot(font_spec)
    {
        let latin_order = match primary_slot {
            WordFontSlot::Ascii => [font_spec.ascii, font_spec.h_ansi],
            _ => [font_spec.h_ansi, font_spec.ascii],
        };
        for cand in latin_order {
            if let Some(name) = cand.map(str::trim).filter(|s| !s.is_empty()) {
                push_unique_families(&mut family_names, &[name], MAX_FALLBACK_CHAIN);
            }
        }
        let primary_requested = font_spec.family_for_slot(primary_slot);
        let classified = classified_fallback_families(primary_requested, registry.mode());
        push_unique_families(&mut family_names, classified, MAX_FALLBACK_CHAIN);
        push_unique_families(&mut family_names, &fallback_tail, MAX_FALLBACK_CHAIN);
        for cand in [font_spec.east_asia, font_spec.cs] {
            if let Some(name) = cand.map(str::trim).filter(|s| !s.is_empty()) {
                push_unique_families(&mut family_names, &[name], MAX_FALLBACK_CHAIN);
            }
        }
    } else {
        family_names = font_spec.candidate_families(primary_slot);
        push_unique_families(&mut family_names, &fallback_tail, MAX_FALLBACK_CHAIN);
    }
    let custom_refs: Vec<&str> = custom_families.iter().map(Arc::as_ref).collect();
    push_unique_families(&mut family_names, &custom_refs, MAX_FALLBACK_CHAIN);

    let weight = if opts.bold {
        FontWeight::BOLD
    } else {
        FontWeight::NORMAL
    };
    let mut candidates = Vec::new();

    for family in family_names {
        let Some(face) = registry.resolve(&FontResolveQuery {
            family,
            weight,
            italic: opts.italic,
            fallback_chain: &[],
        }) else {
            continue;
        };
        if candidates
            .iter()
            .any(|existing: &CandidateFace| existing.face.key == face.key)
        {
            continue;
        }
        if let Some(cand) = inspect_candidate(registry, face, family, weight, opts.font_size_pt) {
            candidates.push(cand);
        }
    }

    if candidates.is_empty() {
        return Err(FontError::FontNotFound(format!(
            "no font face resolved for `{}`",
            font_spec.family_for_slot(primary_slot)
        )));
    }
    Ok(candidates)
}

fn build_fallback_tail(
    mode: DiscoveryMode,
    script: Script,
    symbol_encoding: Option<SymbolEncoding>,
) -> Vec<&'static str> {
    let mut names = Vec::new();
    if mode == DiscoveryMode::BundledAndSystem {
        let sys = system_fallbacks_for(script, symbol_encoding);
        // Reserve room within MAX_FALLBACK_CHAIN for all 7 bundled metric-twin families.
        let sys_cap = MAX_FALLBACK_CHAIN.saturating_sub(BUNDLED_FALLBACK_FAMILIES.len() + 4);
        push_unique_families(&mut names, sys, sys_cap);
    }

    let bundled = if symbol_encoding.is_some() {
        SYMBOL_FALLBACK_FAMILIES
    } else {
        BUNDLED_FALLBACK_FAMILIES
    };
    push_unique_families(&mut names, bundled, MAX_FALLBACK_CHAIN);
    names
}

fn system_fallbacks_for(
    script: Script,
    symbol_encoding: Option<SymbolEncoding>,
) -> &'static [&'static str] {
    if symbol_encoding.is_some() {
        return SYSTEM_SYMBOL_FALLBACKS;
    }
    match script {
        Script::Arabic => SYSTEM_ARABIC_FALLBACKS,
        Script::Hebrew => SYSTEM_HEBREW_FALLBACKS,
        Script::Han | Script::Hiragana | Script::Katakana => SYSTEM_EA_FALLBACKS,
        Script::Hangul => SYSTEM_HANGUL_FALLBACKS,
        Script::Common => SYSTEM_SYMBOL_FALLBACKS,
        _ => &[],
    }
}

fn push_unique_families<'a>(dest: &mut Vec<&'a str>, extra: &[&'a str], limit: usize) {
    let effective_limit = limit.min(MAX_FALLBACK_CHAIN);
    for &name in extra {
        if dest.len() >= effective_limit {
            break;
        }
        if !dest
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(name))
        {
            dest.push(name);
        }
    }
}

fn inspect_candidate(
    registry: &FontRegistry,
    face: ResolvedFace,
    requested_family: &str,
    weight: FontWeight,
    font_size_pt: f64,
) -> Option<CandidateFace> {
    let (bytes, face_index) = registry.font_bytes(face.key)?;
    let font_ref = FontRef::from_index(bytes.as_slice(), face_index).ok()?;
    let upem = font_ref.head().ok().map_or(0, |h| h.units_per_em());
    if upem == 0 {
        return None;
    }

    let is_native_symbol = detect_symbol_encoding(&face.family).is_some()
        || font_ref.charmap().is_symbol()
        || requested_family.eq_ignore_ascii_case(&face.family)
            && detect_symbol_encoding(requested_family).is_some();
    let supports_smcp = font_supports_smcp(&font_ref);
    let line_metrics = compute_line_metrics(
        &font_ref,
        &face,
        requested_family,
        weight.0,
        font_size_pt,
        upem,
    );

    Some(CandidateFace {
        face,
        requested_family: requested_family.to_owned(),
        is_native_symbol,
        supports_smcp,
        upem,
        line_metrics,
    })
}

pub(crate) fn compute_line_metrics(
    font_ref: &FontRef<'_>,
    face: &ResolvedFace,
    requested_family: &str,
    weight: u16,
    font_size_pt: f64,
    upem: u16,
) -> (f64, f64, f64) {
    if !font_size_pt.is_finite() || font_size_pt <= 0.0 || upem == 0 {
        return (0.0, 0.0, 0.0);
    }

    if let Some(ov) = face
        .metric_scale_to_requested
        .or_else(|| word_line_metrics_override(requested_family, weight))
        .or_else(|| word_line_metrics_override(&face.family, weight))
    {
        return (
            ov.ascent_ratio * font_size_pt,
            ov.descent_ratio * font_size_pt,
            ov.line_gap_ratio * font_size_pt,
        );
    }

    let scale = font_size_pt / f64::from(upem);
    let hhea_metrics = font_ref.hhea().ok().and_then(|hhea| {
        let asc = f64::from(hhea.ascender().to_i16());
        let desc = f64::from(hhea.descender().to_i16());
        let gap = f64::from(hhea.line_gap().to_i16());
        (asc != 0.0 || desc != 0.0).then_some((asc.max(0.0), (-desc).max(0.0), gap.max(0.0)))
    });

    // When OS/2 USE_TYPO_METRICS (bit 7) is clear, Word/Windows GDI positions baselines
    // using usWinAscent/usWinDescent rather than hhea ascender (notably Calibri's large hhea lineGap).
    if let Ok(os2) = font_ref.os2() {
        let win_asc = f64::from(os2.us_win_ascent());
        let win_desc = f64::from(os2.us_win_descent());
        let use_typo_metrics = (os2.fs_selection().bits() & 0x0080) != 0;
        if !use_typo_metrics && (win_asc > 0.0 || win_desc > 0.0) {
            let win_total = win_asc + win_desc;
            let ext_gap = hhea_metrics.map_or(0.0, |(h_asc, h_desc, h_gap)| {
                (h_asc + h_desc + h_gap - win_total).max(0.0)
            });
            return (win_asc * scale, win_desc * scale, ext_gap * scale);
        }
    }

    if let Some((asc, desc, gap)) = hhea_metrics {
        return (asc * scale, desc * scale, gap * scale);
    }

    if let Ok(os2) = font_ref.os2() {
        let asc = f64::from(os2.us_win_ascent());
        let desc = f64::from(os2.us_win_descent());
        return ((asc * scale).max(0.0), (desc * scale).max(0.0), 0.0);
    }

    (font_size_pt * 0.8, font_size_pt * 0.2, 0.0)
}

fn font_supports_smcp(font_ref: &FontRef<'_>) -> bool {
    let Ok(gsub) = font_ref.gsub() else {
        return false;
    };
    let Ok(feature_list) = gsub.feature_list() else {
        return false;
    };
    feature_list
        .feature_records()
        .iter()
        .any(|rec| rec.feature_tag() == skrifa::Tag::new(b"smcp"))
}

fn push_sub_run_char(
    charmaps: &[Option<skrifa::charmap::Charmap<'_>>],
    sub_runs: &mut Vec<SubRun>,
    utf16_offset: u32,
    eff_ch: char,
) {
    let current_idx = sub_runs.last().map(|sr| sr.cand_idx);
    let cand_idx = select_candidate_for_char(charmaps, eff_ch, current_idx);

    if let Some(last) = sub_runs.last_mut()
        && last.cand_idx == cand_idx
    {
        last.chars.push((utf16_offset, eff_ch));
    } else {
        sub_runs.push(SubRun {
            cand_idx,
            chars: vec![(utf16_offset, eff_ch)],
        });
    }
}

fn build_sub_runs(
    registry: &FontRegistry,
    candidates: &[CandidateFace],
    text: &str,
    remap_enc: Option<SymbolEncoding>,
    all_caps: bool,
) -> Vec<SubRun> {
    let loaded: Vec<Option<(FontData, u32)>> = candidates
        .iter()
        .map(|cand| registry.font_bytes(cand.face.key))
        .collect();
    let charmaps: Vec<Option<skrifa::charmap::Charmap<'_>>> = loaded
        .iter()
        .map(|entry| {
            let (bytes, face_index) = entry.as_ref()?;
            let font_ref = FontRef::from_index(bytes.as_slice(), *face_index).ok()?;
            Some(font_ref.charmap())
        })
        .collect();

    let mut sub_runs: Vec<SubRun> = Vec::new();
    let mut utf16_offset: u32 = 0;

    for ch in text.chars() {
        let char_utf16 = ch.len_utf16() as u32;
        if let Some(enc) = remap_enc {
            let eff_ch = remap_symbol_char(enc, ch);
            push_sub_run_char(&charmaps, &mut sub_runs, utf16_offset, eff_ch);
        } else if all_caps {
            for upper in ch.to_uppercase() {
                push_sub_run_char(&charmaps, &mut sub_runs, utf16_offset, upper);
            }
        } else {
            push_sub_run_char(&charmaps, &mut sub_runs, utf16_offset, ch);
        }
        utf16_offset = utf16_offset.saturating_add(char_utf16);
    }

    sub_runs
}

fn select_candidate_for_char(
    charmaps: &[Option<skrifa::charmap::Charmap<'_>>],
    ch: char,
    current_idx: Option<usize>,
) -> usize {
    if is_combining_or_ignorable(ch)
        && let Some(idx) = current_idx
    {
        return idx;
    }

    if let Some(idx) = current_idx
        && charmaps
            .get(idx)
            .and_then(Option::as_ref)
            .is_some_and(|cm| cm.map(ch).is_some())
    {
        return idx;
    }

    for (idx, cm) in charmaps.iter().enumerate() {
        if cm.as_ref().is_some_and(|m| m.map(ch).is_some()) {
            return idx;
        }
    }

    current_idx.unwrap_or(0)
}

fn is_combining_or_ignorable(ch: char) -> bool {
    Script::from(ch) == Script::Inherited
        || matches!(
            ch,
            '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        )
}

fn shape_sub_run_into(
    registry: &FontRegistry,
    cand: &CandidateFace,
    sub: &SubRun,
    is_rtl: bool,
    script: Script,
    opts: &ShapingOptions,
    out: &mut ShapedRun,
) -> Result<(), FontError> {
    let vars = opts.active_variations();
    let owned_hf;
    let cached_hf;
    let hf_font: &harfrust::Font = if vars.is_empty() {
        cached_hf = registry
            .cached_harfrust_font(cand.face.key)
            .ok_or_else(|| FontError::FontNotFound(cand.requested_family.clone()))?;
        &cached_hf
    } else {
        let (bytes, face_index) = registry
            .font_bytes(cand.face.key)
            .ok_or_else(|| FontError::FontNotFound(cand.requested_family.clone()))?;
        owned_hf = make_harfrust_font(&bytes, face_index, vars)?;
        &owned_hf
    };
    let ctx = SubRunShapeCtx {
        cand,
        hf_font,
        is_rtl,
        script,
        opts,
    };

    if opts.all_caps {
        shape_chunk(&ctx, &sub.chars, opts.font_size_pt, false, out)
    } else if opts.small_caps && !cand.supports_smcp {
        shape_synthetic_small_caps(&ctx, &sub.chars, out)
    } else {
        let use_smcp = opts.small_caps && cand.supports_smcp;
        shape_chunk(&ctx, &sub.chars, opts.font_size_pt, use_smcp, out)
    }
}

struct SmallCapsSegment {
    is_lower: bool,
    chars: Vec<(u32, char)>,
}

fn shape_synthetic_small_caps(
    ctx: &SubRunShapeCtx<'_>,
    chars: &[(u32, char)],
    out: &mut ShapedRun,
) -> Result<(), FontError> {
    let mut segments: Vec<SmallCapsSegment> = Vec::new();

    for &(cluster_utf16, ch) in chars {
        let is_lower = if is_combining_or_ignorable(ch) {
            segments.last().is_some_and(|seg| seg.is_lower)
        } else {
            ch.is_lowercase()
        };
        if segments.last().is_none_or(|seg| seg.is_lower != is_lower) {
            segments.push(SmallCapsSegment {
                is_lower,
                chars: Vec::new(),
            });
        }
        let seg = segments.last_mut().expect("segment just pushed");
        if is_lower {
            for upper in ch.to_uppercase() {
                seg.chars.push((cluster_utf16, upper));
            }
        } else {
            seg.chars.push((cluster_utf16, ch));
        }
    }

    if ctx.is_rtl && segments.len() > 1 {
        segments.reverse();
    }

    for seg in &segments {
        let size = if seg.is_lower {
            ctx.opts.font_size_pt * SMALL_CAPS_SCALE
        } else {
            ctx.opts.font_size_pt
        };
        shape_chunk(ctx, &seg.chars, size, false, out)?;
    }

    Ok(())
}

fn shape_chunk(
    ctx: &SubRunShapeCtx<'_>,
    chars: &[(u32, char)],
    effective_size_pt: f64,
    use_smcp: bool,
    out: &mut ShapedRun,
) -> Result<(), FontError> {
    let mut buffer = harfrust::Buffer::new();
    buffer.set_direction(if ctx.opts.vertical {
        harfrust::Direction::TopToBottom
    } else if ctx.is_rtl {
        harfrust::Direction::RightToLeft
    } else {
        harfrust::Direction::LeftToRight
    });
    let tag = harfrust::Tag::from_be_bytes(ctx.script.as_iso15924_tag().to_be_bytes());
    if let Some(hf_script) = harfrust::Script::from_iso15924_tag(tag) {
        buffer.set_script(Some(hf_script));
    }

    for &(cluster_utf16, ch) in chars {
        buffer.push(ch as u32, cluster_utf16);
    }

    let features = build_opentype_features(ctx.opts, use_smcp);
    let shaper_font = harfrust::ShaperFont::new(ctx.hf_font);
    let shape_opts = harfrust::ShapeOptions::new()
        .features(&features)
        .point_size(Some(effective_size_pt as f32));

    harfrust::shape(&shaper_font, &mut buffer, shape_opts).map_err(|err| {
        FontError::InvalidFontData(format!(
            "harfrust shaping failed for `{}`: {err:?}",
            ctx.cand.face.family
        ))
    })?;

    append_shaped_buffer(ctx.cand, &buffer, effective_size_pt, ctx.opts, out);
    Ok(())
}

fn ligature_flags(lig: OpenTypeLigatures) -> (bool, bool, bool, bool) {
    match lig {
        OpenTypeLigatures::None => (false, false, false, false),
        OpenTypeLigatures::Standard => (true, false, false, false),
        OpenTypeLigatures::Contextual => (false, true, false, false),
        OpenTypeLigatures::Historical => (false, false, true, false),
        OpenTypeLigatures::Discretional => (false, false, false, true),
        OpenTypeLigatures::StandardContextual => (true, true, false, false),
        OpenTypeLigatures::StandardHistorical => (true, false, true, false),
        OpenTypeLigatures::ContextualHistorical => (false, true, true, false),
        OpenTypeLigatures::StandardDiscretional => (true, false, false, true),
        OpenTypeLigatures::ContextualDiscretional => (false, true, false, true),
        OpenTypeLigatures::HistoricalDiscretional => (false, false, true, true),
        OpenTypeLigatures::StandardContextualHistorical => (true, true, true, false),
        OpenTypeLigatures::StandardContextualDiscretional => (true, true, false, true),
        OpenTypeLigatures::StandardHistoricalDiscretional => (true, false, true, true),
        OpenTypeLigatures::ContextualHistoricalDiscretional => (false, true, true, true),
        OpenTypeLigatures::All => (true, true, true, true),
    }
}

fn push_feature(features: &mut Vec<harfrust::Feature>, tag: &[u8; 4], value: u32) {
    features.push(harfrust::Feature::new(harfrust::Tag::new(tag), value, ..));
}

fn build_opentype_features(opts: &ShapingOptions, use_smcp: bool) -> Vec<harfrust::Feature> {
    let mut features = Vec::new();
    match opts.opentype.ligatures {
        Some(lig) => {
            let (std_lig, ctx_lig, hist_lig, disc_lig) = ligature_flags(lig);
            push_feature(&mut features, b"liga", u32::from(std_lig));
            push_feature(&mut features, b"clig", u32::from(ctx_lig));
            push_feature(&mut features, b"hlig", u32::from(hist_lig));
            push_feature(&mut features, b"dlig", u32::from(disc_lig));
        }
        None => {
            let liga_val = u32::from(opts.optional_ligatures);
            push_feature(&mut features, b"liga", liga_val);
            push_feature(&mut features, b"clig", liga_val);
        }
    }

    let calt_val = u32::from(
        opts.opentype
            .contextual_alternates
            .unwrap_or(opts.optional_ligatures),
    );
    push_feature(&mut features, b"calt", calt_val);

    let kern_val = u32::from(
        opts.kerning_min_pt
            .is_some_and(|min_pt| opts.font_size_pt >= min_pt),
    );
    push_feature(&mut features, b"kern", kern_val);

    match opts.opentype.num_form {
        OpenTypeNumForm::Default => {}
        OpenTypeNumForm::Lining => {
            push_feature(&mut features, b"lnum", 1);
            push_feature(&mut features, b"onum", 0);
        }
        OpenTypeNumForm::OldStyle => {
            push_feature(&mut features, b"lnum", 0);
            push_feature(&mut features, b"onum", 1);
        }
    }

    match opts.opentype.num_spacing {
        OpenTypeNumSpacing::Default => {}
        OpenTypeNumSpacing::Proportional => {
            push_feature(&mut features, b"pnum", 1);
            push_feature(&mut features, b"tnum", 0);
        }
        OpenTypeNumSpacing::Tabular => {
            push_feature(&mut features, b"pnum", 0);
            push_feature(&mut features, b"tnum", 1);
        }
    }

    let ss_mask = opts.opentype.masked_stylistic_sets();
    for idx in 0..20_u8 {
        if (ss_mask & (1 << idx)) != 0 {
            let num = idx + 1;
            let tag = [b's', b's', b'0' + (num / 10), b'0' + (num % 10)];
            push_feature(&mut features, &tag, 1);
        }
    }

    if use_smcp {
        push_feature(&mut features, b"smcp", 1);
    }
    if opts.vertical {
        push_feature(&mut features, b"vert", 1);
        push_feature(&mut features, b"vkrn", kern_val);
        if opts.use_vrt2 {
            push_feature(&mut features, b"vrt2", 1);
        }
    }
    features
}

/// Returns true if `font_spec` shapes `ch` to a distinct vertical presentation glyph under `vert`.
#[must_use]
pub fn font_substitutes_vert(
    registry: &FontRegistry,
    font_spec: &FontFallbackSpec<'_>,
    ch: char,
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
    let Ok(horz) = shape_run(registry, text, font_spec, false, script, &horz_opts) else {
        return false;
    };
    let Ok(vert) = shape_run(registry, text, font_spec, false, script, &vert_opts) else {
        return false;
    };
    horz.glyphs.len() == 1
        && vert.glyphs.len() == 1
        && vert.glyphs[0].glyph_id != 0
        && vert.glyphs[0].glyph_id != horz.glyphs[0].glyph_id
}

fn append_shaped_buffer(
    cand: &CandidateFace,
    buffer: &harfrust::Buffer,
    effective_size_pt: f64,
    opts: &ShapingOptions,
    out: &mut ShapedRun,
) {
    let unit_to_pt = effective_size_pt / f64::from(cand.upem);
    let char_scale = opts.char_scale_pct / 100.0;

    for (info, pos) in buffer
        .glyph_infos()
        .iter()
        .zip(buffer.glyph_positions().iter())
    {
        let (x_advance_pt, y_advance_pt, x_offset_pt, y_offset_pt) = if opts.vertical {
            let base_y_adv = if pos.y_advance != 0 {
                f64::from(pos.y_advance) * unit_to_pt
            } else {
                // Fallback vertical pitch when font lacks usable `vmtx`/`vhea` advance.
                -(cand.line_metrics.0 + cand.line_metrics.1).max(effective_size_pt)
            };
            let tracking = if base_y_adv != 0.0 {
                opts.tracking_pt
            } else {
                0.0
            };
            let y_adv = base_y_adv * char_scale - tracking;
            let x_adv = f64::from(pos.x_advance) * unit_to_pt;
            let x_off = f64::from(pos.x_offset) * unit_to_pt * char_scale;
            let y_off = f64::from(pos.y_offset) * unit_to_pt;
            (x_adv, y_adv, x_off, y_off)
        } else {
            let base_x_adv = f64::from(pos.x_advance) * unit_to_pt;
            let faux_bold_extra = if cand.face.faux_bold && base_x_adv > 0.0 {
                effective_size_pt * FAUX_BOLD_EM_RATIO
            } else {
                0.0
            };
            let tracking = if pos.x_advance != 0 {
                opts.tracking_pt
            } else {
                0.0
            };
            let x_adv = (base_x_adv + faux_bold_extra) * char_scale + tracking;
            let y_adv = f64::from(pos.y_advance) * unit_to_pt;
            let x_off = f64::from(pos.x_offset) * unit_to_pt * char_scale;
            let y_off = f64::from(pos.y_offset) * unit_to_pt;
            out.width_pt += x_adv;
            (x_adv, y_adv, x_off, y_off)
        };

        out.glyphs.push(ShapedGlyph {
            glyph_id: info.glyph_id,
            cluster_utf16: info.cluster,
            x_advance_pt,
            y_advance_pt,
            x_offset_pt,
            y_offset_pt,
        });
    }
}

pub(crate) fn make_harfrust_font(
    bytes: &FontData,
    face_index: u32,
    variations: &[FontVariationCoord],
) -> Result<harfrust::Font, FontError> {
    let blob = match bytes {
        FontData::Static(slice) => harfrust::font::Blob::from(*slice),
        FontData::Owned(arc) => {
            let shared: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(ArcBytes(Arc::clone(arc)));
            harfrust::font::Blob::from(shared)
        }
    };
    let font = harfrust::Font::new(blob, face_index).ok_or_else(|| {
        FontError::InvalidFontData(format!(
            "failed to load harfrust font at index {face_index}"
        ))
    })?;
    if variations.is_empty() {
        return Ok(font);
    }
    let vars = variations
        .iter()
        .filter(|coord| coord.value.is_finite())
        .map(|coord| (harfrust::Tag::new(&coord.tag), coord.value));
    Ok(font.instance_builder().variations(vars).build())
}

#[cfg(test)]
mod tests;
