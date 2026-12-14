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
mod tests {
    use std::sync::Arc;

    use kurbo::Shape;
    use rocx_contracts::{
        FontVariationCoord, OpenTypeFeatureSettings, OpenTypeLigatures, OpenTypeNumForm,
        OpenTypeNumSpacing,
    };
    use unicode_script::Script;

    use super::{
        FontFallbackSpec, FontRegistry, GlyphSynthesis, SYSTEM_EA_FALLBACKS,
        SYSTEM_HANGUL_FALLBACKS, SYSTEM_SYMBOL_FALLBACKS, ShapingOptions, build_opentype_features,
        font_substitutes_vert, shape_run, system_fallbacks_for,
    };
    use crate::{
        DiscoveryMode, FontCapabilities, FontResolveQuery, FontWeight, NamedFontInstance,
        OpenTypeFeatureInfo, ShapedTextMeasurer, TextMeasurer, VariableAxisInfo,
    };

    fn sfnt_push_u16(buf: &mut Vec<u8>, v: u16) {
        buf.extend_from_slice(&v.to_be_bytes());
    }

    fn sfnt_push_i16(buf: &mut Vec<u8>, v: i16) {
        buf.extend_from_slice(&v.to_be_bytes());
    }

    fn sfnt_push_u32(buf: &mut Vec<u8>, v: u32) {
        buf.extend_from_slice(&v.to_be_bytes());
    }

    fn sfnt_build_os2() -> Vec<u8> {
        sfnt_build_os2_with_metrics(0x0040, 800, 200)
    }

    fn sfnt_build_os2_with_metrics(fs_selection: u16, win_asc: u16, win_desc: u16) -> Vec<u8> {
        let mut t = Vec::with_capacity(96);
        sfnt_push_u16(&mut t, 4); // version
        sfnt_push_i16(&mut t, 600); // xAvgCharWidth
        sfnt_push_u16(&mut t, 400); // usWeightClass
        sfnt_push_u16(&mut t, 5); // usWidthClass
        t.resize(58, 0);
        t.extend_from_slice(b"ROCX"); // achVendID (offset 58..62)
        sfnt_push_u16(&mut t, fs_selection); // offset 62..64
        sfnt_push_u16(&mut t, 0x0041); // usFirstCharIndex
        sfnt_push_u16(&mut t, 0x0041); // usLastCharIndex
        sfnt_push_i16(&mut t, 800); // sTypoAscender
        sfnt_push_i16(&mut t, -200); // sTypoDescender
        sfnt_push_i16(&mut t, 0); // sTypoLineGap
        sfnt_push_u16(&mut t, win_asc);
        sfnt_push_u16(&mut t, win_desc);
        sfnt_push_u32(&mut t, 0); // ulCodePageRange1
        sfnt_push_u32(&mut t, 0); // ulCodePageRange2
        sfnt_push_i16(&mut t, 500); // sxHeight
        sfnt_push_i16(&mut t, 700); // sCapHeight
        sfnt_push_u16(&mut t, 0); // usDefaultChar
        sfnt_push_u16(&mut t, 32); // usBreakChar
        sfnt_push_u16(&mut t, 0); // usMaxContext
        t
    }

    fn sfnt_build_cmap() -> Vec<u8> {
        let mut t = Vec::new();
        sfnt_push_u16(&mut t, 0); // version
        sfnt_push_u16(&mut t, 1); // numTables
        sfnt_push_u16(&mut t, 3); // platformID = Windows
        sfnt_push_u16(&mut t, 1); // encodingID = Unicode BMP
        sfnt_push_u32(&mut t, 12); // offset
        sfnt_push_u16(&mut t, 4); // format 4
        sfnt_push_u16(&mut t, 32); // length
        sfnt_push_u16(&mut t, 0); // language
        sfnt_push_u16(&mut t, 4); // segCountX2
        sfnt_push_u16(&mut t, 4); // searchRange
        sfnt_push_u16(&mut t, 1); // entrySelector
        sfnt_push_u16(&mut t, 0); // rangeShift
        sfnt_push_u16(&mut t, 0x0041); // endCode[0]
        sfnt_push_u16(&mut t, 0xFFFF); // endCode[1]
        sfnt_push_u16(&mut t, 0); // reservedPad
        sfnt_push_u16(&mut t, 0x0041); // startCode[0]
        sfnt_push_u16(&mut t, 0xFFFF); // startCode[1]
        sfnt_push_i16(&mut t, -64); // idDelta[0]: 0x41 -> gid 1
        sfnt_push_u16(&mut t, 1); // idDelta[1]: 0xFFFF -> gid 0
        sfnt_push_u16(&mut t, 0); // idRangeOffset[0]
        sfnt_push_u16(&mut t, 0); // idRangeOffset[1]
        t
    }

    fn sfnt_build_fvar() -> Vec<u8> {
        let mut t = Vec::new();
        sfnt_push_u16(&mut t, 1); // majorVersion
        sfnt_push_u16(&mut t, 0); // minorVersion
        sfnt_push_u16(&mut t, 16); // axesArrayOffset
        sfnt_push_u16(&mut t, 2); // reserved
        sfnt_push_u16(&mut t, 1); // axisCount
        sfnt_push_u16(&mut t, 20); // axisSize
        sfnt_push_u16(&mut t, 2); // instanceCount
        sfnt_push_u16(&mut t, 8); // instanceSize
        // Axis 0: wght [100, 400, 900]
        t.extend_from_slice(b"wght");
        sfnt_push_u32(&mut t, 100 << 16);
        sfnt_push_u32(&mut t, 400 << 16);
        sfnt_push_u32(&mut t, 900 << 16);
        sfnt_push_u16(&mut t, 0); // flags
        sfnt_push_u16(&mut t, 256); // axisNameID
        // Instance 0: Regular (400)
        sfnt_push_u16(&mut t, 257);
        sfnt_push_u16(&mut t, 0);
        sfnt_push_u32(&mut t, 400 << 16);
        // Instance 1: Bold (700)
        sfnt_push_u16(&mut t, 258);
        sfnt_push_u16(&mut t, 0);
        sfnt_push_u32(&mut t, 700 << 16);
        t
    }

    fn sfnt_build_glyf_and_loca() -> (Vec<u8>, Vec<u8>) {
        let mut glyf = Vec::new();
        // Glyph 1: 1-contour rectangle (100,0)->(100,700)->(500,700)->(500,0)
        sfnt_push_i16(&mut glyf, 1); // numberOfContours
        sfnt_push_i16(&mut glyf, 100); // xMin
        sfnt_push_i16(&mut glyf, 0); // yMin
        sfnt_push_i16(&mut glyf, 500); // xMax
        sfnt_push_i16(&mut glyf, 700); // yMax
        sfnt_push_u16(&mut glyf, 3); // endPtsOfContours[0]
        sfnt_push_u16(&mut glyf, 0); // instructionLength
        glyf.extend_from_slice(&[0x01, 0x01, 0x01, 0x01]); // on-curve, 16-bit x/y deltas
        for dx in [100i16, 0, 400, 0] {
            sfnt_push_i16(&mut glyf, dx);
        }
        for dy in [0i16, 700, 0, -700] {
            sfnt_push_i16(&mut glyf, dy);
        }
        let mut loca = Vec::new();
        sfnt_push_u16(&mut loca, 0);
        sfnt_push_u16(&mut loca, 0);
        sfnt_push_u16(&mut loca, (glyf.len() / 2) as u16);
        (glyf, loca)
    }

    fn sfnt_build_gvar() -> Vec<u8> {
        // Serialized delta data: all points (leading 0x00) + 8 points (4 outline + 4 phantom)
        let mut ser = Vec::new();
        ser.push(0x00); // PackedPointNumbers: 0 => all points
        ser.push(0x47); // DELTAS_ARE_WORDS | count=8
        for dx in [0i16, 0, 200, 200, 0, 200, 0, 0] {
            sfnt_push_i16(&mut ser, dx);
        }
        ser.push(0x87); // DELTAS_ARE_ZERO | count=8 (all Y deltas = 0)

        let mut glyph1_data = Vec::new();
        sfnt_push_u16(&mut glyph1_data, 1); // tupleVariationCount = 1
        sfnt_push_u16(&mut glyph1_data, 10); // dataOffset (4 + 6)
        sfnt_push_u16(&mut glyph1_data, ser.len() as u16); // variationDataSize
        sfnt_push_u16(&mut glyph1_data, 0xA000); // EMBEDDED_PEAK_TUPLE | PRIVATE_POINT_NUMBERS
        sfnt_push_u16(&mut glyph1_data, 0x4000); // F2Dot14(1.0) peak at wght=900
        glyph1_data.extend_from_slice(&ser);
        if glyph1_data.len() % 2 != 0 {
            glyph1_data.push(0);
        }

        let mut gvar = Vec::new();
        sfnt_push_u16(&mut gvar, 1); // majorVersion
        sfnt_push_u16(&mut gvar, 0); // minorVersion
        sfnt_push_u16(&mut gvar, 1); // axisCount
        sfnt_push_u16(&mut gvar, 0); // sharedTupleCount
        sfnt_push_u32(&mut gvar, 0); // sharedTuplesOffset
        sfnt_push_u16(&mut gvar, 2); // glyphCount
        sfnt_push_u16(&mut gvar, 0); // flags: 16-bit offsets / 2
        sfnt_push_u32(&mut gvar, 26); // glyphVariationDataArrayOffset
        sfnt_push_u16(&mut gvar, 0); // offset[0]
        sfnt_push_u16(&mut gvar, 0); // offset[1]
        sfnt_push_u16(&mut gvar, (glyph1_data.len() / 2) as u16); // offset[2]
        gvar.extend_from_slice(&glyph1_data);
        gvar
    }

    fn sfnt_build_name() -> Vec<u8> {
        let entries: &[(u16, &str)] = &[
            (1, "SyntheticVar"),
            (2, "Regular"),
            (256, "Weight"),
            (257, "Regular"),
            (258, "Bold"),
        ];
        let mut storage = Vec::new();
        let mut records = Vec::new();
        for &(name_id, text) in entries {
            let offset = storage.len() as u16;
            for unit in text.encode_utf16() {
                sfnt_push_u16(&mut storage, unit);
            }
            let len = storage.len() as u16 - offset;
            records.push((name_id, len, offset));
        }
        let mut t = Vec::new();
        sfnt_push_u16(&mut t, 0); // format
        sfnt_push_u16(&mut t, records.len() as u16);
        sfnt_push_u16(&mut t, (6 + records.len() * 12) as u16);
        for (name_id, len, offset) in records {
            sfnt_push_u16(&mut t, 3); // Windows
            sfnt_push_u16(&mut t, 1); // Unicode BMP
            sfnt_push_u16(&mut t, 0x0409); // en-US
            sfnt_push_u16(&mut t, name_id);
            sfnt_push_u16(&mut t, len);
            sfnt_push_u16(&mut t, offset);
        }
        t.extend_from_slice(&storage);
        t
    }

    fn build_synthetic_var_sfnt() -> Vec<u8> {
        build_synthetic_var_sfnt_with_os2(sfnt_build_os2(), (800, -200, 0))
    }

    fn build_synthetic_var_sfnt_with_os2(
        os2: Vec<u8>,
        (h_asc, h_desc, h_gap): (i16, i16, i16),
    ) -> Vec<u8> {
        let mut head = Vec::new();
        sfnt_push_u16(&mut head, 1);
        sfnt_push_u16(&mut head, 0);
        sfnt_push_u32(&mut head, 0x0001_0000);
        sfnt_push_u32(&mut head, 0);
        sfnt_push_u32(&mut head, 0x5F0F_3CF5);
        sfnt_push_u16(&mut head, 0x000B);
        sfnt_push_u16(&mut head, 1000); // upem
        head.extend_from_slice(&[0u8; 16]);
        sfnt_push_i16(&mut head, 0);
        sfnt_push_i16(&mut head, 0);
        sfnt_push_i16(&mut head, 700);
        sfnt_push_i16(&mut head, 700);
        sfnt_push_u16(&mut head, 0);
        sfnt_push_u16(&mut head, 8);
        sfnt_push_i16(&mut head, 2);
        sfnt_push_i16(&mut head, 0); // short loca
        sfnt_push_i16(&mut head, 0);

        let mut hhea = Vec::new();
        sfnt_push_u16(&mut hhea, 1);
        sfnt_push_u16(&mut hhea, 0);
        sfnt_push_i16(&mut hhea, h_asc);
        sfnt_push_i16(&mut hhea, h_desc);
        sfnt_push_i16(&mut hhea, h_gap);
        sfnt_push_u16(&mut hhea, 800);
        sfnt_push_i16(&mut hhea, 0);
        sfnt_push_i16(&mut hhea, 0);
        sfnt_push_i16(&mut hhea, 700);
        sfnt_push_i16(&mut hhea, 1);
        hhea.extend_from_slice(&[0u8; 14]);
        sfnt_push_u16(&mut hhea, 2);

        let mut hmtx = Vec::new();
        sfnt_push_u16(&mut hmtx, 500);
        sfnt_push_i16(&mut hmtx, 0);
        sfnt_push_u16(&mut hmtx, 600);
        sfnt_push_i16(&mut hmtx, 100);

        let mut maxp = Vec::new();
        sfnt_push_u32(&mut maxp, 0x0001_0000);
        sfnt_push_u16(&mut maxp, 2);
        sfnt_push_u16(&mut maxp, 4);
        sfnt_push_u16(&mut maxp, 1);
        sfnt_push_u16(&mut maxp, 0);
        sfnt_push_u16(&mut maxp, 0);
        sfnt_push_u16(&mut maxp, 2);
        maxp.resize(32, 0);

        let mut post = Vec::new();
        sfnt_push_u32(&mut post, 0x0003_0000);
        post.resize(32, 0);

        let (glyf, loca) = sfnt_build_glyf_and_loca();
        let tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
            (b"OS/2", os2),
            (b"cmap", sfnt_build_cmap()),
            (b"fvar", sfnt_build_fvar()),
            (b"glyf", glyf),
            (b"gvar", sfnt_build_gvar()),
            (b"head", head),
            (b"hhea", hhea),
            (b"hmtx", hmtx),
            (b"loca", loca),
            (b"maxp", maxp),
            (b"name", sfnt_build_name()),
            (b"post", post),
        ];

        let num_tables = tables.len() as u16;
        let mut out = Vec::new();
        sfnt_push_u32(&mut out, 0x0001_0000);
        sfnt_push_u16(&mut out, num_tables);
        sfnt_push_u16(&mut out, 128);
        sfnt_push_u16(&mut out, 3);
        sfnt_push_u16(&mut out, 64);

        let dir_end = 12 + tables.len() * 16;
        let mut offset = dir_end;
        let mut payload = Vec::new();
        for (tag, mut data) in tables {
            let len = data.len() as u32;
            while data.len() % 4 != 0 {
                data.push(0);
            }
            out.extend_from_slice(tag);
            sfnt_push_u32(&mut out, 0);
            sfnt_push_u32(&mut out, offset as u32);
            sfnt_push_u32(&mut out, len);
            offset += data.len();
            payload.extend_from_slice(&data);
        }
        out.extend_from_slice(&payload);
        out
    }

    fn assert_carlito_and_opentype_features(registry: &FontRegistry) {
        let carlito_caps: FontCapabilities = registry.inspect_font_capabilities("Carlito");
        assert_eq!(carlito_caps.family, "Carlito");
        assert!(
            carlito_caps
                .open_type_features
                .iter()
                .any(|f: &OpenTypeFeatureInfo| &f.tag == b"liga" && !f.name.is_empty())
        );
        assert!(carlito_caps.variation_axes.is_empty());

        let default_liga_opts = ShapingOptions {
            optional_ligatures: true,
            ..ShapingOptions::default()
        };
        let default_feats = build_opentype_features(&default_liga_opts, false);
        for tag in [b"liga", b"clig", b"calt"] {
            assert!(
                default_feats
                    .iter()
                    .any(|f| f.tag == harfrust::Tag::new(tag) && f.value == 1)
            );
        }

        let ot_opts = ShapingOptions {
            opentype: OpenTypeFeatureSettings {
                ligatures: Some(OpenTypeLigatures::All),
                num_form: OpenTypeNumForm::OldStyle,
                num_spacing: OpenTypeNumSpacing::Tabular,
                contextual_alternates: Some(false),
                stylistic_sets: (1 << 0) | (1 << 3), // ss01 + ss04
            },
            ..ShapingOptions::default()
        };
        let ot_feats = build_opentype_features(&ot_opts, false);
        for (tag, val) in [
            (b"liga", 1),
            (b"clig", 1),
            (b"hlig", 1),
            (b"dlig", 1),
            (b"onum", 1),
            (b"tnum", 1),
            (b"ss01", 1),
            (b"ss04", 1),
            (b"calt", 0),
            (b"lnum", 0),
            (b"pnum", 0),
        ] {
            assert!(
                ot_feats
                    .iter()
                    .any(|f| f.tag == harfrust::Tag::new(tag) && f.value == val),
                "unexpected value for feature {}",
                std::str::from_utf8(tag).unwrap_or("?")
            );
        }
    }

    fn assert_variable_shaping_and_caching(mut registry: FontRegistry) {
        let var_key = registry
            .register_font_bytes(None, build_synthetic_var_sfnt(), 0)
            .expect("register synthetic variable SFNT");
        let var_caps = registry.inspect_font_capabilities("SyntheticVar");
        assert_eq!(var_caps.variation_axes.len(), 1);
        let axis: &VariableAxisInfo = &var_caps.variation_axes[0];
        assert_eq!(&axis.tag, b"wght");
        assert_eq!(axis.name, "Weight");
        assert_eq!(
            (axis.min_value, axis.default_value, axis.max_value),
            (100.0, 400.0, 900.0)
        );
        assert_eq!(var_caps.named_instances.len(), 2);
        let bold_inst: &NamedFontInstance = &var_caps.named_instances[1];
        assert_eq!(bold_inst.name, "Bold");
        assert_eq!(
            bold_inst.coords,
            vec![FontVariationCoord::new(*b"wght", 700.0).unwrap()]
        );

        let w400 = [FontVariationCoord::new(*b"wght", 400.0).unwrap()];
        let w700 = [FontVariationCoord::new(*b"wght", 700.0).unwrap()];
        let path_400 = registry
            .glyph_outline_with_variations(var_key, 1, 20.0, &w400)
            .expect("outline at wght=400");
        let path_700 = registry
            .glyph_outline_with_variations(var_key, 1, 20.0, &w700)
            .expect("outline at wght=700");
        assert!(path_700.bounding_box().x1 > path_400.bounding_box().x1);

        let styled_700 = registry
            .glyph_outline_styled_with_variations(
                var_key,
                1,
                20.0,
                GlyphSynthesis {
                    faux_bold: false,
                    faux_italic: true,
                },
                &w700,
            )
            .expect("styled outline at wght=700");
        assert_ne!(styled_700.elements(), path_700.elements());

        let var_spec = FontFallbackSpec {
            ascii: Some("SyntheticVar"),
            h_ansi: Some("SyntheticVar"),
            ..Default::default()
        };
        let mut opts_400 = ShapingOptions {
            font_size_pt: 20.0,
            ..ShapingOptions::default()
        };
        opts_400.with_variations(&w400);
        let mut opts_700 = opts_400;
        opts_700.with_variations(&w700);
        assert_eq!(opts_400.active_variations(), &w400);
        assert_eq!(opts_700.active_variations(), &w700);

        let shaped_400 = shape_run(&registry, "A", &var_spec, false, Script::Latin, &opts_400)
            .expect("shape wght=400");
        let shaped_700 = shape_run(&registry, "A", &var_spec, false, Script::Latin, &opts_700)
            .expect("shape wght=700");
        assert!(shaped_700.width_pt > shaped_400.width_pt);

        let measurer = ShapedTextMeasurer::new(Arc::new(registry));
        let m1 = measurer
            .shape_text("A", &var_spec, false, Script::Latin, &opts_400)
            .expect("cache wght=400");
        let m2 = measurer
            .shape_text("A", &var_spec, false, Script::Latin, &opts_700)
            .expect("cache wght=700");
        let mut opts_ot = opts_400;
        opts_ot.opentype.num_form = OpenTypeNumForm::OldStyle;
        let m3 = measurer
            .shape_text("A", &var_spec, false, Script::Latin, &opts_ot)
            .expect("cache ot");
        assert_eq!(measurer.cache_len(), 3);
        assert!(m2.width_pt > m1.width_pt);
        assert_eq!(m3.width_pt, m1.width_pt);
    }

    #[test]
    fn opentype_features_and_variable_axes_shape_inspect_and_cache_deterministically() {
        let registry = FontRegistry::new(DiscoveryMode::BundledOnly);
        assert_carlito_and_opentype_features(&registry);
        assert_variable_shaping_and_caching(registry);

        // Touch FontResolveQuery & FontWeight imports used by test cleanly.
        let _ = FontResolveQuery {
            family: "Carlito",
            weight: FontWeight::NORMAL,
            italic: false,
            fallback_chain: &[],
        };
    }

    #[test]
    fn opentype_features_edge_cases_and_variation_bounds() {
        use crate::{FontError, FontKey};

        let reg = FontRegistry::new(DiscoveryMode::BundledOnly);
        let missing = reg.inspect_font_capabilities("  NonExistentFamily  ");
        assert_eq!(missing.family, "NonExistentFamily");
        assert!(missing.open_type_features.is_empty());
        assert!(missing.variation_axes.is_empty());
        assert!(missing.named_instances.is_empty());
        assert!(
            reg.glyph_outline_with_variations(FontKey(u64::MAX), 1, 12.0, &[])
                .is_none()
        );
        assert!(
            reg.glyph_outline_with_variations(FontKey(u64::MAX), 1, f32::NAN, &[])
                .is_none()
        );

        let all_lig_variants = [
            (OpenTypeLigatures::None, [0, 0, 0, 0]),
            (OpenTypeLigatures::Standard, [1, 0, 0, 0]),
            (OpenTypeLigatures::Contextual, [0, 1, 0, 0]),
            (OpenTypeLigatures::Historical, [0, 0, 1, 0]),
            (OpenTypeLigatures::Discretional, [0, 0, 0, 1]),
            (OpenTypeLigatures::StandardContextual, [1, 1, 0, 0]),
            (OpenTypeLigatures::StandardHistorical, [1, 0, 1, 0]),
            (OpenTypeLigatures::ContextualHistorical, [0, 1, 1, 0]),
            (OpenTypeLigatures::StandardDiscretional, [1, 0, 0, 1]),
            (OpenTypeLigatures::ContextualDiscretional, [0, 1, 0, 1]),
            (OpenTypeLigatures::HistoricalDiscretional, [0, 0, 1, 1]),
            (
                OpenTypeLigatures::StandardContextualHistorical,
                [1, 1, 1, 0],
            ),
            (
                OpenTypeLigatures::StandardContextualDiscretional,
                [1, 1, 0, 1],
            ),
            (
                OpenTypeLigatures::StandardHistoricalDiscretional,
                [1, 0, 1, 1],
            ),
            (
                OpenTypeLigatures::ContextualHistoricalDiscretional,
                [0, 1, 1, 1],
            ),
            (OpenTypeLigatures::All, [1, 1, 1, 1]),
        ];
        for (variant, expected) in all_lig_variants {
            let opts = ShapingOptions {
                opentype: OpenTypeFeatureSettings {
                    ligatures: Some(variant),
                    num_form: OpenTypeNumForm::Lining,
                    num_spacing: OpenTypeNumSpacing::Proportional,
                    contextual_alternates: Some(true),
                    stylistic_sets: 1 << 19, // ss20
                },
                ..ShapingOptions::default()
            };
            let feats = build_opentype_features(&opts, true);
            for (tag, val) in [b"liga", b"clig", b"hlig", b"dlig"]
                .into_iter()
                .zip(expected)
            {
                assert!(
                    feats
                        .iter()
                        .any(|f| f.tag == harfrust::Tag::new(tag) && f.value == val)
                );
            }
            assert!(
                feats
                    .iter()
                    .any(|f| f.tag == harfrust::Tag::new(b"lnum") && f.value == 1)
            );
            assert!(
                feats
                    .iter()
                    .any(|f| f.tag == harfrust::Tag::new(b"pnum") && f.value == 1)
            );
            assert!(
                feats
                    .iter()
                    .any(|f| f.tag == harfrust::Tag::new(b"ss20") && f.value == 1)
            );
            assert!(
                feats
                    .iter()
                    .any(|f| f.tag == harfrust::Tag::new(b"smcp") && f.value == 1)
            );
        }

        let many = vec![FontVariationCoord::new(*b"wght", 400.0).unwrap(); 10];
        let mut opts = ShapingOptions::default();
        opts.with_variations(&many);
        assert_eq!(opts.active_variations().len(), 8);

        opts.variations[0] = FontVariationCoord {
            tag: *b"wght",
            value: f32::NAN,
        };
        let spec = FontFallbackSpec {
            ascii: Some("Calibri"),
            h_ansi: Some("Calibri"),
            ..Default::default()
        };
        assert!(matches!(
            shape_run(&reg, "A", &spec, false, Script::Latin, &opts),
            Err(FontError::Contract(_))
        ));

        let measurer = ShapedTextMeasurer::new(Arc::new(reg));
        let mut opts_p0 = ShapingOptions::default();
        opts_p0.with_variations(&[FontVariationCoord::new(*b"wght", 0.0).unwrap()]);
        let mut opts_n0 = ShapingOptions::default();
        opts_n0.with_variations(&[FontVariationCoord::new(*b"wght", -0.0).unwrap()]);
        let _ = measurer
            .shape_text("A", &spec, false, Script::Latin, &opts_p0)
            .unwrap();
        let _ = measurer
            .shape_text("A", &spec, false, Script::Latin, &opts_n0)
            .unwrap();
        assert_eq!(measurer.cache_len(), 1);
    }

    #[test]
    fn shape_run_preloaded_charmaps_and_cached_shaper_produce_identical_output() {
        let reg = FontRegistry::new(DiscoveryMode::BundledOnly);
        let spec = FontFallbackSpec {
            ascii: Some("Consolas"),
            h_ansi: Some("Calibri"),
            cs: Some("Segoe UI"),
            ..Default::default()
        };
        let opts = ShapingOptions {
            font_size_pt: 11.0,
            ..ShapingOptions::default()
        };
        let first = shape_run(
            &reg,
            "Hello\u{200B} World 123",
            &spec,
            false,
            Script::Latin,
            &opts,
        )
        .expect("first shape");
        let second = shape_run(
            &reg,
            "Hello\u{200B} World 123",
            &spec,
            false,
            Script::Latin,
            &opts,
        )
        .expect("cached harfrust shape");
        assert_eq!(first, second);
        assert!(first.glyphs.len() >= 10);
        assert!(!first.font_spans.is_empty());
    }

    #[test]
    fn hangul_system_fallbacks_route_to_korean_font_chain() {
        let expected = [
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
        let fallbacks = system_fallbacks_for(Script::Hangul, None);
        assert_eq!(fallbacks, SYSTEM_HANGUL_FALLBACKS);
        assert_eq!(fallbacks, &expected);
        assert!(fallbacks.contains(&"Malgun Gothic"));
        assert!(fallbacks.contains(&"Apple SD Gothic Neo"));
        assert!(fallbacks.contains(&"Noto Sans CJK KR"));

        assert_eq!(system_fallbacks_for(Script::Han, None), SYSTEM_EA_FALLBACKS);
        assert_eq!(
            system_fallbacks_for(Script::Hiragana, None),
            SYSTEM_EA_FALLBACKS
        );
        assert_eq!(
            system_fallbacks_for(Script::Katakana, None),
            SYSTEM_EA_FALLBACKS
        );
        assert_eq!(
            system_fallbacks_for(
                Script::Hangul,
                Some(crate::symbol::SymbolEncoding::Wingdings)
            ),
            SYSTEM_SYMBOL_FALLBACKS
        );
    }

    #[test]
    fn hangul_shape_text_resolves_system_glyphs_and_bundled_fallback_is_deterministic() {
        let spec = FontFallbackSpec::default();
        let opts = ShapingOptions {
            font_size_pt: 11.0,
            ..ShapingOptions::default()
        };
        let text = "한글 테스트";

        let bundled_reg = FontRegistry::new(DiscoveryMode::BundledOnly);
        let bundled_run = shape_run(&bundled_reg, text, &spec, false, Script::Hangul, &opts)
            .expect("bundled-only Hangul shape_run should not panic or fail");
        let bundled_measurer = ShapedTextMeasurer::new(Arc::new(bundled_reg));
        let bundled_first = bundled_measurer
            .shape_text(text, &spec, false, Script::Hangul, &opts)
            .expect("bundled-only Hangul shape_text should succeed");
        let bundled_second = bundled_measurer
            .shape_text(text, &spec, false, Script::Hangul, &opts)
            .expect("bundled-only Hangul cached shape_text should succeed");
        assert_eq!(bundled_run, bundled_first);
        assert_eq!(bundled_first, bundled_second);
        assert_eq!(bundled_first.glyphs.len(), text.chars().count());

        let sys_reg = FontRegistry::new(DiscoveryMode::BundledAndSystem);
        let has_system_korean_font = [
            "Malgun Gothic",
            "Apple SD Gothic Neo",
            "Noto Sans CJK KR",
            "Noto Sans KR",
            "NanumGothic",
        ]
        .iter()
        .any(|&family| {
            sys_reg
                .resolve(&FontResolveQuery {
                    family,
                    weight: FontWeight::NORMAL,
                    italic: false,
                    fallback_chain: &[],
                })
                .is_some()
        });

        let sys_run = shape_run(&sys_reg, text, &spec, false, Script::Hangul, &opts)
            .expect("system Hangul shape_run should succeed");
        let sys_measurer = ShapedTextMeasurer::new(Arc::new(sys_reg));
        let sys_measured = sys_measurer
            .shape_text(text, &spec, false, Script::Hangul, &opts)
            .expect("system Hangul shape_text should succeed");
        assert_eq!(sys_run, sys_measured);
        assert_eq!(sys_run.glyphs.len(), text.chars().count());

        if has_system_korean_font {
            assert!(
                sys_run.glyphs.iter().all(|g| g.glyph_id != 0),
                "expected non-zero glyph IDs for Hangul when system Korean font is installed, got {:?}",
                sys_run.glyphs
            );
        }
    }

    #[test]
    fn missing_latin_font_uses_classified_substitute_instead_of_cs_hijack() {
        for mode in [DiscoveryMode::BundledOnly, DiscoveryMode::BundledAndSystem] {
            let reg = FontRegistry::new(mode);
            let sans_spec = FontFallbackSpec {
                ascii: Some("Vestas Sans Standard"),
                h_ansi: Some("Vestas Sans Standard"),
                east_asia: Some("Calibri"),
                cs: Some("Times New Roman"),
                hint: None,
            };
            let run = shape_run(
                &reg,
                "Hello world",
                &sans_spec,
                false,
                Script::Latin,
                &ShapingOptions {
                    font_size_pt: 12.0,
                    ..ShapingOptions::default()
                },
            )
            .expect("missing sans shape");
            let expected_sans = if mode == DiscoveryMode::BundledOnly {
                reg.resolve(&FontResolveQuery {
                    family: "Carlito",
                    weight: FontWeight::NORMAL,
                    italic: false,
                    fallback_chain: &[],
                })
                .expect("Carlito")
                .key
            } else {
                reg.resolve(&FontResolveQuery {
                    family: "Calibri",
                    weight: FontWeight::NORMAL,
                    italic: false,
                    fallback_chain: &[],
                })
                .expect("Calibri")
                .key
            };
            assert_eq!(
                run.font_key, expected_sans,
                "missing Vestas Sans Standard must resolve to sans substitute in {mode:?}, not Times New Roman"
            );

            // Missing serif with sans w:cs still resolves to serif substitute.
            let serif_spec = FontFallbackSpec {
                ascii: Some("Custom Serif Pro"),
                h_ansi: Some("Custom Serif Pro"),
                east_asia: None,
                cs: Some("Arial"),
                hint: None,
            };
            let serif_run = shape_run(
                &reg,
                "Serif text",
                &serif_spec,
                false,
                Script::Latin,
                &ShapingOptions::default(),
            )
            .expect("missing serif shape");
            let serif_expected = if mode == DiscoveryMode::BundledOnly {
                reg.resolve(&FontResolveQuery {
                    family: "Liberation Serif",
                    weight: FontWeight::NORMAL,
                    italic: false,
                    fallback_chain: &[],
                })
                .expect("Liberation Serif")
                .key
            } else {
                reg.resolve(&FontResolveQuery {
                    family: "Times New Roman",
                    weight: FontWeight::NORMAL,
                    italic: false,
                    fallback_chain: &[],
                })
                .expect("Times New Roman")
                .key
            };
            assert_eq!(serif_run.font_key, serif_expected);

            // Missing monospace resolves to monospace substitute.
            let mono_spec = FontFallbackSpec {
                ascii: Some("Unknown Mono"),
                h_ansi: Some("Unknown Mono"),
                east_asia: None,
                cs: Some("Times New Roman"),
                hint: None,
            };
            let mono_run = shape_run(
                &reg,
                "code()",
                &mono_spec,
                false,
                Script::Latin,
                &ShapingOptions::default(),
            )
            .expect("missing mono shape");
            let mono_expected = if mode == DiscoveryMode::BundledOnly {
                reg.resolve(&FontResolveQuery {
                    family: "Liberation Mono",
                    weight: FontWeight::NORMAL,
                    italic: false,
                    fallback_chain: &[],
                })
                .expect("Liberation Mono")
                .key
            } else {
                reg.resolve(&FontResolveQuery {
                    family: "Courier New",
                    weight: FontWeight::NORMAL,
                    italic: false,
                    fallback_chain: &[],
                })
                .expect("Courier New")
                .key
            };
            assert_eq!(mono_run.font_key, mono_expected);

            // Missing bold sans resolves bold sans face.
            let bold_spec = FontFallbackSpec {
                ascii: Some("Vestas Sans Bold"),
                h_ansi: Some("Vestas Sans Bold"),
                cs: Some("Times New Roman"),
                ..Default::default()
            };
            let bold_run = shape_run(
                &reg,
                "Heading",
                &bold_spec,
                false,
                Script::Latin,
                &ShapingOptions {
                    font_size_pt: 14.0,
                    bold: true,
                    ..ShapingOptions::default()
                },
            )
            .expect("missing bold sans shape");
            let expected_bold_sans = if mode == DiscoveryMode::BundledOnly {
                reg.resolve(&FontResolveQuery {
                    family: "Carlito",
                    weight: FontWeight::BOLD,
                    italic: false,
                    fallback_chain: &[],
                })
                .expect("Carlito bold")
                .key
            } else {
                reg.resolve(&FontResolveQuery {
                    family: "Calibri",
                    weight: FontWeight::BOLD,
                    italic: false,
                    fallback_chain: &[],
                })
                .expect("Calibri bold")
                .key
            };
            assert_eq!(bold_run.font_key, expected_bold_sans);

            // ComplexScript still prioritizes w:cs.
            let cs_run = shape_run(
                &reg,
                "שלום",
                &FontFallbackSpec {
                    ascii: Some("Vestas Sans Standard"),
                    h_ansi: Some("Vestas Sans Standard"),
                    cs: Some("Times New Roman"),
                    ..Default::default()
                },
                true,
                Script::Hebrew,
                &ShapingOptions::default(),
            )
            .expect("CS shape");
            assert_ne!(cs_run.font_key, expected_sans);
        }
    }

    #[test]
    fn compute_line_metrics_uses_win_ascent_unless_use_typo_metrics_is_set() {
        use super::{FontKey, FontRef, ResolvedFace, compute_line_metrics};
        let dummy_face = ResolvedFace {
            key: FontKey(0),
            family: "SyntheticCalibrated".into(),
            faux_bold: false,
            faux_italic: false,
            metric_scale_to_requested: None,
        };

        // USE_TYPO_METRICS (0x0080) clear: mirrors Calibri/Word (usWinAscent/usWinDescent + gap).
        let bytes_win = build_synthetic_var_sfnt_with_os2(
            sfnt_build_os2_with_metrics(0x0040, 950, 250),
            (750, -250, 220),
        );
        let font_win = FontRef::from_index(&bytes_win, 0).expect("font_win");
        let (asc_w, desc_w, gap_w) =
            compute_line_metrics(&font_win, &dummy_face, "SyntheticCalibrated", 400, 12.0, 1000);
        assert!((asc_w - 11.4).abs() < 1e-6);
        assert!((desc_w - 3.0).abs() < 1e-6);
        assert!((gap_w - 0.24).abs() < 1e-6);
        assert!(((asc_w + desc_w + gap_w) - 14.64).abs() < 1e-6);

        // USE_TYPO_METRICS (0x0080) set: falls back to hhea vertical metrics.
        let bytes_typo = build_synthetic_var_sfnt_with_os2(
            sfnt_build_os2_with_metrics(0x00C0, 950, 250),
            (750, -250, 220),
        );
        let font_typo = FontRef::from_index(&bytes_typo, 0).expect("font_typo");
        let (asc_t, desc_t, gap_t) =
            compute_line_metrics(&font_typo, &dummy_face, "SyntheticCalibrated", 400, 12.0, 1000);
        assert!((asc_t - 9.0).abs() < 1e-6);
        assert!((desc_t - 3.0).abs() < 1e-6);
        assert!((gap_t - 2.64).abs() < 1e-6);
    }

    #[test]
    fn vertical_shaping_produces_negative_y_advances_and_nonzero_vertical_advance() {
        let reg = FontRegistry::new(DiscoveryMode::BundledOnly);
        let spec = FontFallbackSpec {
            ascii: Some("Carlito"),
            east_asia: Some("Carlito"),
            ..Default::default()
        };
        let horz_opts = ShapingOptions {
            font_size_pt: 12.0,
            ..Default::default()
        };
        let vert_opts = ShapingOptions {
            font_size_pt: 12.0,
            vertical: true,
            ..Default::default()
        };
        let horz = shape_run(&reg, "ABC", &spec, false, Script::Latin, &horz_opts)
            .expect("horizontal shape");
        let vert = shape_run(&reg, "ABC", &spec, false, Script::Latin, &vert_opts)
            .expect("vertical shape");
        assert_eq!(horz.vertical_advance_pt(), 0.0);
        assert!(!horz.is_vertical);
        assert!(horz.width_pt > 0.0);
        assert!(vert.is_vertical);
        assert_eq!(vert.width_pt, 0.0);
        assert!(vert.vertical_advance_pt() > 0.0);
        assert_eq!(vert.glyphs.len(), 3);
        for g in &vert.glyphs {
            assert!(g.y_advance_pt < 0.0, "expected negative y_advance_pt, got {g:?}");
        }
        // Horizontal and vertical GIDs match on Carlito (no GSUB `vert`), so Tr fallback triggers.
        assert!(!font_substitutes_vert(&reg, &spec, 'A', Script::Latin, &horz_opts));
    }

    fn sfnt_build_vert_gsub() -> Vec<u8> {
        let mut t = Vec::new();
        // GSUB v1.0 header
        sfnt_push_u32(&mut t, 0x0001_0000);
        sfnt_push_u16(&mut t, 10); // scriptListOffset
        sfnt_push_u16(&mut t, 30); // featureListOffset
        sfnt_push_u16(&mut t, 44); // lookupListOffset
        // ScriptList (offset 10)
        sfnt_push_u16(&mut t, 1); // scriptCount
        t.extend_from_slice(b"DFLT");
        sfnt_push_u16(&mut t, 8); // scriptOffset (10 + 8 = 18)
        // Script (offset 18)
        sfnt_push_u16(&mut t, 4); // defaultLangSysOffset (18 + 4 = 22)
        sfnt_push_u16(&mut t, 0); // langSysCount
        // LangSys (offset 22)
        sfnt_push_u16(&mut t, 0); // lookupOrder
        sfnt_push_u16(&mut t, 0xFFFF); // requiredFeatureIndex
        sfnt_push_u16(&mut t, 1); // featureIndexCount
        sfnt_push_u16(&mut t, 0); // featureIndices[0]
        // FeatureList (offset 30)
        sfnt_push_u16(&mut t, 1); // featureCount
        t.extend_from_slice(b"vert");
        sfnt_push_u16(&mut t, 8); // featureOffset (30 + 8 = 38)
        // Feature (offset 38)
        sfnt_push_u16(&mut t, 0); // featureParamsOffset
        sfnt_push_u16(&mut t, 1); // lookupIndexCount
        sfnt_push_u16(&mut t, 0); // lookupListIndices[0]
        // LookupList (offset 44)
        sfnt_push_u16(&mut t, 1); // lookupCount
        sfnt_push_u16(&mut t, 4); // lookups[0] (44 + 4 = 48)
        // Lookup (offset 48)
        sfnt_push_u16(&mut t, 1); // lookupType = SingleSubst
        sfnt_push_u16(&mut t, 0); // lookupFlag
        sfnt_push_u16(&mut t, 1); // subTableCount
        sfnt_push_u16(&mut t, 8); // subtableOffsets[0] (48 + 8 = 56)
        // SingleSubstFormat1 (offset 56)
        sfnt_push_u16(&mut t, 1); // substFormat = 1
        sfnt_push_u16(&mut t, 6); // coverageOffset (56 + 6 = 62)
        sfnt_push_i16(&mut t, 1); // deltaGlyphID: gid 1 -> gid 2
        // CoverageFormat1 (offset 62)
        sfnt_push_u16(&mut t, 1); // coverageFormat = 1
        sfnt_push_u16(&mut t, 1); // glyphCount = 1
        sfnt_push_u16(&mut t, 1); // glyphArray[0] = gid 1
        t
    }

    fn build_synthetic_vert_gsub_sfnt() -> Vec<u8> {
        // Minimal 3-glyph font ("SyntheticVert") mapping U+0028 '(' and U+300C '「' to GID 1
        // with a GSUB `vert` lookup substituting GID 1 -> GID 2.
        let mut head = Vec::new();
        sfnt_push_u16(&mut head, 1);
        sfnt_push_u16(&mut head, 0);
        sfnt_push_u32(&mut head, 0x0001_0000);
        sfnt_push_u32(&mut head, 0);
        sfnt_push_u32(&mut head, 0x5F0F_3CF5);
        sfnt_push_u16(&mut head, 0x000B);
        sfnt_push_u16(&mut head, 1000);
        head.extend_from_slice(&[0u8; 16]);
        sfnt_push_i16(&mut head, 0);
        sfnt_push_i16(&mut head, 0);
        sfnt_push_i16(&mut head, 700);
        sfnt_push_i16(&mut head, 700);
        sfnt_push_u16(&mut head, 0);
        sfnt_push_u16(&mut head, 8);
        sfnt_push_i16(&mut head, 2);
        sfnt_push_i16(&mut head, 0); // short loca
        sfnt_push_i16(&mut head, 0);

        let mut hhea = Vec::new();
        sfnt_push_u16(&mut hhea, 1);
        sfnt_push_u16(&mut hhea, 0);
        sfnt_push_i16(&mut hhea, 800);
        sfnt_push_i16(&mut hhea, -200);
        sfnt_push_i16(&mut hhea, 0);
        sfnt_push_u16(&mut hhea, 1000);
        sfnt_push_i16(&mut hhea, 0);
        sfnt_push_i16(&mut hhea, 0);
        sfnt_push_i16(&mut hhea, 700);
        sfnt_push_i16(&mut hhea, 1);
        hhea.extend_from_slice(&[0u8; 14]);
        sfnt_push_u16(&mut hhea, 3); // numberOfHMetrics = 3

        let mut hmtx = Vec::new();
        for adv in [500u16, 1000, 1000] {
            sfnt_push_u16(&mut hmtx, adv);
            sfnt_push_i16(&mut hmtx, 50);
        }

        let mut maxp = Vec::new();
        sfnt_push_u32(&mut maxp, 0x0001_0000);
        sfnt_push_u16(&mut maxp, 3); // numGlyphs = 3
        sfnt_push_u16(&mut maxp, 4);
        sfnt_push_u16(&mut maxp, 1);
        maxp.resize(32, 0);

        let mut cmap = Vec::new();
        sfnt_push_u16(&mut cmap, 0);
        sfnt_push_u16(&mut cmap, 1);
        sfnt_push_u16(&mut cmap, 3);
        sfnt_push_u16(&mut cmap, 1);
        sfnt_push_u32(&mut cmap, 12);
        // Format 4 with 3 segments: 0x0028, 0x300C, 0xFFFF
        sfnt_push_u16(&mut cmap, 4);
        sfnt_push_u16(&mut cmap, 40);
        sfnt_push_u16(&mut cmap, 0);
        sfnt_push_u16(&mut cmap, 6); // segCountX2 = 3*2
        sfnt_push_u16(&mut cmap, 4);
        sfnt_push_u16(&mut cmap, 1);
        sfnt_push_u16(&mut cmap, 2);
        sfnt_push_u16(&mut cmap, 0x0028);
        sfnt_push_u16(&mut cmap, 0x300C);
        sfnt_push_u16(&mut cmap, 0xFFFF);
        sfnt_push_u16(&mut cmap, 0); // reservedPad
        sfnt_push_u16(&mut cmap, 0x0028);
        sfnt_push_u16(&mut cmap, 0x300C);
        sfnt_push_u16(&mut cmap, 0xFFFF);
        sfnt_push_i16(&mut cmap, 1 - 0x0028);
        sfnt_push_i16(&mut cmap, 1 - 0x300C);
        sfnt_push_u16(&mut cmap, 1);
        sfnt_push_u16(&mut cmap, 0);
        sfnt_push_u16(&mut cmap, 0);
        sfnt_push_u16(&mut cmap, 0);

        // Minimal 1-contour box shared by GID 1 and GID 2
        let mut box_glyph = Vec::new();
        sfnt_push_i16(&mut box_glyph, 1);
        sfnt_push_i16(&mut box_glyph, 50);
        sfnt_push_i16(&mut box_glyph, 0);
        sfnt_push_i16(&mut box_glyph, 700);
        sfnt_push_i16(&mut box_glyph, 700);
        sfnt_push_u16(&mut box_glyph, 3);
        sfnt_push_u16(&mut box_glyph, 0);
        box_glyph.extend_from_slice(&[0x01, 0x01, 0x01, 0x01]);
        sfnt_push_i16(&mut box_glyph, 50);
        sfnt_push_i16(&mut box_glyph, 650);
        sfnt_push_i16(&mut box_glyph, 0);
        sfnt_push_i16(&mut box_glyph, -650);
        sfnt_push_i16(&mut box_glyph, 0);
        sfnt_push_i16(&mut box_glyph, 700);
        sfnt_push_i16(&mut box_glyph, -650);
        sfnt_push_i16(&mut box_glyph, 0);
        while box_glyph.len() % 4 != 0 {
            box_glyph.push(0);
        }
        let g_words = (box_glyph.len() / 2) as u16;
        let mut glyf = Vec::new();
        glyf.extend_from_slice(&box_glyph);
        glyf.extend_from_slice(&box_glyph);
        let mut loca = Vec::new();
        sfnt_push_u16(&mut loca, 0);
        sfnt_push_u16(&mut loca, 0);
        sfnt_push_u16(&mut loca, g_words);
        sfnt_push_u16(&mut loca, g_words * 2);

        let mut name = Vec::new();
        let mut storage = Vec::new();
        let entries: &[(u16, &str)] = &[(1, "SyntheticVert"), (2, "Regular")];
        let mut records = Vec::new();
        for &(id, s) in entries {
            let off = storage.len() as u16;
            for u in s.encode_utf16() {
                sfnt_push_u16(&mut storage, u);
            }
            let len = storage.len() as u16 - off;
            records.push((id, len, off));
        }
        sfnt_push_u16(&mut name, 0);
        sfnt_push_u16(&mut name, records.len() as u16);
        sfnt_push_u16(&mut name, (6 + records.len() * 12) as u16);
        for (id, len, off) in records {
            sfnt_push_u16(&mut name, 3);
            sfnt_push_u16(&mut name, 1);
            sfnt_push_u16(&mut name, 0x0409);
            sfnt_push_u16(&mut name, id);
            sfnt_push_u16(&mut name, len);
            sfnt_push_u16(&mut name, off);
        }
        name.extend_from_slice(&storage);

        let mut post = Vec::new();
        sfnt_push_u32(&mut post, 0x0003_0000);
        post.resize(32, 0);

        let tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
            (b"GSUB", sfnt_build_vert_gsub()),
            (b"OS/2", sfnt_build_os2()),
            (b"cmap", cmap),
            (b"glyf", glyf),
            (b"head", head),
            (b"hhea", hhea),
            (b"hmtx", hmtx),
            (b"loca", loca),
            (b"maxp", maxp),
            (b"name", name),
            (b"post", post),
        ];
        let mut out = Vec::new();
        sfnt_push_u32(&mut out, 0x0001_0000);
        sfnt_push_u16(&mut out, tables.len() as u16);
        sfnt_push_u16(&mut out, 128);
        sfnt_push_u16(&mut out, 3);
        sfnt_push_u16(&mut out, 48);
        let mut offset = 12 + tables.len() * 16;
        let mut payload = Vec::new();
        for (tag, mut data) in tables {
            let len = data.len() as u32;
            while data.len() % 4 != 0 {
                data.push(0);
            }
            out.extend_from_slice(tag);
            sfnt_push_u32(&mut out, 0);
            sfnt_push_u32(&mut out, offset as u32);
            sfnt_push_u32(&mut out, len);
            offset += data.len();
            payload.extend_from_slice(&data);
        }
        out.extend_from_slice(&payload);
        out
    }

    #[test]
    fn gsub_vert_feature_substitutes_glyph_and_isolates_cache_keys() {
        let mut reg = FontRegistry::new(DiscoveryMode::BundledOnly);
        reg.register_font_bytes(None, build_synthetic_vert_gsub_sfnt(), 0)
            .expect("register SyntheticVert");
        let spec = FontFallbackSpec {
            ascii: Some("SyntheticVert"),
            h_ansi: Some("SyntheticVert"),
            east_asia: Some("SyntheticVert"),
            ..Default::default()
        };
        let horz_opts = ShapingOptions {
            font_size_pt: 12.0,
            ..Default::default()
        };
        let vert_opts = ShapingOptions {
            font_size_pt: 12.0,
            vertical: true,
            ..Default::default()
        };
        let vrt2_opts = ShapingOptions {
            font_size_pt: 12.0,
            vertical: true,
            use_vrt2: true,
            ..Default::default()
        };

        assert!(font_substitutes_vert(&reg, &spec, '「', Script::Han, &horz_opts));
        let h_run = shape_run(&reg, "「", &spec, false, Script::Han, &horz_opts).expect("h");
        let v_run = shape_run(&reg, "「", &spec, false, Script::Han, &vert_opts).expect("v");
        assert_eq!(h_run.glyphs[0].glyph_id, 1);
        assert_eq!(v_run.glyphs[0].glyph_id, 2);

        let measurer = ShapedTextMeasurer::new(Arc::new(reg));
        assert!(measurer.supports_vert_subst('「', &spec, Script::Han, &horz_opts));
        let m_h = measurer.shape_text("「", &spec, false, Script::Han, &horz_opts).unwrap();
        let m_v = measurer.shape_text("「", &spec, false, Script::Han, &vert_opts).unwrap();
        let m_v2 = measurer.shape_text("「", &spec, false, Script::Han, &vrt2_opts).unwrap();
        assert_eq!(measurer.cache_len(), 3);
        assert_eq!(m_h.glyphs[0].glyph_id, 1);
        assert_eq!(m_v.glyphs[0].glyph_id, 2);
        assert_eq!(m_v2.glyphs[0].glyph_id, 2);
    }
}
