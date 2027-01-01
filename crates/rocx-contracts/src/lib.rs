#![forbid(unsafe_code)]

//! Layer 0 shared contract primitives for `Rocx`: Word/DrawingML units,
//! validated identifiers, engine error/warning types, and security trust-boundary helpers.

pub mod edition;
pub mod errors;
pub mod ids;
pub mod review;
pub mod security;
pub mod shape_templates;
pub mod telemetry;
pub mod units;

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

pub use edition::EditionInfo;

pub use errors::{
    ControlErrorCode, EngineError, ImportWarning, ImportWarningKind, RejectionReason,
};
pub use ids::{CommandId, NodeId, PartId, RevisionId, SlotId};
pub use review::{
    AuthorColorIndex, AuthorIdentity, CommentAnchorSpan, CommentThreadId, MarkupFilter,
    MarkupViewMode, RevisionChangeId, RevisionDecoration, RevisionKind,
};
pub use security::{
    CommunityCryptoProvider, CommunityPasswordVerifier, CommunitySecurityProviders,
    CommunitySignatureProvider, OoxmlCryptoProvider, OoxmlSignatureProvider, OoxmlSignatureSummary,
    OoxmlSigningRequest, ProtectionPasswordTuple, ProtectionPasswordVerifier, ResourceLimits,
    SecretCredential, SecurityProviders, SignatureVerificationState, TemplateTargetPolicy,
    classify_attached_template_target, sanitize_hyperlink_url,
};
pub use shape_templates::{
    ShapeTemplateCatalog, ShapeTemplateCategory, ShapeTemplateEntry, parse_svg_to_bez_path,
    shape_template_catalog,
};
pub use telemetry::{
    FidelityDiagnosticEntry, FidelityDiagnosticKind, FidelityDiagnostics, MAX_DIAGNOSTIC_KEYS,
    TELEMETRY_SCHEMA_VERSION, TelemetryLogRecord, TelemetryOperation,
};
pub use units::{Angle60k, Emu, HalfPoints, PageMargins, PageSize, Percentage1000, Points, Twips};

mod view_options;
pub use self::view_options::{
    DocumentViewMode, EditorMode, GridConfig, PageSpreadMode, PaneDockSide, PrintPreviewGrid,
    RulerTabAlignment, SplitViewMode, UiScale, UiThemePreference, VisualAidFlags,
};

mod document_properties;
pub use self::document_properties::{
    CustomPropertyType, DocumentCoreProperties, DocumentCustomProperty,
};

mod typography;
pub use self::typography::{
    DropCapMode, DropCapSpec, FontVariationCoord, OpenTypeFeatureSettings, OpenTypeLigatures,
    OpenTypeNumForm, OpenTypeNumSpacing, ParagraphComposerMode,
};

mod east_asian;
pub use self::east_asian::{
    CombineBrackets, EastAsianLayoutSpec, EmphasisMark, FitTextSpec, RubyAlign, RubySpec,
};

mod editing_options;
pub use self::editing_options::{
    CitationStyle, FindMatchMode, FindScope, LineNumberRestart, LineNumberingSpec,
    TableSortDirection, TableSortType, TextTableSeparator, WordCountMethod,
};

mod image_options;
pub use self::image_options::{
    ArtisticImageEffect, ImageColorMode, ImageCompressionFormat, ImageCompressionPreset,
    ImageEffectsSpec,
};

mod shape_presets;
pub use self::shape_presets::{ShapePresetKind, ShapeStrokeDash};

mod diagrams;
mod postal;
pub use self::diagrams::{
    BarcodeSymbology, FormValidationRule, QrErrorCorrection, SmartArtColorPalette,
    SmartArtLayoutKind,
};
pub use postal::PostalCountry;

mod hyphenation;
pub use self::hyphenation::{HyphenationAcrossPageRule, HyphenationSettings, WordSpacingControl};

mod proof_settings;
pub use self::proof_settings::{
    ComplianceAlignment, ComplianceConfig, ComplianceDomain, ComplianceFixAction,
    ComplianceLineSpacing, CompliancePackInfo, CompliancePackMode, ComplianceRuleSummary,
    ComplianceSeverity, DictionaryPackInfo, DictionaryPackSource, LanguageToolConfig,
    ProofRuleConfig, ThesaurusEntry, ThesaurusSense,
};

mod privacy_options;
pub use self::privacy_options::{
    MergeConflictPolicy, PrivacyAuditReport, PrivacyScrubOptions, PrivacyScrubReport,
    RedactionMark, RedactionPdfOptions, RedactionStyle, RedactionTarget,
};

mod print_options;
pub use self::print_options::{DuplexMode, PrintColorMode, PrintCommentsMode};

/// Maximum UTF-8 byte length permitted for each [`DocumentCoreProperties`] string field (`4 KiB`).
pub const MAX_CORE_PROP_BYTES: usize = 4096;
/// Maximum number of custom document properties in `docProps/custom.xml`.
pub const MAX_CUSTOM_PROPERTIES: usize = 256;
/// Maximum UTF-8 byte length permitted for a custom property name.
pub const MAX_CUSTOM_PROP_NAME_BYTES: usize = 256;

#[inline]
const fn is_valid_xml10_char(c: char) -> bool {
    matches!(
        c as u32,
        0x09 | 0x0A | 0x0D | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
    )
}

fn validate_core_prop_field(name: &str, value: Option<&str>) -> Result<(), EngineError> {
    let Some(text) = value else {
        return Ok(());
    };
    if text.len() > MAX_CORE_PROP_BYTES {
        return Err(EngineError::ResourceLimitExceeded(format!(
            "core property `{name}` ({} bytes) exceeds {MAX_CORE_PROP_BYTES} bytes",
            text.len()
        )));
    }
    if !text.chars().all(is_valid_xml10_char) {
        return Err(EngineError::InvalidIdentifier(format!(
            "core property `{name}` contains invalid XML 1.0 characters"
        )));
    }
    Ok(())
}

fn sanitize_core_prop_field(value: Option<String>) -> Option<String> {
    let raw = value?;
    let mut out = String::with_capacity(raw.len().min(MAX_CORE_PROP_BYTES));
    for ch in raw.chars().filter(|&c| is_valid_xml10_char(c)) {
        if out.len().saturating_add(ch.len_utf8()) > MAX_CORE_PROP_BYTES {
            break;
        }
        out.push(ch);
    }
    Some(out)
}

fn is_valid_iso_date_prefix(raw: &str) -> bool {
    let b = raw.as_bytes();
    b.len() >= 10
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
}

/// Validates an entire collection of custom properties (`<= MAX_CUSTOM_PROPERTIES`, unique names).
pub fn validate_custom_properties_list(
    props: &[DocumentCustomProperty],
) -> Result<(), EngineError> {
    if props.len() > MAX_CUSTOM_PROPERTIES {
        return Err(EngineError::ResourceLimitExceeded(format!(
            "custom property count {} exceeds {MAX_CUSTOM_PROPERTIES}",
            props.len()
        )));
    }
    let mut seen = std::collections::BTreeSet::new();
    for entry in props {
        entry.validate()?;
        let key = entry.name.trim().to_ascii_lowercase();
        if !seen.insert(key) {
            return Err(EngineError::InvalidIdentifier(format!(
                "duplicate custom property name `{}`",
                entry.name.trim()
            )));
        }
    }
    Ok(())
}

/// Maximum number of variable-font variation coordinates stored per run.
pub const MAX_VARIATION_AXES: usize = 8;

fn validate_effect_offset(name: &str, value: i16) -> Result<(), EngineError> {
    if !(ImageEffectsSpec::MIN_OFFSET..=ImageEffectsSpec::MAX_OFFSET).contains(&value) {
        return Err(EngineError::InvalidDimension(format!(
            "image effect `{name}` value {value} must be in {}..={}",
            ImageEffectsSpec::MIN_OFFSET,
            ImageEffectsSpec::MAX_OFFSET
        )));
    }
    Ok(())
}

/// Maximum number of per-rule disables retained in [`ComplianceConfig::disabled_rules`].
pub const MAX_DISABLED_COMPLIANCE_RULES: usize = 512;
/// Maximum number of explicitly enabled opt-in rule IDs retained in [`ComplianceConfig::enabled_rules`].
pub const MAX_ENABLED_COMPLIANCE_RULES: usize = 512;
/// Maximum number of disabled compliance pack IDs retained in [`ComplianceConfig::disabled_packs`].
pub const MAX_DISABLED_COMPLIANCE_PACKS: usize = 128;
/// Maximum number of explicitly enabled opt-in pack IDs retained in [`ComplianceConfig::enabled_packs`].
pub const MAX_ENABLED_COMPLIANCE_PACKS: usize = 128;

#[cfg(test)]
mod tests;

mod shape_preset_names;

mod zotero;
pub use self::zotero::{
    MAX_ZOTERO_CITATIONS_PER_DOC, MAX_ZOTERO_CSL_BYTES, MAX_ZOTERO_ENDPOINT_BYTES,
    MAX_ZOTERO_FIELD_JSON_BYTES, MAX_ZOTERO_ITEMS_PER_CLUSTER, MAX_ZOTERO_PREF_CHUNK_CHARS,
    MAX_ZOTERO_PREF_XML_BYTES, MAX_ZOTERO_RESPONSE_BYTES, ZOTERO_CSL_CITATION_SCHEMA,
    ZOTERO_DEFAULT_LOCAL_ENDPOINT, ZOTERO_DEFAULT_LOCALE, ZOTERO_DEFAULT_STYLE_ID,
    ZOTERO_DEFAULT_TIMEOUT_MS, ZOTERO_MAX_TIMEOUT_MS, ZOTERO_MIN_TIMEOUT_MS,
    ZOTERO_WEB_API_BASE_URL, ZoteroBibOptions, ZoteroCitationCluster, ZoteroCitationItem,
    ZoteroCollectionSummary, ZoteroConfig, ZoteroConnectionMode, ZoteroConnectionState,
    ZoteroConnectionStatus, ZoteroDocumentCitationInfo, ZoteroDocumentPrefs, ZoteroGroupSummary,
    ZoteroItemSummary, ZoteroLocatorLabel, ZoteroNoteType, ZoteroStyledParagraph, ZoteroStyledRun,
    validate_zotero_local_endpoint,
};
