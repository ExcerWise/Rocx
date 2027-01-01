#![forbid(unsafe_code)]

//! Layer 1 modular proofing pipeline: OOXML `w:lang` BCP-47 mapping, pure-Rust Hunspell
//! spellchecking via `spellbook`, custom dictionaries, pluggable rules, and dirty-paragraph caching.

use rocx_contracts::EngineError;
use thiserror::Error;

mod bundled;
pub mod catalog;
pub mod compliance;
pub mod engine;
pub mod grammar;
pub mod hunspell;
pub mod hyphenation;
pub mod language;
pub mod languagetool;
pub mod limits;
pub mod ordinals;
pub mod packs;
pub mod rules;
pub mod thesaurus;

pub use catalog::{
    BundleMemberSpec, DownloadablePackFile, DownloadablePackSpec, EXTENDED_PACK_CATALOG,
    PackFileRole, PackKind, catalog_language_display_name, decode_hunspell_bytes,
    find_catalog_pack, validate_catalog_url,
};
pub use compliance::compile::{
    is_valid_pack_id, parse_and_compile_pack, parse_and_validate_pack, parse_hex_color_rgb,
    parse_length_to_twips,
};
pub use compliance::document::{
    ComplianceAuditCounts, DocumentComplianceSnapshot, ParagraphComplianceInput, ParagraphRunInput,
    SectionGeometryInput,
};
pub use compliance::evaluator::compute_occurrence_hash;
pub use compliance::schema::{
    CharReplacement, CompiledCompliancePack, CompiledRuleRegexes, CompiledZoneRegexes,
    ComplianceMatcher, CompliancePackValidationReport, ComplianceRuleDef, ComplianceRulePack,
    ComplianceRuleScope, ComplianceScript, ComplianceStory, CrossReferenceMode, DelimiterPair,
    EmphasisKind, HeadingNumberingSpec, LengthRangeSpec, LengthSpec, LineSpacingConstraint,
    MarginsSpec, NumberUnitPosition, NumericRangeSpec, PageNumberFormat, PageNumberLocation,
    PageNumberingSpec, PaperSpec, RequiredZoneSpec, ScriptPunctuationReplacement, TerminologyEntry,
    ZoneFontStyle, ZoneForbiddenElement, ZoneSelector,
};
pub use compliance::{BUNDLED_ACADEMIC_PACK_IDS, BUNDLED_COMPLIANCE_LOCALES, ComplianceRegistry};
pub use engine::{ProofEngine, hash_paragraph_runs, hash_styled_runs};
pub use grammar::{
    ArticleAnRule, ConfusedWordsRule, MixedCaseWordRule, MultilingualPunctuationRule,
    PassiveVoiceRule, PunctuationSpacingRule, RepeatedPunctuationRule, SentenceCapitalizationRule,
    SubjectVerbCommonRule, TypographyQuotesDashesRule, UnpairedBracketsRule, WordinessRule,
    builtin_rule_metadata,
};
pub use hunspell::{
    CustomDictionary, DictionaryProvider, HunspellDictionary, is_email, is_hex_id,
    is_numeric_token, is_url, should_skip_token,
};
pub use hyphenation::{
    BUNDLED_HYPHEN_LOCALES, HyphenationWordOptions, HyphenatorRegistry, LiangHyphenator,
};
pub use language::{
    LanguageTag, OwnedRunFormat, ProofRunInput, RunFormatSnapshot, StyledProofRunInput,
};
pub use languagetool::{
    LanguageToolCheckReport, LanguageToolTransport, LoopbackHttpTransport, ParsedEndpoint,
    check_paragraph_with_languagetool, validate_languagetool_endpoint,
};
pub use limits::{
    MAX_COMPLIANCE_EXCLUDE_PATTERNS_PER_RULE, MAX_COMPLIANCE_MATCHES_PER_RULE_PARAGRAPH,
    MAX_COMPLIANCE_PACK_BYTES, MAX_COMPLIANCE_REGEX_COMPILE_BYTES, MAX_COMPLIANCE_REGEX_DFA_BYTES,
    MAX_COMPLIANCE_REGEX_PATTERN_BYTES, MAX_COMPLIANCE_REGEX_PER_PACK,
    MAX_COMPLIANCE_RULES_PER_PACK, MAX_COMPLIANCE_TERMS_PER_PACK, MAX_COMPLIANCE_ZONES_PER_PACK,
    MAX_DICTIONARY_BYTES, MAX_DOCUMENT_COMPLIANCE_ISSUES, MAX_DOCUMENT_COMPLIANCE_PARAGRAPHS,
    MAX_HYPHEN_PATTERNS_BYTES, MAX_HYPHEN_WORD_CHARS, MAX_IGNORED_COMPLIANCE_OCCURRENCES,
    MAX_INSTALLED_COMPLIANCE_PACKS, MAX_INSTALLED_DICTIONARIES, MAX_LT_MATCHES_PER_PARAGRAPH,
    MAX_LT_REQUEST_BYTES, MAX_LT_RESPONSE_BYTES, MAX_MANAGED_COMPLIANCE_PACKS,
    MAX_PROOF_CACHE_ENTRIES, MAX_PROOF_PARAGRAPH_CHARS, MAX_SPANS_PER_PARAGRAPH,
    MAX_SUGGESTIONS_PER_WORD, MAX_THESAURUS_BYTES, MAX_THESAURUS_RAW_IMPORT_BYTES,
    MAX_THESAURUS_SENSES, MAX_THESAURUS_SYNONYMS,
};
pub use ordinals::{OrdinalCheck, check_ordinal_token, ordinal_superscript_suffix_byte_range};
pub use packs::{BUNDLED_SPELL_LOCALES, DictionaryRegistry, parse_strict_bcp47_tag};
pub use rules::{
    ComplianceSpanMeta, DoubleSpaceRule, ProofCategory, ProofRule, ProofRuleMetadata,
    ProofSeverity, ProofSpan, RepeatedWordRule, eq_ignore_unicode_case,
};
pub use thesaurus::{
    BUNDLED_THESAURUS_LOCALES, ThesaurusIndex, ThesaurusRegistry, apply_query_casing,
    normalize_mythes_dat,
};

/// Errors produced by dictionary loading and bounded paragraph proofing.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProofError {
    /// Error lifted from Layer 0 contract validation.
    #[error(transparent)]
    Contract(#[from] EngineError),
    /// Malformed Hunspell `.aff` or `.dic` input.
    #[error("invalid dictionary: {0}")]
    InvalidDictionary(String),
    /// Malformed or unsafe compliance rule package JSON.
    #[error("invalid compliance rule package: {0}")]
    InvalidCompliancePack(String),
    /// Proofing input or dictionary payload exceeded configured resource limits.
    #[error("proofing resource limit exceeded: {0}")]
    ResourceLimitExceeded(String),
    /// Optional LanguageTool HTTP transport or response parsing failure.
    #[error("LanguageTool request failed: {0}")]
    LanguageTool(String),
}

impl From<ProofError> for EngineError {
    fn from(err: ProofError) -> Self {
        match err {
            ProofError::Contract(inner) => inner,
            ProofError::InvalidDictionary(msg) => Self::SecurityViolation(msg),
            ProofError::InvalidCompliancePack(msg) => Self::SecurityViolation(msg),
            ProofError::ResourceLimitExceeded(msg) => Self::ResourceLimitExceeded(msg),
            ProofError::LanguageTool(msg) => Self::SecurityViolation(msg),
        }
    }
}

#[cfg(test)]
mod tests;
