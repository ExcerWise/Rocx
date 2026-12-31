#![forbid(unsafe_code)]

//! Layer 1 deterministic font registry, bundled Word metric twins, ODTTF de-obfuscation,
//! and legacy symbol font PUA remapping.

use rocx_contracts::EngineError;
use thiserror::Error;

pub mod embed;
pub mod limits;
pub mod math_metrics;
pub mod measurer;
pub mod metrics;
pub mod odttf;
pub mod registry;
pub mod script;
pub mod shaper;
pub mod symbol;
pub mod vertical;

pub use embed::{
    FontEmbedPermission, PreparedEmbeddedOdttf, deterministic_odttf_guid, inspect_embed_permission,
    obfuscate_odttf, prepare_embedded_odttf,
};
pub use limits::{
    DEFAULT_SHAPE_CACHE_CAPACITY, MAX_CUSTOM_METRIC_TWINS, MAX_EMBEDDED_FONT_BYTES,
    MAX_FALLBACK_CHAIN, MAX_PARAGRAPH_SHAPE_BYTES, MAX_REGISTERED_FACES,
    MAX_SHAPE_CACHE_TEXT_BYTES,
};
pub use math_metrics::{
    MathFontMetrics, MathGlyphAssembly, MathGlyphPartPlacement, MathStretchAxis, MathStretchedGlyph,
};
pub use measurer::{
    BorrowedTextMeasurer, CachedBorrowedTextMeasurer, ShapedTextMeasurer, TextMeasurer,
};
pub use metrics::{
    WordLineMetricsOverride, authored_average_width, authored_average_width_styled,
    metric_twin_family, word_line_metrics_override,
};
pub use odttf::{deobfuscate_odttf, parse_odttf_guid};
pub use registry::{
    DiscoveryMode, FontCapabilities, FontData, FontKey, FontRegistry, FontResolveQuery, FontStyle,
    FontWeight, NamedFontInstance, OpenTypeFeatureInfo, ResolvedFace, VariableAxisInfo,
};
pub use script::{
    FontFallbackSpec, Script, ScriptRun, WordFontSlot, char_script, script_iso15924_tag,
    segment_paragraph_runs,
};
pub use shaper::{
    GlyphSynthesis, ShapedFontSpan, ShapedGlyph, ShapedRun, ShapingOptions, font_substitutes_vert,
    shape_run,
};
pub use symbol::{SymbolEncoding, detect_symbol_encoding, remap_symbol_char};
pub use vertical::{
    BodyTextVertical, TextDirection, VerticalLayoutMode, VerticalOrientation,
    VerticalRunOrientation, resolve_char_run_orientation, uax50_vertical_orientation,
};

/// Errors produced by font decoding, validation, and registry operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FontError {
    /// Error lifted from Layer 0 contract validation or security boundaries.
    #[error(transparent)]
    Contract(#[from] EngineError),
    /// Malformed ODTTF `w:fontKey` GUID string.
    #[error("invalid ODTTF GUID: {0}")]
    InvalidGuid(String),
    /// Truncated, corrupted, or non-SFNT font buffer.
    #[error("invalid font data: {0}")]
    InvalidFontData(String),
    /// Font buffer or face collection exceeded configured resource caps.
    #[error("font resource limit exceeded: {0}")]
    ResourceLimitExceeded(String),
    /// Requested font family or key could not be resolved.
    #[error("font not found: {0}")]
    FontNotFound(String),
}

impl From<FontError> for EngineError {
    fn from(err: FontError) -> Self {
        match err {
            FontError::Contract(inner) => inner,
            FontError::InvalidGuid(msg) | FontError::FontNotFound(msg) => {
                Self::InvalidIdentifier(msg)
            }
            FontError::InvalidFontData(msg) => Self::SecurityViolation(msg),
            FontError::ResourceLimitExceeded(msg) => Self::ResourceLimitExceeded(msg),
        }
    }
}

#[cfg(test)]
mod tests;
