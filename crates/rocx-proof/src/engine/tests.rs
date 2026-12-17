use std::sync::Arc;

use rocx_contracts::NodeId;

use super::ProofEngine;
use crate::ProofRunInput;
use crate::limits::MAX_PROOF_CACHE_ENTRIES;

#[test]
fn proof_cache_is_bounded_and_evicts_oldest_accessed_entries() {
    let mut engine = ProofEngine::new();
    let misspelled = [ProofRunInput {
        text: "Helo",
        lang: Some("en-US"),
        no_proof: false,
    }];
    let clean = [ProofRunInput {
        text: "Hello",
        lang: Some("en-US"),
        no_proof: false,
    }];

    // Populate NodeId(0) and NodeId(1) first with a misspelling so we can test Arc::ptr_eq.
    let p0_first = engine.check_paragraph(NodeId(0), &misspelled).expect("p0");
    let p1_first = engine.check_paragraph(NodeId(1), &misspelled).expect("p1");

    // Fill up to exact capacity (entries 0..MAX_PROOF_CACHE_ENTRIES).
    for id in 2..MAX_PROOF_CACHE_ENTRIES {
        engine
            .check_paragraph(NodeId(id as u64), &clean)
            .expect("fill cache");
    }
    assert_eq!(engine.cache.len(), MAX_PROOF_CACHE_ENTRIES);

    // Touch NodeId(0) so it becomes fresher than NodeId(1).
    let p0_hit = engine
        .check_paragraph(NodeId(0), &misspelled)
        .expect("p0 hit");
    assert!(Arc::ptr_eq(&p0_first, &p0_hit), "cache hit must reuse Arc");

    // Check up to 10_000 distinct NodeIds; cache must never exceed MAX_PROOF_CACHE_ENTRIES.
    for id in MAX_PROOF_CACHE_ENTRIES..10_000 {
        engine
            .check_paragraph(NodeId(id as u64), &clean)
            .expect("overflow cache");
        assert!(engine.cache.len() <= MAX_PROOF_CACHE_ENTRIES);
    }
    assert_eq!(engine.cache.len(), MAX_PROOF_CACHE_ENTRIES);
    assert_eq!(engine.cache_order.len(), engine.cache.len());
    let debug_repr = format!("{engine:?}");
    assert!(
        debug_repr.contains(&format!("cached_paragraphs: {MAX_PROOF_CACHE_ENTRIES}")),
        "unexpected Debug output: {debug_repr}"
    );

    // Check LRU eviction order: first overflow evicted NodeId(1), while NodeId(0) stayed until
    // enough new entries arrived, and NodeId(1) was definitely evicted -> new Arc on recheck.
    let p1_recomputed = engine
        .check_paragraph(NodeId(1), &misspelled)
        .expect("p1 recomputed after eviction");
    assert!(
        !Arc::ptr_eq(&p1_first, &p1_recomputed),
        "oldest untouched entry NodeId(1) must have been evicted"
    );
    assert_eq!(engine.cache.len(), MAX_PROOF_CACHE_ENTRIES);

    // Now repeat the exact LRU test on a freshly filled boundary:
    // insert 0..MAX_PROOF_CACHE_ENTRIES, hit NodeId(0), insert 1 new entry -> NodeId(1) evicted, NodeId(0) retained.
    let mut lru_engine = ProofEngine::new();
    let kept_first = lru_engine
        .check_paragraph(NodeId(0), &misspelled)
        .expect("kept");
    let evicted_first = lru_engine
        .check_paragraph(NodeId(1), &misspelled)
        .expect("evicted");
    for id in 2..MAX_PROOF_CACHE_ENTRIES {
        lru_engine
            .check_paragraph(NodeId(id as u64), &clean)
            .expect("fill");
    }
    let kept_hit = lru_engine
        .check_paragraph(NodeId(0), &misspelled)
        .expect("refresh NodeId(0)");
    assert!(Arc::ptr_eq(&kept_first, &kept_hit));

    lru_engine
        .check_paragraph(NodeId(MAX_PROOF_CACHE_ENTRIES as u64), &clean)
        .expect("insert one past cap");
    assert_eq!(lru_engine.cache.len(), MAX_PROOF_CACHE_ENTRIES);

    let kept_after = lru_engine
        .check_paragraph(NodeId(0), &misspelled)
        .expect("NodeId(0) should still be cached");
    assert!(
        Arc::ptr_eq(&kept_first, &kept_after),
        "recently accessed NodeId(0) must survive single eviction"
    );

    let evicted_after = lru_engine
        .check_paragraph(NodeId(1), &misspelled)
        .expect("NodeId(1) should have been evicted");
    assert!(
        !Arc::ptr_eq(&evicted_first, &evicted_after),
        "oldest untouched NodeId(1) must be evicted"
    );

    // Replacing an existing entry does not shrink or leak cache entries, and invalidate removes cleanly.
    lru_engine
        .check_paragraph(NodeId(0), &clean)
        .expect("replace NodeId(0) content");
    assert_eq!(lru_engine.cache.len(), MAX_PROOF_CACHE_ENTRIES);
    assert_eq!(lru_engine.cache_order.len(), lru_engine.cache.len());
    lru_engine.invalidate_paragraph(NodeId(0));
    assert_eq!(lru_engine.cache.len(), MAX_PROOF_CACHE_ENTRIES - 1);
    assert_eq!(lru_engine.cache_order.len(), lru_engine.cache.len());
    lru_engine.clear_cache();
    assert_eq!(lru_engine.cache.len(), 0);
    assert_eq!(lru_engine.cache_order.len(), 0);
}

#[test]
fn ignored_words_are_separate_from_custom_dictionary_and_invalidate_cache() {
    let mut engine = ProofEngine::new();
    let runs = [ProofRunInput {
        text: "Hllo wrld",
        lang: Some("en-US"),
        no_proof: false,
    }];

    let before = engine.check_paragraph(NodeId(1), &runs).expect("initial");
    assert_eq!(before.len(), 2);

    assert!(engine.ignore_word("  Hllo "));
    assert!(!engine.ignore_word("HLLO"));
    assert!(engine.ignored_words().contains("hllo"));
    assert!(engine.custom_dictionary().is_empty());

    let after_ignore = engine
        .check_paragraph(NodeId(1), &runs)
        .expect("after ignore");
    assert_eq!(after_ignore.len(), 1);
    assert_eq!(after_ignore[0].utf16_start, 5);

    assert!(engine.add_custom_word("wrld"));
    assert_eq!(engine.custom_dictionary().len(), 1);
    assert_eq!(engine.ignored_words().len(), 1);

    let after_custom = engine
        .check_paragraph(NodeId(1), &runs)
        .expect("after custom");
    assert!(after_custom.is_empty());

    engine.clear_ignored_words();
    assert!(engine.ignored_words().is_empty());
    let after_clear = engine
        .check_paragraph(NodeId(1), &runs)
        .expect("after clear_ignored_words");
    assert_eq!(after_clear.len(), 1);
    assert_eq!(after_clear[0].utf16_start, 0);
}

#[test]
fn load_user_dictionaries_from_dir_updates_active_dictionaries_and_invalidates_cache() {
    let dir = std::env::temp_dir().join(format!("rocx-proof-engine-dir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create test dir");
    std::fs::write(dir.join("fi-FI.aff"), "SET UTF-8\n").expect("write fi aff");
    std::fs::write(dir.join("fi-FI.dic"), "1\nterve\n").expect("write fi dic");

    let mut engine = ProofEngine::new();
    let fi_runs = [ProofRunInput {
        text: "terve maailma",
        lang: Some("fi-FI"),
        no_proof: false,
    }];
    let before = engine
        .check_paragraph(NodeId(99), &fi_runs)
        .expect("before");
    assert!(before.is_empty(), "unconfigured fi-FI skipped initially");

    let loaded = engine
        .load_user_dictionaries_from_dir(&dir)
        .expect("load user dir");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].language, "fi-FI");

    let after_load = engine
        .check_paragraph(NodeId(99), &fi_runs)
        .expect("after load");
    assert_eq!(after_load.len(), 1);
    assert_eq!(after_load[0].utf16_start, 6);

    assert!(
        engine
            .remove_user_dictionary(&crate::LanguageTag::parse("fi-FI"))
            .expect("remove fi-FI")
    );
    let after_remove = engine
        .check_paragraph(NodeId(99), &fi_runs)
        .expect("after remove");
    assert!(after_remove.is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn load_user_dictionaries_from_dir_preserves_engine_consistency_on_failure() {
    let dir = std::env::temp_dir().join(format!(
        "rocx-proof-engine-atomic-dir-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create test dir");
    std::fs::write(dir.join("da-DK.aff"), "SET UTF-8\n").expect("da aff");
    std::fs::write(dir.join("da-DK.dic"), "1\nhej\n").expect("da dic");
    std::fs::write(dir.join("sv-SE.aff"), "SET UTF-8\n").expect("sv aff");
    std::fs::write(dir.join("sv-SE.dic"), "not_a_count\n").expect("bad sv dic");

    let mut engine = ProofEngine::new();
    assert!(engine.load_user_dictionaries_from_dir(&dir).is_err());

    let packs = engine.list_dictionary_packs();
    assert_eq!(packs.len(), 1);
    assert_eq!(packs[0].language, "en-US");
    let da_spans = engine
        .check_paragraph(
            NodeId(100),
            &[ProofRunInput {
                text: "hej ukendt",
                lang: Some("da-DK"),
                no_proof: false,
            }],
        )
        .expect("da-DK remains unconfigured");
    assert!(da_spans.is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn register_builtin_grammar_rules_is_idempotent_and_ignores_blank_ids() {
    let mut engine = ProofEngine::with_default_packs_and_rules();
    let initial_rules = engine.rules.len();
    assert_eq!(initial_rules, 14);

    // Calling register_builtin_grammar_rules a second time must not duplicate rules.
    engine.register_builtin_grammar_rules();
    assert_eq!(engine.rules.len(), 14);

    assert!(!engine.ignore_rule("   "));
    assert!(engine.ignored_rules().is_empty());
    engine.set_rule_enabled("   ", false);
    assert!(engine.rule_config().disabled_rules.is_empty());
}

#[test]
fn languagetool_config_and_overlay_lifecycle_invalidate_cache_and_respect_rule_filters() {
    use rocx_contracts::LanguageToolConfig;

    use crate::{ProofCategory, ProofSeverity, ProofSpan, hash_paragraph_runs};

    let mut engine = ProofEngine::empty();
    assert!(!engine.languagetool_config().enabled);

    // Invalid SSRF endpoint is rejected when enabling LanguageTool.
    let bad_cfg = LanguageToolConfig {
        enabled: true,
        endpoint: "http://169.254.169.254/latest".to_owned(),
        allow_remote: false,
        timeout_ms: 3_000,
    };
    assert!(engine.set_languagetool_config(bad_cfg).is_err());

    let ok_cfg = LanguageToolConfig {
        enabled: true,
        ..LanguageToolConfig::default()
    };
    engine
        .set_languagetool_config(ok_cfg)
        .expect("valid loopback LanguageTool config accepted");
    assert!(engine.languagetool_config().enabled);

    let runs = [ProofRunInput {
        text: "Hello world.",
        lang: Some("en-US"),
        no_proof: false,
    }];
    let hash = hash_paragraph_runs(&runs);
    let initial = engine.check_paragraph(NodeId(7), &runs).expect("initial");
    assert!(initial.is_empty());

    // Storing an overlay invalidates cached spans immediately.
    engine.set_languagetool_overlay(
        NodeId(7),
        hash,
        vec![ProofSpan {
            paragraph_id: NodeId(7),
            utf16_start: 6,
            utf16_end: 11,
            category: ProofCategory::Grammar,
            severity: ProofSeverity::Warning,
            code: "languagetool.DEMO_RULE".to_owned(),
            message: "Demo grammar note".to_owned(),
            suggestions: vec!["earth".to_owned()],
            compliance: None,
        }],
    );
    let with_overlay = engine
        .check_paragraph(NodeId(7), &runs)
        .expect("overlay reflected immediately");
    assert_eq!(with_overlay.len(), 1);
    assert_eq!(with_overlay[0].code, "languagetool.DEMO_RULE");

    // Ignoring the LanguageTool rule suppresses it via cache invalidation.
    assert!(engine.ignore_rule("languagetool.DEMO_RULE"));
    let suppressed = engine
        .check_paragraph(NodeId(7), &runs)
        .expect("ignored LT rule filtered");
    assert!(suppressed.is_empty());
    engine.clear_ignored_rules();

    // clear_languagetool_overlays invalidates affected cache immediately.
    assert_eq!(
        engine
            .check_paragraph(NodeId(7), &runs)
            .expect("overlay active again")
            .len(),
        1
    );
    engine.clear_languagetool_overlays();
    assert!(
        engine
            .check_paragraph(NodeId(7), &runs)
            .expect("overlay cleared immediately")
            .is_empty()
    );

    // Disabling LanguageTool after enabling clears overlays and invalidates cache.
    engine.set_languagetool_overlay(
        NodeId(7),
        hash,
        vec![ProofSpan {
            paragraph_id: NodeId(7),
            utf16_start: 0,
            utf16_end: 5,
            category: ProofCategory::Style,
            severity: ProofSeverity::Suggestion,
            code: "languagetool.STYLE_RULE".to_owned(),
            message: "Style".to_owned(),
            suggestions: Vec::new(),
            compliance: None,
        }],
    );
    engine
        .set_languagetool_config(LanguageToolConfig::default())
        .expect("disable LT config");
    assert!(
        engine
            .check_paragraph(NodeId(7), &runs)
            .expect("disabling LT clears overlays")
            .is_empty()
    );
}

#[test]
fn squiggle_only_check_skips_suggestions_and_upgrades_cleanly_on_full_check_and_suggest_word() {
    let mut engine = ProofEngine::with_bundled_packs();
    let runs = [ProofRunInput {
        text: "Hllo wrld.",
        lang: Some("en-GB"),
        no_proof: false,
    }];
    let squiggles = engine
        .check_paragraph_squiggles(NodeId(99), &runs)
        .expect("squiggle check");
    assert!(!squiggles.is_empty());
    assert!(squiggles.iter().all(|s| s.suggestions.is_empty()));

    let full = engine
        .check_paragraph(NodeId(99), &runs)
        .expect("full check upgrades cache");
    assert_eq!(full.len(), squiggles.len());
    assert!(full.iter().any(|s| !s.suggestions.is_empty()));

    let direct = engine.suggest_word("Hllo", &crate::LanguageTag::parse("en-GB"));
    assert!(!direct.is_empty());
    let cached = engine.suggest_word("Hllo", &crate::LanguageTag::parse("en-GB"));
    assert_eq!(direct, cached);

    engine.clear_cache();
    assert!(engine.suggestion_cache.is_empty());
}

#[test]
fn indigenous_orthography_glottal_stops_and_combining_tilde_spellcheck_cleanly() {
    let aff =
        "SET UTF-8\nWORDCHARS '-’ʼꞌ\u{0303}\nICONV 2\nICONV ’ '\nICONV ʼ '\nMAP 1\nMAP gg̃GG̃\n";
    let dic = "6\n're\n'Ybatatã\nág\u{0303}a\nka'a\nkẽso\nỹrỹ\n";

    let mut engine = ProofEngine::with_bundled_packs();
    engine
        .install_user_dictionary(crate::LanguageTag::parse("yrl-BR"), aff, dic)
        .expect("install indigenous test dict");

    let valid_spans = engine
        .check_paragraph(
            NodeId(101),
            &[ProofRunInput {
                text: "ka'a ka’a kaʼa ág\u{0303}a kẽso ỹrỹ 're 'Ybatatã",
                lang: Some("yrl-BR"),
                no_proof: false,
            }],
        )
        .expect("indigenous valid text");
    assert!(
        valid_spans.is_empty(),
        "expected no false positives on valid indigenous orthography, got {valid_spans:?}"
    );

    let typo_spans = engine
        .check_paragraph(
            NodeId(102),
            &[ProofRunInput {
                text: "ág\u{0303}a typo_word 'ka'a'",
                lang: Some("yrl-BR"),
                no_proof: false,
            }],
        )
        .expect("indigenous typo text");
    assert!(typo_spans.iter().any(|s| s.utf16_start == 5));
    assert!(typo_spans.iter().all(|s| s.utf16_start != 0));

    // Regression check: quoted English words are still checked cleanly without leading quote interference.
    let en_spans = engine
        .check_paragraph(
            NodeId(103),
            &[ProofRunInput {
                text: "'hello' 're'",
                lang: Some("en-US"),
                no_proof: false,
            }],
        )
        .expect("quoted english");
    assert!(en_spans.iter().all(|s| s.utf16_start != 1));
}

#[test]
fn na_indigenous_scripts_and_diacritics_spellcheck_cleanly() {
    let mut engine = ProofEngine::with_bundled_packs();

    // Navajo non-precomposable high-tone nasal vowels (ogonek + U+0301), barred-l, and glottal.
    let nv_aff = "SET UTF-8\nWORDCHARS '-’ʼꞌ\u{0301}\u{0328}\nICONV 2\nICONV ’ '\nICONV ʼ '\n";
    let nv_dic = "3\nDiné\nabid\ną\u{0301}ł\n";
    engine
        .install_user_dictionary(crate::LanguageTag::parse("nv-US"), nv_aff, nv_dic)
        .expect("install nv-US");
    let nv_ok = engine
        .check_paragraph(
            NodeId(110),
            &[ProofRunInput {
                text: "Diné abid ą\u{0301}ł",
                lang: Some("nv-US"),
                no_proof: false,
            }],
        )
        .expect("nv valid");
    assert!(nv_ok.is_empty(), "unexpected Navajo spans: {nv_ok:?}");
    let nv_bad = engine
        .check_paragraph(
            NodeId(111),
            &[ProofRunInput {
                text: "Diné xzqvbad",
                lang: Some("nv-US"),
                no_proof: false,
            }],
        )
        .expect("nv typo");
    assert_eq!(nv_bad.len(), 1);

    // Cherokee syllabary.
    let chr_aff = "SET UTF-8\n";
    let chr_dic = "2\nᏣᎳᎩ\nᎠᎢ\n";
    engine
        .install_user_dictionary(crate::LanguageTag::parse("chr-US"), chr_aff, chr_dic)
        .expect("install chr-US");
    let chr_ok = engine
        .check_paragraph(
            NodeId(112),
            &[ProofRunInput {
                text: "ᏣᎳᎩ ᎠᎢ",
                lang: Some("chr-US"),
                no_proof: false,
            }],
        )
        .expect("chr valid");
    assert!(chr_ok.is_empty(), "unexpected Cherokee spans: {chr_ok:?}");
    let chr_bad = engine
        .check_paragraph(
            NodeId(113),
            &[ProofRunInput {
                text: "ᏣᎳᎩ ᏄᏄᏄ",
                lang: Some("chr-US"),
                no_proof: false,
            }],
        )
        .expect("chr typo");
    assert_eq!(chr_bad.len(), 1);

    // Dual-script Inuktitut (UCAS syllabics + Latin Roman orthography).
    let iu_aff = "SET UTF-8\nWORDCHARS '-\n";
    let iu_dic = "2\nᐃᓄᒃᑎᑐᑦ\naanniaq\n";
    engine
        .install_user_dictionary(crate::LanguageTag::parse("iu-CA"), iu_aff, iu_dic)
        .expect("install iu-CA");
    let iu_ok = engine
        .check_paragraph(
            NodeId(114),
            &[ProofRunInput {
                text: "ᐃᓄᒃᑎᑐᑦ aanniaq",
                lang: Some("iu-CA"),
                no_proof: false,
            }],
        )
        .expect("iu valid");
    assert!(iu_ok.is_empty(), "unexpected Inuktitut spans: {iu_ok:?}");

    // Lakota carons / eng / modifier apostrophe & Mohawk medial colon / modifier colon.
    let lkt_aff = "SET UTF-8\nWORDCHARS '-’ʼ\nICONV 2\nICONV ’ '\nICONV ʼ '\n";
    let lkt_dic = "2\nLakȟóta\nčháŋ\n";
    engine
        .install_user_dictionary(crate::LanguageTag::parse("lkt-US"), lkt_aff, lkt_dic)
        .expect("install lkt-US");
    let lkt_ok = engine
        .check_paragraph(
            NodeId(115),
            &[ProofRunInput {
                text: "Lakȟóta čháŋ",
                lang: Some("lkt-US"),
                no_proof: false,
            }],
        )
        .expect("lkt valid");
    assert!(lkt_ok.is_empty(), "unexpected Lakota spans: {lkt_ok:?}");

    let moh_aff = "SET UTF-8\nWORDCHARS '-:\u{A789}\nICONV 1\nICONV \u{A789} :\n";
    let moh_dic = "1\nshé:kon\n";
    engine
        .install_user_dictionary(crate::LanguageTag::parse("moh-CA"), moh_aff, moh_dic)
        .expect("install moh-CA");
    let moh_ok = engine
        .check_paragraph(
            NodeId(116),
            &[ProofRunInput {
                text: "shé:kon shé\u{A789}kon",
                lang: Some("moh-CA"),
                no_proof: false,
            }],
        )
        .expect("moh valid");
    assert!(moh_ok.is_empty(), "unexpected Mohawk spans: {moh_ok:?}");
}

#[test]
fn managed_custom_dictionary_is_read_only_and_extension_registries_attach() {
    use crate::{CustomDictionary, LanguageTag, LiangHyphenator, ThesaurusIndex};

    let mut engine = ProofEngine::new();
    let runs = [ProofRunInput {
        text: "RocxCorpTerm",
        lang: Some("en-US"),
        no_proof: false,
    }];
    let before = engine
        .check_paragraph(NodeId(101), &runs)
        .expect("initial check");
    assert_eq!(before.len(), 1);

    let mut managed = CustomDictionary::new();
    managed.add("RocxCorpTerm");
    engine.set_managed_custom_dictionary(managed);
    assert_eq!(engine.managed_custom_dictionary().len(), 1);
    assert!(
        engine
            .check_paragraph(NodeId(101), &runs)
            .expect("managed term accepted")
            .is_empty()
    );

    // User removal must not strip managed corporate terms.
    assert!(!engine.remove_custom_word("RocxCorpTerm"));
    assert!(
        engine
            .check_paragraph(NodeId(101), &runs)
            .expect("managed term still accepted")
            .is_empty()
    );

    // Replacing with empty clears managed words and invalidates cache.
    engine.set_managed_custom_dictionary(CustomDictionary::new());
    assert_eq!(
        engine
            .check_paragraph(NodeId(101), &runs)
            .expect("cache invalidated after managed dict reset")
            .len(),
        1
    );

    // Registering an extra hyphenator and thesaurus attaches cleanly.
    let hyph = LiangHyphenator::from_pattern_str("1ba\n").expect("valid pattern");
    let pl_tag = LanguageTag::parse("pl-PL");
    engine
        .register_hyphenator(pl_tag.clone(), hyph)
        .expect("register hyphenator");
    assert!(engine.hyphenator_for(&pl_tag).is_some());

    let idx = ThesaurusIndex::from_dat_str("UTF-8\nfast|1\n(adj)|quick|rapid\n")
        .expect("valid thesaurus");
    engine
        .register_thesaurus(pl_tag.clone(), idx)
        .expect("register thesaurus");
    let entry = engine
        .lookup_thesaurus("fast", &pl_tag)
        .expect("registered thesaurus lookup");
    assert_eq!(entry.headword, "fast");
}
