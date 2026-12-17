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
