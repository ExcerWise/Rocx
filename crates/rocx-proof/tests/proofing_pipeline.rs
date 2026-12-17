#![forbid(unsafe_code)]

use std::sync::Arc;

use rocx_contracts::{DictionaryPackSource, EngineError, NodeId};
use rocx_proof::{
    DoubleSpaceRule, HunspellDictionary, LanguageTag, MAX_DICTIONARY_BYTES,
    MAX_INSTALLED_DICTIONARIES, MAX_PROOF_PARAGRAPH_CHARS, MAX_SPANS_PER_PARAGRAPH,
    MAX_SUGGESTIONS_PER_WORD, ProofCategory, ProofEngine, ProofError, ProofRule, ProofRunInput,
    ProofSeverity, ProofSpan, RepeatedWordRule,
};

#[test]
fn flags_misspelled_word_with_utf16_offsets_and_suggestions() {
    let mut engine = ProofEngine::new();
    let p1 = NodeId(1);

    let spans = engine
        .check_paragraph(
            p1,
            &[ProofRunInput {
                text: "Hllo wurld",
                lang: Some("en-US"),
                no_proof: false,
            }],
        )
        .expect("proofing succeeds");

    assert_eq!(spans.len(), 2, "expected 2 misspelled words: {spans:?}");

    assert_eq!(spans[0].paragraph_id, p1);
    assert_eq!(spans[0].utf16_start, 0);
    assert_eq!(spans[0].utf16_end, 4);
    assert_eq!(spans[0].category, ProofCategory::Spelling);
    assert_eq!(spans[0].severity, ProofSeverity::Error);
    assert!(
        spans[0].suggestions.iter().any(|s| s == "Hello"),
        "expected 'Hello' suggestion for 'Hllo', got {:?}",
        spans[0].suggestions
    );

    assert_eq!(spans[1].paragraph_id, p1);
    assert_eq!(spans[1].utf16_start, 5);
    assert_eq!(spans[1].utf16_end, 10);
    assert_eq!(spans[1].category, ProofCategory::Spelling);
    assert_eq!(spans[1].severity, ProofSeverity::Error);
    assert!(
        spans[1].suggestions.iter().any(|s| s == "world"),
        "expected 'world' suggestion for 'wurld', got {:?}",
        spans[1].suggestions
    );

    // Multi-byte UTF-8 and surrogate pairs:
    // "😀 " = 2 UTF-16 code units + 1 space = 3
    // "café " = 4 UTF-16 code units + 1 space = 5 -> offset 8
    // "Hllo" = UTF-16 span 8..12
    engine.custom_dictionary_mut().add("café");
    let p2 = NodeId(2);
    let unicode_spans = engine
        .check_paragraph(
            p2,
            &[ProofRunInput {
                text: "😀 café Hllo",
                lang: Some("en-US"),
                no_proof: false,
            }],
        )
        .expect("unicode proofing succeeds");

    assert_eq!(
        unicode_spans.len(),
        1,
        "expected only 'Hllo' flagged when 'café' is in custom dictionary, got {unicode_spans:?}"
    );
    let hllo = &unicode_spans[0];
    assert_eq!(hllo.utf16_start, 8);
    assert_eq!(hllo.utf16_end, 12);
    assert!(hllo.suggestions.iter().any(|s| s == "Hello"));
}

#[test]
fn respects_no_proof_runs_urls_and_custom_dictionary() {
    let mut engine = ProofEngine::new();
    engine.custom_dictionary_mut().add("xyzzyword");

    let p1 = NodeId(10);
    let runs = [
        ProofRunInput {
            text: "Teh ",
            lang: Some("en-US"),
            no_proof: true,
        },
        ProofRunInput {
            text: "https://example.org/foo user@example.com 12345 0xdeadbeef xyzzyword Hello world",
            lang: Some("en-US"),
            no_proof: false,
        },
    ];

    let spans = engine
        .check_paragraph(p1, &runs)
        .expect("proofing succeeds");
    assert!(
        spans.is_empty(),
        "expected no proofing spans when no_proof, URLs, emails, numbers, hex IDs, and custom words are skipped, got {spans:?}"
    );
}

#[test]
fn maps_ooxml_w_lang_variants_to_bcp47() {
    assert_eq!(LanguageTag::parse("en-US").as_str(), "en-US");
    assert_eq!(LanguageTag::parse("en_us").as_str(), "en-US");
    assert_eq!(LanguageTag::parse("en-GB").as_str(), "en-GB");
    assert_eq!(LanguageTag::parse("de-DE").as_str(), "de-DE");
    assert_eq!(LanguageTag::parse("fr-FR").as_str(), "fr-FR");
    assert_eq!(LanguageTag::parse("  FR_fr ").as_str(), "fr-FR");

    assert_eq!(LanguageTag::parse("").as_str(), "en-US");
    assert_eq!(LanguageTag::parse("   ").as_str(), "en-US");
    assert_eq!(LanguageTag::parse("???").as_str(), "en-US");
    assert_eq!(LanguageTag::parse("unknown-lang").as_str(), "en-US");
    assert_eq!(LanguageTag::from_ooxml(None).as_str(), "en-US");
    assert_eq!(LanguageTag::default().as_str(), "en-US");
}

struct CustomAllCapsRule;

impl ProofRule for CustomAllCapsRule {
    fn id(&self) -> &'static str {
        "style.custom_all_caps"
    }

    fn check_paragraph(
        &self,
        paragraph_id: NodeId,
        runs: &[ProofRunInput<'_>],
        out: &mut Vec<ProofSpan>,
    ) {
        let mut utf16_offset = 0u32;
        for run in runs {
            let run_utf16_len = run.text.encode_utf16().count() as u32;
            if !run.no_proof
                && let Some(pos) = run.text.find("ASAP")
            {
                let prefix_utf16 = run.text[..pos].encode_utf16().count() as u32;
                let start = utf16_offset + prefix_utf16;
                out.push(ProofSpan {
                    paragraph_id,
                    utf16_start: start,
                    utf16_end: start + 4,
                    category: ProofCategory::Style,
                    severity: ProofSeverity::Suggestion,
                    code: self.id().to_owned(),
                    message: "Avoid all-caps abbreviation".to_owned(),
                    suggestions: vec!["as soon as possible".to_owned()],
                    compliance: None,
                });
            }
            utf16_offset += run_utf16_len;
        }
    }
}

#[test]
fn extensible_proof_rule_runs_alongside_spellcheck() {
    let mut engine = ProofEngine::new();
    engine.register_rule(Box::new(RepeatedWordRule));
    engine.register_rule(Box::new(DoubleSpaceRule));
    engine.register_rule(Box::new(CustomAllCapsRule));

    let p1 = NodeId(20);
    let spans = engine
        .check_paragraph(
            p1,
            &[ProofRunInput {
                text: "Hllo the the  world ASAP",
                lang: Some("en-US"),
                no_proof: false,
            }],
        )
        .expect("proofing succeeds");

    let spelling = spans
        .iter()
        .find(|s| s.category == ProofCategory::Spelling)
        .expect("spelling span present");
    assert_eq!(spelling.utf16_start, 0);
    assert_eq!(spelling.utf16_end, 4);
    assert_eq!(spelling.severity, ProofSeverity::Error);

    let repeated = spans
        .iter()
        .find(|s| s.category == ProofCategory::Grammar)
        .expect("repeated word grammar span present");
    assert_eq!(repeated.severity, ProofSeverity::Warning);
    assert_eq!(repeated.utf16_start, 9);
    assert_eq!(repeated.utf16_end, 12);
    assert!(repeated.suggestions.iter().any(|s| s == "the"));

    let double_space = spans
        .iter()
        .find(|s| s.code == "style.double_space")
        .expect("double space style span present");
    assert_eq!(double_space.category, ProofCategory::Style);
    assert_eq!(double_space.severity, ProofSeverity::Suggestion);

    let custom = spans
        .iter()
        .find(|s| s.code == "style.custom_all_caps")
        .expect("custom style rule ran");
    assert_eq!(custom.category, ProofCategory::Style);
}

#[test]
fn paragraph_cache_invalidates_only_dirty_paragraphs() {
    let mut engine = ProofEngine::new();
    let p1 = NodeId(101);
    let p2 = NodeId(102);

    let runs_p1 = [ProofRunInput {
        text: "Hllo world",
        lang: Some("en-US"),
        no_proof: false,
    }];
    let runs_p2 = [ProofRunInput {
        text: "Hello wurld",
        lang: Some("en-US"),
        no_proof: false,
    }];

    let first_p1 = engine.check_paragraph(p1, &runs_p1).expect("p1 first");
    let first_p2 = engine.check_paragraph(p2, &runs_p2).expect("p2 first");

    let cached_p1 = engine.check_paragraph(p1, &runs_p1).expect("p1 cached");
    let cached_p2 = engine.check_paragraph(p2, &runs_p2).expect("p2 cached");

    assert!(Arc::ptr_eq(&first_p1, &cached_p1));
    assert!(Arc::ptr_eq(&first_p2, &cached_p2));

    let mutated_p1 = [ProofRunInput {
        text: "Hello world",
        lang: Some("en-US"),
        no_proof: false,
    }];
    let updated_p1 = engine.check_paragraph(p1, &mutated_p1).expect("p1 mutated");
    let still_cached_p2 = engine
        .check_paragraph(p2, &runs_p2)
        .expect("p2 still cached");

    assert!(!Arc::ptr_eq(&first_p1, &updated_p1));
    assert!(updated_p1.is_empty());
    assert!(Arc::ptr_eq(&first_p2, &still_cached_p2));

    engine.invalidate_paragraph(p1);
    let recomputed_p1 = engine
        .check_paragraph(p1, &mutated_p1)
        .expect("p1 recomputed");
    let p2_after_invalidate = engine
        .check_paragraph(p2, &runs_p2)
        .expect("p2 unaffected by p1 invalidation");
    assert!(!Arc::ptr_eq(&updated_p1, &recomputed_p1));
    assert!(Arc::ptr_eq(&first_p2, &p2_after_invalidate));
}

#[test]
fn enforces_resource_limits_and_error_conversions() {
    let oversized_dic = "a".repeat(MAX_DICTIONARY_BYTES + 1);
    let dict_err = HunspellDictionary::from_aff_dic_bytes("", &oversized_dic)
        .expect_err("oversized dictionary must be rejected");
    assert!(matches!(dict_err, ProofError::ResourceLimitExceeded(_)));
    assert!(matches!(
        EngineError::from(dict_err),
        EngineError::ResourceLimitExceeded(_)
    ));

    let bad_dict_err = HunspellDictionary::from_aff_dic_bytes("SET UTF-8\n", "not_a_count\n")
        .expect_err("malformed dictionary must be rejected");
    assert!(matches!(bad_dict_err, ProofError::InvalidDictionary(_)));
    assert!(matches!(
        EngineError::from(bad_dict_err),
        EngineError::SecurityViolation(_)
    ));

    let mut engine = ProofEngine::new();
    let long_text = "a".repeat(MAX_PROOF_PARAGRAPH_CHARS + 1);
    let para_err = engine
        .check_paragraph(
            NodeId(500),
            &[ProofRunInput {
                text: &long_text,
                lang: Some("en-US"),
                no_proof: false,
            }],
        )
        .expect_err("oversized paragraph must be rejected");
    assert!(matches!(para_err, ProofError::ResourceLimitExceeded(_)));

    let many_typos = vec!["zxqv"; MAX_SPANS_PER_PARAGRAPH + 250].join(" ");
    let capped_spans = engine
        .check_paragraph(
            NodeId(501),
            &[ProofRunInput {
                text: &many_typos,
                lang: Some("en-US"),
                no_proof: false,
            }],
        )
        .expect("many typos should cap at MAX_SPANS_PER_PARAGRAPH");
    assert_eq!(capped_spans.len(), MAX_SPANS_PER_PARAGRAPH);

    let typo_spans = engine
        .check_paragraph(
            NodeId(502),
            &[ProofRunInput {
                text: "teh helo wurld",
                lang: Some("en-US"),
                no_proof: false,
            }],
        )
        .expect("suggestions capped");
    for span in typo_spans.iter() {
        assert!(span.suggestions.len() <= MAX_SUGGESTIONS_PER_WORD);
    }
}

#[test]
fn bundled_eu_packs_check_and_suggest_deterministically() {
    let mut engine = ProofEngine::with_bundled_packs();
    let packs = engine.list_dictionary_packs();
    assert_eq!(packs.len(), 26);
    let locales: Vec<&str> = packs.iter().map(|p| p.language.as_str()).collect();
    assert_eq!(locales, rocx_proof::BUNDLED_SPELL_LOCALES);
    for pack in &packs {
        assert_eq!(pack.source, DictionaryPackSource::Bundled);
        assert!(
            pack.word_count > 0,
            "pack {} must have words",
            pack.language
        );
        assert_eq!(
            pack.has_hyphenation,
            matches!(
                pack.language.as_str(),
                "de-DE"
                    | "en-GB"
                    | "en-US"
                    | "es-ES"
                    | "fr-FR"
                    | "it-IT"
                    | "nl-NL"
                    | "pt-BR"
                    | "pt-PT"
            )
        );
        assert!(pack.has_thesaurus);
    }

    // Valid words (including affix-inflected forms) across all 8 locales produce zero false positives.
    let valid_runs = [
        ProofRunInput {
            text: "colors ",
            lang: Some("en-US"),
            no_proof: false,
        },
        ProofRunInput {
            text: "colours ",
            lang: Some("en-GB"),
            no_proof: false,
        },
        ProofRunInput {
            text: "Haus Häuser ",
            lang: Some("de-DE"),
            no_proof: false,
        },
        ProofRunInput {
            text: "bonjour maisons ",
            lang: Some("fr-FR"),
            no_proof: false,
        },
        ProofRunInput {
            text: "hola palabras ",
            lang: Some("es-ES"),
            no_proof: false,
        },
        ProofRunInput {
            text: "ciao libri ",
            lang: Some("it-IT"),
            no_proof: false,
        },
        ProofRunInput {
            text: "olá livros ",
            lang: Some("pt-BR"),
            no_proof: false,
        },
        ProofRunInput {
            text: "wereld werelden",
            lang: Some("nl-NL"),
            no_proof: false,
        },
    ];
    let valid_spans = engine
        .check_paragraph(NodeId(600), &valid_runs)
        .expect("valid 8-locale check succeeds");
    assert!(
        valid_spans.is_empty(),
        "expected no cross-language false positives, got {valid_spans:?}"
    );

    // The two English dictionaries prefer different regional spellings.
    let typo_cases: &[(&str, &str, &str)] = &[
        ("en-US", "Hllo", "Hello"),
        ("en-GB", "colur", "colour"),
        ("en-GB", "coluor", "colour"),
        ("en-US", "coluor", "color"),
        ("de-DE", "Hauus", "Haus"),
        ("fr-FR", "bonjoru", "bonjour"),
        ("es-ES", "hlao", "hola"),
        ("it-IT", "caio", "ciao"),
        ("pt-BR", "oláa", "olá"),
        ("nl-NL", "werld", "wereld"),
    ];

    let mut fresh_engine = ProofEngine::with_bundled_packs();
    for (idx, (lang, typo, expected_suggestion)) in typo_cases.iter().enumerate() {
        let runs = [ProofRunInput {
            text: typo,
            lang: Some(lang),
            no_proof: false,
        }];
        let spans_a = engine
            .check_paragraph(NodeId(700 + idx as u64), &runs)
            .expect("typo check succeeds");
        let spans_b = fresh_engine
            .check_paragraph(NodeId(700 + idx as u64), &runs)
            .expect("fresh typo check succeeds");
        assert_eq!(spans_a, spans_b, "results must be deterministic for {lang}");
        assert_eq!(
            spans_a.len(),
            1,
            "expected 1 spelling span for '{typo}' in {lang}, got {spans_a:?}"
        );
        assert!(
            spans_a[0]
                .suggestions
                .iter()
                .any(|s| s == expected_suggestion),
            "expected suggestion '{expected_suggestion}' for '{typo}' in {lang}, got {:?}",
            spans_a[0].suggestions
        );
    }
}

fn assert_sv_se_and_de_override_lifecycle(engine: &mut ProofEngine) {
    let sv_aff = "SET UTF-8\nTRY ejvårld\n";
    let sv_dic = "2\nhej\nvärld\n";
    let sv_info = engine
        .install_user_dictionary(LanguageTag::parse("sv-SE"), sv_aff, sv_dic)
        .expect("install sv-SE");
    assert_eq!(sv_info.language, "sv-SE");
    assert_eq!(sv_info.source, DictionaryPackSource::User);
    assert_eq!(sv_info.word_count, 2);

    let sv_ok = engine
        .check_paragraph(
            NodeId(800),
            &[ProofRunInput {
                text: "hej värld",
                lang: Some("sv-SE"),
                no_proof: false,
            }],
        )
        .expect("sv-SE valid");
    assert!(sv_ok.is_empty());

    let sv_typo = engine
        .check_paragraph(
            NodeId(801),
            &[ProofRunInput {
                text: "hejj",
                lang: Some("sv-SE"),
                no_proof: false,
            }],
        )
        .expect("sv-SE typo");
    assert_eq!(sv_typo.len(), 1);
    assert!(sv_typo[0].suggestions.iter().any(|s| s == "hej"));

    let de_override_aff = "SET UTF-8\n";
    let de_override_dic = "1\nSonderwort\n";
    let de_info = engine
        .install_user_dictionary(
            LanguageTag::parse("de-DE"),
            de_override_aff,
            de_override_dic,
        )
        .expect("override de-DE");
    assert_eq!(de_info.source, DictionaryPackSource::User);

    let de_override_spans = engine
        .check_paragraph(
            NodeId(802),
            &[ProofRunInput {
                text: "Sonderwort Haus",
                lang: Some("de-DE"),
                no_proof: false,
            }],
        )
        .expect("check overridden de-DE");
    assert_eq!(de_override_spans.len(), 1);
    assert_eq!(de_override_spans[0].utf16_start, 11);

    assert!(
        engine
            .remove_user_dictionary(&LanguageTag::parse("de-DE"))
            .expect("remove de-DE user override")
    );
    let de_reverted = engine
        .check_paragraph(
            NodeId(802),
            &[ProofRunInput {
                text: "Sonderwort Haus",
                lang: Some("de-DE"),
                no_proof: false,
            }],
        )
        .expect("check reverted de-DE");
    assert_eq!(de_reverted.len(), 1);
    assert_eq!(de_reverted[0].utf16_start, 0);
    assert!(
        engine
            .list_dictionary_packs()
            .iter()
            .any(|p| p.language == "de-DE" && p.source == DictionaryPackSource::Bundled)
    );
}

fn assert_pack_bounds_and_custom_word_removal(engine: &mut ProofEngine) {
    assert!(
        engine
            .remove_user_dictionary(&LanguageTag::en_us())
            .is_err(),
        "removing bundled-only en-US must fail"
    );

    assert!(
        !engine
            .remove_user_dictionary(&LanguageTag::parse("ja-JP"))
            .expect("absent pack returns Ok(false)")
    );

    let huge_dic = "a".repeat(MAX_DICTIONARY_BYTES + 1);
    let size_err = engine
        .install_user_dictionary(LanguageTag::parse("nb-NO"), "SET UTF-8\n", &huge_dic)
        .expect_err("oversized dictionary must be rejected");
    assert!(matches!(size_err, ProofError::ResourceLimitExceeded(_)));

    let mut cap_err = None;
    for i in 0..=MAX_INSTALLED_DICTIONARIES {
        let code = format!(
            "{}{}-AA",
            char::from(b'a' + (i / 26) as u8),
            char::from(b'a' + (i % 26) as u8)
        );
        if let Err(err) =
            engine.install_user_dictionary(LanguageTag::parse(&code), "SET UTF-8\n", "1\nfoo\n")
        {
            cap_err = Some(err);
            break;
        }
    }
    assert!(
        matches!(cap_err, Some(ProofError::ResourceLimitExceeded(_))),
        "expected ResourceLimitExceeded when exceeding MAX_INSTALLED_DICTIONARIES, got {cap_err:?}"
    );

    let custom_runs = [ProofRunInput {
        text: "xyzzyterm",
        lang: Some("en-US"),
        no_proof: false,
    }];
    let initial = engine
        .check_paragraph(NodeId(850), &custom_runs)
        .expect("initial unknown word");
    assert_eq!(initial.len(), 1);
    assert!(engine.add_custom_word("xyzzyterm"));
    let suppressed = engine
        .check_paragraph(NodeId(850), &custom_runs)
        .expect("custom word suppressed");
    assert!(suppressed.is_empty());
    assert!(engine.remove_custom_word("XYZZYTERM"));
    assert!(!engine.remove_custom_word("XYZZYTERM"));
    let after_remove = engine
        .check_paragraph(NodeId(850), &custom_runs)
        .expect("removed custom word flagged again");
    assert_eq!(after_remove.len(), 1);
    assert!(!Arc::ptr_eq(&suppressed, &after_remove));
}

#[test]
fn user_dictionary_pack_lifecycle_enforces_bounds_and_preserves_bundled_fallback() {
    let mut engine = ProofEngine::with_bundled_packs();
    assert_sv_se_and_de_override_lifecycle(&mut engine);
    assert_pack_bounds_and_custom_word_removal(&mut engine);

    // Legacy ProofEngine::new() remains backwards-compatible (en-US only).
    let legacy = ProofEngine::new();
    let legacy_packs = legacy.list_dictionary_packs();
    assert_eq!(legacy_packs.len(), 1);
    assert_eq!(legacy_packs[0].language, "en-US");
    assert_eq!(legacy_packs[0].source, DictionaryPackSource::Bundled);
}

#[test]
fn builtin_fourteen_grammar_and_style_rules_detect_and_avoid_false_positives() {
    use rocx_proof::grammar::{
        ArticleAnRule, ConfusedWordsRule, MixedCaseWordRule, MultilingualPunctuationRule,
        PassiveVoiceRule, ProofRuleMetadata, PunctuationSpacingRule, RepeatedPunctuationRule,
        SentenceCapitalizationRule, SubjectVerbCommonRule, TypographyQuotesDashesRule,
        UnpairedBracketsRule, WordinessRule, builtin_rule_metadata,
    };

    let metadata: &'static [ProofRuleMetadata] = builtin_rule_metadata();
    assert_eq!(metadata.len(), 14);
    let expected_ids = [
        "grammar.repeated_word",
        "grammar.article_an",
        "grammar.sentence_capitalization",
        "grammar.unpaired_brackets",
        "grammar.mixed_case_word",
        "grammar.subject_verb_common",
        "grammar.confused_words",
        "grammar.multilingual_punctuation",
        "style.double_space",
        "style.punctuation_spacing",
        "style.repeated_punctuation",
        "style.passive_voice",
        "style.wordiness",
        "style.typography_quotes_dashes",
    ];
    for id in expected_ids {
        assert!(
            metadata.iter().any(|entry| entry.id == id),
            "missing metadata for {id}"
        );
    }

    // Verify all 12 new rule types are instantiable and match expected categories.
    let rule_instances: Vec<Box<dyn ProofRule>> = vec![
        Box::new(RepeatedWordRule),
        Box::new(ArticleAnRule),
        Box::new(SentenceCapitalizationRule),
        Box::new(UnpairedBracketsRule),
        Box::new(MixedCaseWordRule),
        Box::new(SubjectVerbCommonRule),
        Box::new(ConfusedWordsRule),
        Box::new(MultilingualPunctuationRule),
        Box::new(DoubleSpaceRule),
        Box::new(PunctuationSpacingRule),
        Box::new(RepeatedPunctuationRule),
        Box::new(PassiveVoiceRule),
        Box::new(WordinessRule),
        Box::new(TypographyQuotesDashesRule),
    ];
    assert_eq!(rule_instances.len(), 14);

    let mut engine = ProofEngine::with_default_packs_and_rules();
    engine.set_compliance_config(rocx_contracts::ComplianceConfig {
        enabled: false,
        ..Default::default()
    });

    // Positive detections across all 14 rules (with surrogate-pair emoji offset validation).
    let positive_cases: &[(&str, &str, &str)] = &[
        ("en-US", "the the", "grammar.repeated_word"),
        ("en-US", "a apple", "grammar.article_an"),
        ("en-US", "an book", "grammar.article_an"),
        ("en-US", "Hello. world", "grammar.sentence_capitalization"),
        ("en-US", "Hello (world", "grammar.unpaired_brackets"),
        ("en-US", "tHE THe hELLO", "grammar.mixed_case_word"),
        ("en-US", "they was late", "grammar.subject_verb_common"),
        ("en-US", "she were here", "grammar.subject_verb_common"),
        ("en-US", "alot could of", "grammar.confused_words"),
        ("en-US", "their is more then", "grammar.confused_words"),
        ("fr-FR", "Bonjour!", "grammar.multilingual_punctuation"),
        ("es-ES", "¿Hola", "grammar.multilingual_punctuation"),
        ("de-DE", "Hallo , Welt.", "grammar.multilingual_punctuation"),
        ("en-US", "Hello  world", "style.double_space"),
        ("en-US", "Hello ; world", "style.punctuation_spacing"),
        ("en-US", "Hello,world", "style.punctuation_spacing"),
        ("en-US", "What??", "style.repeated_punctuation"),
        ("en-US", "The report was written.", "style.passive_voice"),
        ("en-US", "We did it in order to win.", "style.wordiness"),
        ("en-US", "Wait--really...", "style.typography_quotes_dashes"),
    ];

    for (idx, (lang, text, expected_code)) in positive_cases.iter().enumerate() {
        let spans = engine
            .check_paragraph(
                NodeId(2_000 + idx as u64),
                &[ProofRunInput {
                    text,
                    lang: Some(lang),
                    no_proof: false,
                }],
            )
            .expect("positive rule check succeeds");
        assert!(
            spans.iter().any(|s| s.code == *expected_code),
            "expected '{expected_code}' on '{text}' ({lang}), got {spans:?}"
        );
    }

    // Emoji UTF-16 surrogate-pair offsets must match exact UTF-16 coordinates.
    let emoji_spans = engine
        .check_paragraph(
            NodeId(2_100),
            &[ProofRunInput {
                text: "😀 a apple",
                lang: Some("en-US"),
                no_proof: false,
            }],
        )
        .expect("emoji surrogate check succeeds");
    let article_span = emoji_spans
        .iter()
        .find(|s| s.code == "grammar.article_an")
        .expect("article_an span present");
    // "😀" = 2 UTF-16 units, " " = 1 -> "a" is at 3..4.
    assert_eq!(article_span.utf16_start, 3);
    assert_eq!(article_span.utf16_end, 4);
    assert_eq!(article_span.suggestions, vec!["an".to_owned()]);

    // Tricky negative cases: zero false positives from grammar/style rules.
    let negative_cases: &[(&str, &str)] = &[
        (
            "en-US",
            "An hour ago, an honest user met a university professor.",
        ),
        (
            "en-US",
            "A unique unit with a uniform European one-time MRI and HTML SQL pass.",
        ),
        (
            "en-US",
            "Use iOS, eBay, macOS, GitHub, LaTeX, and OpenType.",
        ),
        ("en-US", "Ask Dr. smith about e.g. next items."),
        (
            "en-US",
            "If he were king, I wish she were happy as though it were easy.",
        ),
        ("en-US", "Visit https://a.b/c,d for details..."),
        ("fr-FR", "Bonjour ; monde ! « Bonjour »."),
        ("es-ES", "¡Hola! ¿Cómo estás?"),
        ("de-DE", "Hallo, Welt."),
    ];

    for (idx, (lang, text)) in negative_cases.iter().enumerate() {
        let spans = engine
            .check_paragraph(
                NodeId(2_200 + idx as u64),
                &[ProofRunInput {
                    text,
                    lang: Some(lang),
                    no_proof: false,
                }],
            )
            .expect("negative case check succeeds");
        let rule_spans: Vec<_> = spans
            .iter()
            .filter(|s| s.category != ProofCategory::Spelling)
            .collect();
        // Allow optional typography suggestion on "..." only when TypographyQuotesDashesRule runs;
        // verify specifically no grammar or punctuation_spacing/repeated_punctuation false positives.
        let non_typo_spans: Vec<_> = rule_spans
            .into_iter()
            .filter(|s| !(text.contains("...") && s.code == "style.typography_quotes_dashes"))
            .collect();
        assert!(
            non_typo_spans.is_empty(),
            "unexpected false-positive rule spans on '{text}' ({lang}): {non_typo_spans:?}"
        );
    }

    // w:noProof suppresses grammar/style diagnostics cleanly.
    let no_proof_spans = engine
        .check_paragraph(
            NodeId(2_300),
            &[ProofRunInput {
                text: "a apple the the  tHE they was alot",
                lang: Some("en-US"),
                no_proof: true,
            }],
        )
        .expect("noProof check succeeds");
    assert!(
        no_proof_spans.is_empty(),
        "expected no spans under w:noProof, got {no_proof_spans:?}"
    );
}

#[test]
fn proof_rule_config_toggles_categories_and_individual_rules_cleanly() {
    use rocx_contracts::ProofRuleConfig;

    // Legacy ProofEngine::new() remains untouched (en-US only, 0 extra rules).
    let mut legacy = ProofEngine::new();
    let legacy_spans = legacy
        .check_paragraph(
            NodeId(3_000),
            &[ProofRunInput {
                text: "a apple the the  was written",
                lang: Some("en-US"),
                no_proof: false,
            }],
        )
        .expect("legacy check succeeds");
    assert!(
        legacy_spans
            .iter()
            .all(|s| s.category == ProofCategory::Spelling),
        "legacy ProofEngine::new() must register 0 extra rules, got {legacy_spans:?}"
    );

    let mut engine = ProofEngine::with_default_packs_and_rules();
    engine.set_compliance_config(rocx_contracts::ComplianceConfig {
        enabled: false,
        ..Default::default()
    });
    let runs = [ProofRunInput {
        text: "Hllo a apple was written",
        lang: Some("en-US"),
        no_proof: false,
    }];

    let baseline = engine
        .check_paragraph(NodeId(3_001), &runs)
        .expect("baseline");
    assert!(
        baseline
            .iter()
            .any(|s| s.category == ProofCategory::Spelling)
    );
    assert!(baseline.iter().any(|s| s.code == "grammar.article_an"));
    assert!(baseline.iter().any(|s| s.code == "style.passive_voice"));

    // Disable passive voice via disabled_rules -> invalidates cache and suppresses only that rule.
    let mut cfg = engine.rule_config().clone();
    cfg.disabled_rules.insert("style.passive_voice".to_owned());
    engine.set_rule_config(cfg);
    let without_passive = engine
        .check_paragraph(NodeId(3_001), &runs)
        .expect("without passive");
    assert!(!Arc::ptr_eq(&baseline, &without_passive));
    assert!(
        !without_passive
            .iter()
            .any(|s| s.code == "style.passive_voice")
    );
    assert!(
        without_passive
            .iter()
            .any(|s| s.code == "grammar.article_an")
    );
    assert!(
        without_passive
            .iter()
            .any(|s| s.category == ProofCategory::Spelling)
    );

    // Disable grammar category -> suppresses grammar rules while keeping spelling & style.
    let no_grammar = ProofRuleConfig {
        check_grammar: false,
        ..ProofRuleConfig::default()
    };
    engine.set_rule_config(no_grammar);
    let without_grammar = engine
        .check_paragraph(NodeId(3_001), &runs)
        .expect("without grammar");
    assert!(
        !without_grammar
            .iter()
            .any(|s| s.category == ProofCategory::Grammar)
    );
    assert!(
        without_grammar
            .iter()
            .any(|s| s.category == ProofCategory::Spelling)
    );
    assert!(
        without_grammar
            .iter()
            .any(|s| s.code == "style.passive_voice")
    );

    // ignore_rule suppresses individual rule and clear_ignored_rules restores it.
    assert!(engine.ignore_rule("style.passive_voice"));
    assert!(!engine.ignore_rule("style.passive_voice"));
    let after_ignore = engine
        .check_paragraph(NodeId(3_001), &runs)
        .expect("after ignore_rule");
    assert!(!after_ignore.iter().any(|s| s.code == "style.passive_voice"));

    engine.clear_ignored_rules();
    let after_clear = engine
        .check_paragraph(NodeId(3_001), &runs)
        .expect("after clear_ignored_rules");
    assert!(after_clear.iter().any(|s| s.code == "style.passive_voice"));

    // set_rule_enabled toggles disabled_rules cleanly.
    engine.set_rule_enabled("style.passive_voice", false);
    let after_disable = engine
        .check_paragraph(NodeId(3_001), &runs)
        .expect("after set_rule_enabled(false)");
    assert!(
        !after_disable
            .iter()
            .any(|s| s.code == "style.passive_voice")
    );

    engine.set_rule_enabled("style.passive_voice", true);
    let after_reenable = engine
        .check_paragraph(NodeId(3_001), &runs)
        .expect("after set_rule_enabled(true)");
    assert!(
        after_reenable
            .iter()
            .any(|s| s.code == "style.passive_voice")
    );

    // Disable spelling category -> suppresses spelling while keeping style.
    engine.set_rule_config(ProofRuleConfig {
        check_spelling: false,
        check_grammar: false,
        check_style: true,
        disabled_rules: Default::default(),
    });
    let style_only = engine
        .check_paragraph(NodeId(3_001), &runs)
        .expect("style only");
    assert!(
        !style_only
            .iter()
            .any(|s| s.category == ProofCategory::Spelling)
    );
    assert!(
        !style_only
            .iter()
            .any(|s| s.category == ProofCategory::Grammar)
    );
    assert!(style_only.iter().any(|s| s.code == "style.passive_voice"));
}

#[test]
fn compliance_packages_verify_multilingual_domains_and_ignore_occurrences() {
    use rocx_contracts::{ComplianceConfig, ComplianceDomain};

    let mut engine = ProofEngine::with_default_packs_and_rules();
    assert!(engine.compliance_config().enabled);
    assert_eq!(engine.list_compliance_packs().len(), 18);

    let runs = [
        ProofRunInput {
            text: "Due to the fact that \"colour\"--fails, ",
            lang: Some("en-US"),
            no_proof: false,
        },
        ProofRunInput {
            text: "et coeur!",
            lang: Some("fr-FR"),
            no_proof: false,
        },
    ];
    let spans = engine
        .check_paragraph(NodeId(4_001), &runs)
        .expect("compliance check");

    let comp_spans: Vec<_> = spans
        .iter()
        .filter(|s| s.category == ProofCategory::Compliance)
        .collect();
    assert!(comp_spans.iter().any(|s| {
        s.compliance
            .as_ref()
            .is_some_and(|m| m.domain == ComplianceDomain::Writing)
    }));
    assert!(comp_spans.iter().any(|s| {
        s.compliance
            .as_ref()
            .is_some_and(|m| m.domain == ComplianceDomain::Orthography)
    }));
    assert!(comp_spans.iter().any(|s| {
        s.compliance
            .as_ref()
            .is_some_and(|m| m.domain == ComplianceDomain::Typography)
    }));
    // Overlapping legacy double-hyphen rule is deduplicated in favor of Compliance.
    assert!(
        !spans
            .iter()
            .any(|s| s.code == "style.typography_quotes_dashes")
    );

    // Ignore one occurrence ("Don't check this") and verify only that occurrence disappears.
    let target = comp_spans
        .iter()
        .find(|s| s.code == "compliance.en-US.orthography.colour_to_color")
        .expect("colour span");
    let hash = target.compliance.as_ref().expect("meta").occurrence_hash;
    assert!(engine.ignore_compliance_occurrence(NodeId(4_001), &target.code, hash));
    let after_ignore = engine
        .check_paragraph(NodeId(4_001), &runs)
        .expect("after ignore");
    assert!(
        !after_ignore
            .iter()
            .any(|s| s.code == "compliance.en-US.orthography.colour_to_color")
    );
    assert!(
        after_ignore
            .iter()
            .any(|s| s.code == "compliance.fr-FR.orthography.coeur_ligature")
    );

    engine.set_compliance_config(ComplianceConfig {
        enabled: true,
        check_writing: false,
        check_orthography: false,
        check_typography: true,
        ..Default::default()
    });
    let typography_only = engine
        .check_paragraph(NodeId(4_001), &runs)
        .expect("typography only");
    assert!(typography_only.iter().any(|s| {
        s.compliance
            .as_ref()
            .is_some_and(|m| m.domain == ComplianceDomain::Typography)
    }));
    assert!(!typography_only.iter().any(|s| {
        s.compliance.as_ref().is_some_and(|m| {
            matches!(
                m.domain,
                ComplianceDomain::Writing | ComplianceDomain::Orthography
            )
        })
    }));
}
