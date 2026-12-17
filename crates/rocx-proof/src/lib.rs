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
pub mod packs;
pub mod rules;
pub mod thesaurus;

pub use catalog::{
    BundleMemberSpec, DownloadablePackFile, DownloadablePackSpec, EXTENDED_PACK_CATALOG,
    PackFileRole, PackKind, catalog_language_display_name, decode_hunspell_bytes,
    find_catalog_pack, validate_catalog_url,
};
pub use compliance::evaluator::compute_occurrence_hash;
pub use compliance::schema::{
    ComplianceMatcher, ComplianceRuleDef, ComplianceRulePack, ScriptPunctuationReplacement,
    parse_and_validate_pack,
};
pub use compliance::{BUNDLED_COMPLIANCE_LOCALES, ComplianceRegistry};
pub use engine::{ProofEngine, hash_paragraph_runs};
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
pub use language::{LanguageTag, ProofRunInput};
pub use languagetool::{
    LanguageToolCheckReport, LanguageToolTransport, LoopbackHttpTransport, ParsedEndpoint,
    check_paragraph_with_languagetool, validate_languagetool_endpoint,
};
pub use limits::{
    MAX_COMPLIANCE_PACK_BYTES, MAX_COMPLIANCE_RULES_PER_PACK, MAX_DICTIONARY_BYTES,
    MAX_HYPHEN_PATTERNS_BYTES, MAX_HYPHEN_WORD_CHARS, MAX_IGNORED_COMPLIANCE_OCCURRENCES,
    MAX_INSTALLED_COMPLIANCE_PACKS, MAX_INSTALLED_DICTIONARIES, MAX_LT_MATCHES_PER_PARAGRAPH,
    MAX_LT_REQUEST_BYTES, MAX_LT_RESPONSE_BYTES, MAX_PROOF_CACHE_ENTRIES,
    MAX_PROOF_PARAGRAPH_CHARS, MAX_SPANS_PER_PARAGRAPH, MAX_SUGGESTIONS_PER_WORD,
    MAX_THESAURUS_BYTES, MAX_THESAURUS_RAW_IMPORT_BYTES, MAX_THESAURUS_SENSES,
    MAX_THESAURUS_SYNONYMS,
};
pub use packs::{BUNDLED_SPELL_LOCALES, DictionaryRegistry, parse_strict_bcp47_tag};
pub use rules::{
    ComplianceSpanMeta, DoubleSpaceRule, ProofCategory, ProofRule, ProofRuleMetadata,
    ProofSeverity, ProofSpan, RepeatedWordRule,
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
    #[error("invalid Hunspell dictionary: {0}")]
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
mod tests {
    use std::sync::Arc;

    use rocx_contracts::{EngineError, NodeId};

    use crate::{
        CustomDictionary, DictionaryProvider, DoubleSpaceRule, HunspellDictionary, LanguageTag,
        ProofCategory, ProofEngine, ProofError, ProofRunInput, ProofSeverity, RepeatedWordRule,
        is_email, is_hex_id, is_numeric_token, is_url,
    };

    struct GermanStubDict;

    impl DictionaryProvider for GermanStubDict {
        fn check(&self, word: &str) -> bool {
            matches!(word, "Hallo" | "Welt")
        }

        fn suggest(&self, _word: &str, out: &mut Vec<String>) {
            out.clear();
            out.push("Welt".to_owned());
        }
    }

    #[test]
    fn split_runs_and_no_proof_boundaries_are_handled_accurately() {
        let mut engine = ProofEngine::new();
        engine.register_rule(Box::new(RepeatedWordRule));
        engine.register_rule(Box::new(DoubleSpaceRule));

        let spans = engine
            .check_paragraph(
                NodeId(1),
                &[
                    ProofRunInput {
                        text: "Hl",
                        lang: Some("en-US"),
                        no_proof: false,
                    },
                    ProofRunInput {
                        text: "lo",
                        lang: Some("en-US"),
                        no_proof: false,
                    },
                    ProofRunInput {
                        text: " the ",
                        lang: Some("en-US"),
                        no_proof: false,
                    },
                    ProofRunInput {
                        text: "the",
                        lang: Some("en-US"),
                        no_proof: false,
                    },
                ],
            )
            .expect("split run proofing succeeds");

        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].category, ProofCategory::Spelling);
        assert_eq!(spans[0].utf16_start, 0);
        assert_eq!(spans[0].utf16_end, 4);
        assert!(spans[0].suggestions.iter().any(|s| s == "Hello"));

        assert_eq!(spans[1].category, ProofCategory::Grammar);
        assert_eq!(spans[1].utf16_start, 9);
        assert_eq!(spans[1].utf16_end, 12);

        // Partial no_proof on a split word suppresses checking that word.
        let suppressed = engine
            .check_paragraph(
                NodeId(2),
                &[
                    ProofRunInput {
                        text: "Hl",
                        lang: Some("en-US"),
                        no_proof: true,
                    },
                    ProofRunInput {
                        text: "lo",
                        lang: Some("en-US"),
                        no_proof: false,
                    },
                ],
            )
            .expect("suppressed split word");
        assert!(suppressed.is_empty());
    }

    #[test]
    fn language_fallback_and_registered_dictionaries_route_correctly() {
        let mut engine = ProofEngine::new();

        // en-GB falls back to bundled en-US when no dedicated en-GB dict is loaded.
        let gb_spans = engine
            .check_paragraph(
                NodeId(10),
                &[ProofRunInput {
                    text: "tthe",
                    lang: Some("en-GB"),
                    no_proof: false,
                }],
            )
            .expect("en-GB fallback");
        assert_eq!(gb_spans.len(), 1);
        assert!(gb_spans[0].suggestions.iter().any(|s| s == "the"));

        // German without a registered de-DE dictionary is skipped instead of false-flagging against en-US.
        let unconfigured_de = engine
            .check_paragraph(
                NodeId(11),
                &[ProofRunInput {
                    text: "Hallo Wlt",
                    lang: Some("de-DE"),
                    no_proof: false,
                }],
            )
            .expect("unconfigured de-DE skipped");
        assert!(unconfigured_de.is_empty());

        // Registering a de-DE dictionary routes German runs and clears stale cache entries.
        engine.register_dictionary(LanguageTag::parse("de-DE"), Arc::new(GermanStubDict));
        let configured_de = engine
            .check_paragraph(
                NodeId(11),
                &[ProofRunInput {
                    text: "Hallo Wlt",
                    lang: Some("de-DE"),
                    no_proof: false,
                }],
            )
            .expect("configured de-DE checked");
        assert_eq!(configured_de.len(), 1);
        assert_eq!(configured_de[0].utf16_start, 6);
        assert_eq!(configured_de[0].utf16_end, 9);
        assert_eq!(configured_de[0].suggestions, vec!["Welt".to_owned()]);
    }

    #[test]
    fn custom_dictionary_and_skip_predicates_avoid_false_positives() {
        let mut custom = CustomDictionary::new();
        assert!(custom.is_empty());
        assert!(custom.add("  DocxTerm  "));
        assert!(!custom.add("docxterm"));
        assert!(custom.contains("DOCXTERM"));
        assert_eq!(custom.len(), 1);
        assert!(custom.remove("DocxTerm"));
        assert!(!custom.contains("docxterm"));

        assert!(is_url("https://example.org/foo?bar=1"));
        assert!(is_url("www.example.com"));
        assert!(!is_url("example"));

        assert!(is_email("user@example.com"));
        assert!(!is_email("user@"));

        assert!(is_numeric_token("12,345.67"));
        assert!(is_numeric_token("100%"));
        assert!(!is_numeric_token("abc"));

        assert!(is_hex_id("0xdeadbeef"));
        assert!(is_hex_id("#ff00aa"));
        assert!(is_hex_id("550e8400-e29b-41d4-a716-446655440000"));
        assert!(is_hex_id("deadbeef12"));
        assert!(!is_hex_id("facade"));
        assert!(!is_hex_id("decade"));
    }

    #[test]
    fn repeated_word_and_double_space_handle_utf16_surrogates() {
        let mut engine = ProofEngine::empty();
        engine.register_rule(Box::new(RepeatedWordRule));
        engine.register_rule(Box::new(DoubleSpaceRule));

        let spans = engine
            .check_paragraph(
                NodeId(22),
                &[ProofRunInput {
                    text: "😀 the  the",
                    lang: Some("en-US"),
                    no_proof: false,
                }],
            )
            .expect("rules run on surrogate-pair text");

        // "😀" = 2 UTF-16 code units, " the" = 4 -> "  " at 6..8, second "the" at 8..11
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].category, ProofCategory::Style);
        assert_eq!(spans[0].severity, ProofSeverity::Suggestion);
        assert_eq!(spans[0].utf16_start, 6);
        assert_eq!(spans[0].utf16_end, 8);

        assert_eq!(spans[1].category, ProofCategory::Grammar);
        assert_eq!(spans[1].severity, ProofSeverity::Warning);
        assert_eq!(spans[1].utf16_start, 8);
        assert_eq!(spans[1].utf16_end, 11);

        let dict = HunspellDictionary::bundled_en_us();
        assert!(dict.check("Hello"));
        assert!(dict.check("world"));
        assert!(dict.check("the"));
        assert!(!dict.check("Hllo"));
        assert!(matches!(
            EngineError::from(ProofError::Contract(EngineError::InvalidIdentifier(
                "bad".to_owned()
            ))),
            EngineError::InvalidIdentifier(_)
        ));
    }
}
