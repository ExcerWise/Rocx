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
    FontEmbedPermission, PreparedEmbeddedOdttf, deterministic_odttf_guid,
    inspect_embed_permission, obfuscate_odttf, prepare_embedded_odttf,
};
pub use limits::{
    DEFAULT_SHAPE_CACHE_CAPACITY, MAX_CUSTOM_METRIC_TWINS, MAX_EMBEDDED_FONT_BYTES,
    MAX_FALLBACK_CHAIN, MAX_PARAGRAPH_SHAPE_BYTES, MAX_REGISTERED_FACES,
    MAX_SHAPE_CACHE_TEXT_BYTES,
};
pub use math_metrics::{
    MathFontMetrics, MathGlyphAssembly, MathGlyphPartPlacement, MathStretchAxis,
    MathStretchedGlyph,
};
pub use measurer::{BorrowedTextMeasurer, ShapedTextMeasurer, TextMeasurer};
pub use metrics::{
    WordLineMetricsOverride, authored_average_width, authored_average_width_styled,
    metric_twin_family, word_line_metrics_override,
};
pub use odttf::{deobfuscate_odttf, parse_odttf_guid};
pub use registry::{
    DiscoveryMode, FontCapabilities, FontData, FontKey, FontRegistry, FontResolveQuery, FontStyle,
    FontWeight, NamedFontInstance, OpenTypeFeatureInfo, ResolvedFace, VariableAxisInfo,
};
pub use script::{FontFallbackSpec, ScriptRun, WordFontSlot, segment_paragraph_runs};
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
mod tests {
    use kurbo::Shape;
    use skrifa::{FontRef, MetadataProvider};

    use super::{
        DiscoveryMode, EngineError, FontError, FontKey, FontRegistry, FontResolveQuery, FontWeight,
        MAX_EMBEDDED_FONT_BYTES, MAX_FALLBACK_CHAIN, MAX_REGISTERED_FACES, authored_average_width,
        authored_average_width_styled, deobfuscate_odttf, detect_symbol_encoding, parse_odttf_guid,
        remap_symbol_char, word_line_metrics_override,
    };

    #[test]
    fn bundled_only_resolves_word_metric_twins() {
        let registry = FontRegistry::new(DiscoveryMode::BundledOnly);
        assert_eq!(registry.face_count(), 26);

        let pairs = [
            ("Calibri", "Carlito"),
            ("Cambria", "Caladea"),
            ("Arial", "Liberation Sans"),
            ("Times New Roman", "Liberation Serif"),
            ("Courier New", "Liberation Mono"),
            ("Century Gothic", "TeX Gyre Adventor"),
            ("Segoe UI", "Selawik"),
        ];
        for (requested, expected) in pairs {
            let resolved = registry
                .resolve(&FontResolveQuery {
                    family: requested,
                    weight: FontWeight::NORMAL,
                    italic: false,
                    fallback_chain: &[],
                })
                .unwrap_or_else(|| panic!("expected bundled twin for {requested}"));
            assert_eq!(resolved.family.as_ref(), expected);
            assert!(!resolved.faux_bold);
            assert!(!resolved.faux_italic);
        }

        let segoe_italic = registry
            .resolve(&FontResolveQuery {
                family: "Segoe UI",
                weight: FontWeight::NORMAL,
                italic: true,
                fallback_chain: &[],
            })
            .expect("Segoe UI italic falls back to upright Selawik");
        assert_eq!(segoe_italic.family.as_ref(), "Selawik");
        assert!(segoe_italic.faux_italic);
        assert!(segoe_italic.metric_scale_to_requested.is_some());

        let cg_bold = registry
            .resolve(&FontResolveQuery {
                family: "Century Gothic",
                weight: FontWeight::BOLD,
                italic: false,
                fallback_chain: &[],
            })
            .expect("Century Gothic bold");
        let cg_metrics = cg_bold
            .metric_scale_to_requested
            .expect("Century Gothic override attached");
        assert!((cg_metrics.height_ratio() - 1.212_402_343_75).abs() < 1e-12);
    }

    #[test]
    fn bundled_keys_and_outlines_are_deterministic() {
        let reg_a = FontRegistry::new(DiscoveryMode::BundledOnly);
        let reg_b = FontRegistry::new(DiscoveryMode::BundledOnly);

        let query = FontResolveQuery {
            family: "Calibri",
            weight: FontWeight::BOLD,
            italic: true,
            fallback_chain: &[],
        };
        let face_a = reg_a.resolve(&query).expect("face_a");
        let face_b = reg_b.resolve(&query).expect("face_b");
        assert_eq!(face_a.key, face_b.key);
        assert!(reg_a.has_glyph(face_a.key, 'A'));
        assert!(!reg_a.has_glyph(face_a.key, '\u{F061}'));

        let font_ref =
            FontRef::from_index(include_bytes!("../assets/Carlito-BoldItalic.ttf"), 0).unwrap();
        let gid = font_ref.charmap().map('A').unwrap().to_u32();
        let path_a = reg_a
            .glyph_outline(face_a.key, gid, 12.0)
            .expect("glyph outline for 'A'");
        let path_b = reg_b
            .glyph_outline(face_b.key, gid, 12.0)
            .expect("glyph outline for 'A'");
        assert!(!path_a.elements().is_empty());
        assert_eq!(path_a.elements(), path_b.elements());
        // Y-down convention: top of capital 'A' sits at negative Y relative to baseline.
        assert!(path_a.bounding_box().y0 < 0.0);
        assert!(reg_a.glyph_outline(face_a.key, gid, f32::NAN).is_none());
        assert!(reg_a.glyph_outline(face_a.key, gid, 0.0).is_none());
    }

    #[test]
    fn line_metrics_overrides_match_word_tables() {
        let cg_reg =
            word_line_metrics_override("Century Gothic", 400).expect("Century Gothic 400 override");
        assert!((cg_reg.height_ratio() - 1.191_406_25).abs() < 1e-12);
        assert!((cg_reg.baseline_ratio() - 0.971_191_406_25).abs() < 1e-12);

        let cg_bold =
            word_line_metrics_override("Century Gothic", 700).expect("Century Gothic 700 override");
        assert!((cg_bold.height_ratio() - 1.212_402_343_75).abs() < 1e-12);
        assert!((cg_bold.baseline_ratio() - 0.992_187_5).abs() < 1e-12);

        let selawik =
            word_line_metrics_override("Selawik", 400).expect("Segoe UI / Selawik override");
        assert!((selawik.height_ratio() - (2724.0 / 2048.0)).abs() < 1e-12);
        assert!((selawik.baseline_ratio() - (2210.0 / 2048.0)).abs() < 1e-12);
        assert_eq!(word_line_metrics_override("Segoe UI", 400), Some(selawik));
        assert_eq!(word_line_metrics_override("Calibri", 400), None);

        assert_eq!(authored_average_width("Calibri"), Some(1067));
        assert_eq!(
            authored_average_width_styled("Calibri", true, false),
            Some(1098)
        );
        assert_eq!(authored_average_width("Times New Roman"), Some(821));
        assert_eq!(
            authored_average_width_styled("Times New Roman", false, true),
            Some(823)
        );
        assert_eq!(authored_average_width("Century Gothic"), Some(995));
        assert_eq!(authored_average_width("UnknownFont"), None);
    }

    #[test]
    fn deobfuscate_odttf_xors_reversed_guid_over_32_bytes() {
        let guid = "{12345678-1234-5678-90AB-CDEF01234567}";
        let bare_guid = "12345678-1234-5678-90AB-CDEF01234567";
        let sample = include_bytes!("../assets/Carlito-Regular.ttf");
        let parsed = parse_odttf_guid(guid).expect("valid braced GUID");
        assert_eq!(
            parsed,
            parse_odttf_guid(bare_guid).expect("valid bare GUID")
        );
        assert_eq!(
            parsed,
            [
                0x12, 0x34, 0x56, 0x78, 0x12, 0x34, 0x56, 0x78, 0x90, 0xAB, 0xCD, 0xEF, 0x01, 0x23,
                0x45, 0x67
            ]
        );

        let mut obfuscated = sample.to_vec();
        for (idx, byte) in obfuscated[..32].iter_mut().enumerate() {
            *byte ^= parsed[15 - (idx % 16)];
        }
        let restored = deobfuscate_odttf(guid, &obfuscated).expect("valid deobfuscation");
        assert_eq!(restored, sample);
        assert_eq!(restored[32..], obfuscated[32..]);

        assert!(matches!(
            deobfuscate_odttf(guid, &obfuscated[..31]),
            Err(FontError::InvalidFontData(_))
        ));
        assert!(matches!(
            deobfuscate_odttf("not-a-guid", &obfuscated),
            Err(FontError::InvalidGuid(_))
        ));
        assert!(matches!(
            deobfuscate_odttf("{12345678-1234-5678-90AB-CDEF01234567", &obfuscated),
            Err(FontError::InvalidGuid(_))
        ));

        let mut reg = FontRegistry::new(DiscoveryMode::BundledOnly);
        let embedded_key = reg
            .register_embedded_odttf(Some("Custom Embedded"), bare_guid, &obfuscated, 0)
            .expect("register embedded odttf");
        assert_eq!(embedded_key, FontKey::from_font_bytes(sample, 0));
        let resolved = reg
            .resolve(&FontResolveQuery {
                family: "Custom Embedded",
                weight: FontWeight::BOLD,
                italic: true,
                fallback_chain: &[],
            })
            .expect("resolve embedded face");
        assert_eq!(resolved.key, embedded_key);
        assert!(resolved.faux_bold);
        assert!(resolved.faux_italic);

        let oversized = vec![0u8; MAX_EMBEDDED_FONT_BYTES + 1];
        assert!(matches!(
            deobfuscate_odttf(guid, &oversized),
            Err(FontError::ResourceLimitExceeded(_))
        ));
        assert!(matches!(
            reg.register_font_bytes(Some("TooBig"), oversized, 0),
            Err(FontError::ResourceLimitExceeded(_))
        ));
        assert!(matches!(
            deobfuscate_odttf(guid, &[0u8; 64]),
            Err(FontError::InvalidFontData(_))
        ));
        assert!(matches!(
            EngineError::from(FontError::InvalidGuid("bad".into())),
            EngineError::InvalidIdentifier(_)
        ));
    }

    #[test]
    fn same_bytes_under_new_family_preserves_bundled_metadata() {
        let mut reg = FontRegistry::new(DiscoveryMode::BundledOnly);
        let initial_count = reg.face_count();
        assert_eq!(initial_count, 26);

        let sample = include_bytes!("../assets/Carlito-Regular.ttf");
        let custom_key = reg
            .register_font_bytes(Some("Custom Embedded"), sample.to_vec(), 0)
            .expect("register same bytes under custom family");
        assert_eq!(custom_key, FontKey::from_font_bytes(sample, 0));
        assert_eq!(reg.face_count(), initial_count + 1);

        // Re-registering the exact same (family, key) entry is idempotent.
        let duplicate_key = reg
            .register_font_bytes(Some("Custom Embedded"), sample.to_vec(), 0)
            .expect("idempotent re-registration");
        assert_eq!(duplicate_key, custom_key);
        assert_eq!(reg.face_count(), initial_count + 1);

        let carlito = reg
            .resolve(&FontResolveQuery {
                family: "Carlito",
                weight: FontWeight::NORMAL,
                italic: false,
                fallback_chain: &[],
            })
            .expect("bundled Carlito intact");
        assert_eq!(carlito.family.as_ref(), "Carlito");
        assert_eq!(carlito.key, custom_key);

        let calibri = reg
            .resolve(&FontResolveQuery {
                family: "Calibri",
                weight: FontWeight::NORMAL,
                italic: false,
                fallback_chain: &[],
            })
            .expect("Calibri metric twin intact");
        assert_eq!(calibri.family.as_ref(), "Carlito");
        assert_eq!(calibri.key, custom_key);

        let custom = reg
            .resolve(&FontResolveQuery {
                family: "Custom Embedded",
                weight: FontWeight::NORMAL,
                italic: false,
                fallback_chain: &[],
            })
            .expect("Custom Embedded resolves independently");
        assert_eq!(custom.family.as_ref(), "Custom Embedded");
        assert_eq!(custom.key, custom_key);
        assert!(reg.has_glyph(custom.key, 'A'));
    }

    #[test]
    fn exceeding_max_registered_faces_returns_resource_limit_exceeded() {
        let sample = include_bytes!("../assets/Selawik-Regular.ttf");

        // 1. Duplicate bytes under distinct family names cannot bypass MAX_REGISTERED_FACES.
        let mut dup_reg = FontRegistry::new(DiscoveryMode::BundledOnly);
        let remaining = MAX_REGISTERED_FACES - dup_reg.face_count();
        for idx in 0..remaining {
            let name = format!("DuplicateTwin-{idx}");
            dup_reg
                .register_font_bytes(Some(&name), sample.to_vec(), 0)
                .expect("within MAX_REGISTERED_FACES");
        }
        assert_eq!(dup_reg.face_count(), MAX_REGISTERED_FACES);
        let overflow = dup_reg.register_font_bytes(Some("OverflowDup"), sample.to_vec(), 0);
        assert!(matches!(overflow, Err(FontError::ResourceLimitExceeded(_))));
        assert_eq!(dup_reg.face_count(), MAX_REGISTERED_FACES);

        // 2. Distinct SFNT font keys also stop cleanly at MAX_REGISTERED_FACES.
        let mut distinct_reg = FontRegistry::new(DiscoveryMode::BundledOnly);
        let head_checksum_offset = sfnt_head_checksum_offset(sample);
        for idx in 0..remaining {
            let mut variant = sample.to_vec();
            let marker = (idx as u32).wrapping_add(1).to_be_bytes();
            variant[head_checksum_offset..head_checksum_offset + 4].copy_from_slice(&marker);
            let name = format!("DistinctFont-{idx}");
            distinct_reg
                .register_font_bytes(Some(&name), variant, 0)
                .expect("distinct key within MAX_REGISTERED_FACES");
        }
        assert_eq!(distinct_reg.face_count(), MAX_REGISTERED_FACES);

        let mut overflow_variant = sample.to_vec();
        let marker = (remaining as u32).wrapping_add(1).to_be_bytes();
        overflow_variant[head_checksum_offset..head_checksum_offset + 4].copy_from_slice(&marker);
        let overflow_distinct =
            distinct_reg.register_font_bytes(Some("OverflowDistinct"), overflow_variant, 0);
        assert!(matches!(
            overflow_distinct,
            Err(FontError::ResourceLimitExceeded(_))
        ));
        assert_eq!(distinct_reg.face_count(), MAX_REGISTERED_FACES);
    }

    fn sfnt_head_checksum_offset(font_bytes: &[u8]) -> usize {
        let num_tables = u16::from_be_bytes([font_bytes[4], font_bytes[5]]) as usize;
        for idx in 0..num_tables {
            let record = 12 + idx * 16;
            if &font_bytes[record..record + 4] == b"head" {
                let table_offset = u32::from_be_bytes([
                    font_bytes[record + 8],
                    font_bytes[record + 9],
                    font_bytes[record + 10],
                    font_bytes[record + 11],
                ]) as usize;
                return table_offset + 8;
            }
        }
        panic!("Selawik-Regular.ttf must contain a head table");
    }

    #[test]
    fn fallback_chain_respects_max_cap_and_system_mode_loads_bundled_twins() {
        let registry = FontRegistry::new(DiscoveryMode::BundledOnly);
        let mut chain = vec!["MissingFont"; MAX_FALLBACK_CHAIN];
        chain.push("Arial");
        assert!(
            registry
                .resolve(&FontResolveQuery {
                    family: "PrimaryMissing",
                    weight: FontWeight::NORMAL,
                    italic: false,
                    fallback_chain: &chain,
                })
                .is_none(),
            "fallback entries past MAX_FALLBACK_CHAIN must not be consulted"
        );

        let within_cap = ["MissingFont", "Arial"];
        let resolved = registry
            .resolve(&FontResolveQuery {
                family: "PrimaryMissing",
                weight: FontWeight::NORMAL,
                italic: false,
                fallback_chain: &within_cap,
            })
            .expect("Arial within cap resolves");
        assert_eq!(resolved.family.as_ref(), "Liberation Sans");

        let sys_reg = FontRegistry::new(DiscoveryMode::BundledAndSystem);
        assert_eq!(sys_reg.mode(), DiscoveryMode::BundledAndSystem);
        assert!(
            sys_reg
                .resolve(&FontResolveQuery {
                    family: "Carlito",
                    weight: FontWeight::NORMAL,
                    italic: false,
                    fallback_chain: &[],
                })
                .is_some()
        );
    }

    #[test]
    fn symbol_font_remaps_cp1252_and_pua() {
        let symbol = detect_symbol_encoding("Symbol").expect("Symbol encoding");
        assert_eq!(remap_symbol_char(symbol, 'a'), 'α');
        assert_eq!(remap_symbol_char(symbol, '\u{F061}'), 'α');
        assert_eq!(remap_symbol_char(symbol, '\u{F0B7}'), '•');
        assert_eq!(remap_symbol_char(symbol, '\u{F033}'), '3');

        let wingdings = detect_symbol_encoding("Wingdings").expect("Wingdings encoding");
        assert_eq!(remap_symbol_char(wingdings, '\u{009F}'), '•');
        assert_eq!(remap_symbol_char(wingdings, '\u{F09F}'), '•');
        assert_eq!(remap_symbol_char(wingdings, '\u{F0A7}'), '▪');

        let wingdings2 = detect_symbol_encoding("wingdings 2").expect("Wingdings 2 encoding");
        assert_eq!(remap_symbol_char(wingdings2, '\u{F0B7}'), '◆');

        let wingdings3 = detect_symbol_encoding("Wingdings 3").expect("Wingdings 3 encoding");
        assert_eq!(remap_symbol_char(wingdings3, '\u{F0A7}'), '⬅');

        let webdings = detect_symbol_encoding("Webdings").expect("Webdings encoding");
        assert_eq!(remap_symbol_char(webdings, '\u{F06E}'), '●');

        // Unmapped PUA stays untouched; non-symbol families do not detect as symbol.
        assert_eq!(remap_symbol_char(symbol, '\u{F0FF}'), '\u{F0FF}');
        assert_eq!(remap_symbol_char(wingdings, '\u{F0FF}'), '\u{F0FF}');
        assert_eq!(remap_symbol_char(symbol, '\u{E000}'), '\u{E000}');
        assert_eq!(detect_symbol_encoding("Calibri"), None);
    }
}
