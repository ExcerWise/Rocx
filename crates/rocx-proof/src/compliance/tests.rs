use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_contracts::{ComplianceConfig, ComplianceDomain, DictionaryPackSource, NodeId};

use super::{BUNDLED_COMPLIANCE_LOCALES, ComplianceRegistry};
use crate::compliance::evaluator::compute_occurrence_hash;
use crate::compliance::schema::parse_and_validate_pack;
use crate::language::{LanguageTag, ProofRunInput};
use crate::{ProofCategory, ProofEngine, ProofError, ProofSeverity};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rocx_compliance_test_{prefix}_{}_{}",
            std::process::id(),
            seq
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn all_eighteen_bundled_packs_load_and_cover_all_three_domains() {
    let reg = ComplianceRegistry::with_bundled_packs();
    assert_eq!(
        reg.len(),
        BUNDLED_COMPLIANCE_LOCALES.len() + crate::compliance::BUNDLED_ACADEMIC_PACK_IDS.len()
    );
    let packs = reg.list_packs();
    assert_eq!(packs.len(), 26);

    for locale in BUNDLED_COMPLIANCE_LOCALES {
        let pack = reg
            .get(locale)
            .unwrap_or_else(|| panic!("missing bundled pack for `{locale}`"));
        assert_eq!(pack.language, locale);
        assert!(!pack.sources.is_empty());
        assert!(
            pack.rules
                .iter()
                .any(|r| r.domain == ComplianceDomain::Writing),
            "pack `{locale}` missing writing rule"
        );
        assert!(
            pack.rules
                .iter()
                .any(|r| r.domain == ComplianceDomain::Orthography),
            "pack `{locale}` missing orthography rule"
        );
        assert!(
            pack.rules
                .iter()
                .any(|r| r.domain == ComplianceDomain::Typography),
            "pack `{locale}` missing typography rule"
        );
    }

    assert_eq!(
        reg.resolve(&LanguageTag::parse("en-AU"))
            .expect("en-* fallback")
            .language,
        "en-US"
    );
    assert_eq!(
        reg.resolve(&LanguageTag::parse("fr-CA"))
            .expect("fr-* fallback")
            .language,
        "fr-FR"
    );
    assert_eq!(
        reg.resolve(&LanguageTag::parse("ja-JP"))
            .expect("ja-JP -> ja")
            .language,
        "ja"
    );
    assert_eq!(
        reg.resolve(&LanguageTag::parse("ko-KR"))
            .expect("ko-KR -> ko")
            .language,
        "ko"
    );
}

#[test]
fn korean_compliance_pack_flags_orthography_typography_and_writing() {
    let mut engine = ProofEngine::with_default_packs_and_rules();
    engine.set_rule_config(rocx_contracts::ProofRuleConfig {
        check_spelling: false,
        check_grammar: false,
        check_style: false,
        ..Default::default()
    });

    let spans = engine
        .check_paragraph(
            NodeId(106),
            &[ProofRunInput {
                text: "\"한글\"... 안되요 되서 몇일 금새 어떻해 미리 예방 역전앞",
                lang: Some("ko-KR"),
                no_proof: false,
            }],
        )
        .expect("ko-KR compliance check");

    assert!(spans.iter().any(|s| {
        s.compliance
            .as_ref()
            .is_some_and(|m| m.domain == ComplianceDomain::Typography && m.language == "ko")
    }));
    assert!(spans.iter().any(|s| {
        s.compliance
            .as_ref()
            .is_some_and(|m| m.domain == ComplianceDomain::Orthography && m.language == "ko")
    }));
    assert!(spans.iter().any(|s| {
        s.compliance
            .as_ref()
            .is_some_and(|m| m.domain == ComplianceDomain::Writing && m.language == "ko")
    }));
    for expected in [
        "안 돼요",
        "돼서",
        "며칠",
        "금세",
        "어떡해",
        "예방",
        "역전",
        "……",
    ] {
        assert!(
            spans
                .iter()
                .any(|s| s.suggestions.iter().any(|g| g == expected)),
            "missing expected suggestion `{expected}` in {spans:?}"
        );
    }
}

#[test]
fn multilingual_runs_surrogate_offsets_exclusions_and_domain_toggles() {
    let mut engine = ProofEngine::with_default_packs_and_rules();
    engine.set_rule_config(rocx_contracts::ProofRuleConfig {
        check_spelling: false,
        check_grammar: true,
        check_style: true,
        ..Default::default()
    });

    let runs = [
        ProofRunInput {
            text: "😀 \"Hello\" colour -- due to the fact that ",
            lang: Some("en-US"),
            no_proof: false,
        },
        ProofRunInput {
            text: "coeur Janvier! ",
            lang: Some("fr-FR"),
            no_proof: false,
        },
        ProofRunInput {
            text: "https://example.org/colour--test user@example.com ",
            lang: Some("en-US"),
            no_proof: false,
        },
        ProofRunInput {
            text: "colour -- ignored",
            lang: Some("en-US"),
            no_proof: true,
        },
    ];

    let spans = engine
        .check_paragraph(NodeId(42), &runs)
        .expect("multilingual check");
    assert!(spans.iter().all(|s| s.category == ProofCategory::Compliance
        || s.category == ProofCategory::Grammar
        || s.category == ProofCategory::Style));
    assert!(spans.iter().any(|s| {
        s.category == ProofCategory::Compliance
            && s.severity == ProofSeverity::Warning
            && s.code == "compliance.en-US.typography.smart_quotes"
            && s.utf16_start == 3
            && s.utf16_end == 4
    }));
    assert!(
        spans
            .iter()
            .any(|s| s.code == "compliance.en-US.orthography.colour_to_color")
    );
    assert!(
        spans
            .iter()
            .any(|s| s.code == "compliance.en-US.writing.due_to_the_fact_that")
    );
    assert!(
        spans
            .iter()
            .any(|s| s.code == "compliance.fr-FR.orthography.coeur_ligature")
    );
    assert!(
        spans
            .iter()
            .any(|s| s.code == "compliance.fr-FR.orthography.lowercase_months_days")
    );
    assert!(
        spans
            .iter()
            .any(|s| s.code == "compliance.fr-FR.typography.high_punctuation_nbsp")
    );

    // Excluded URLs and no_proof runs must not emit compliance spans.
    let url_start_utf16 = "😀 \"Hello\" colour -- due to the fact that coeur Janvier! "
        .encode_utf16()
        .count() as u32;
    assert!(
        !spans.iter().any(|s| {
            s.category == ProofCategory::Compliance && s.utf16_start >= url_start_utf16
        }),
        "URL/email/noProof tail emitted unexpected compliance spans: {spans:?}"
    );

    // Toggle domains: typography only.
    engine.set_compliance_config(ComplianceConfig {
        enabled: true,
        check_writing: false,
        check_orthography: false,
        check_typography: true,
        ..Default::default()
    });
    let typo_only = engine
        .check_paragraph(NodeId(42), &runs)
        .expect("typography only");
    assert!(typo_only.iter().any(|s| {
        s.compliance
            .as_ref()
            .is_some_and(|m| m.domain == ComplianceDomain::Typography)
    }));
    assert!(!typo_only.iter().any(|s| {
        s.compliance.as_ref().is_some_and(|m| {
            matches!(
                m.domain,
                ComplianceDomain::Writing | ComplianceDomain::Orthography
            )
        })
    }));

    // Disable compliance master toggle.
    engine.set_compliance_config(ComplianceConfig {
        enabled: false,
        ..Default::default()
    });
    let disabled = engine
        .check_paragraph(NodeId(42), &runs)
        .expect("compliance disabled");
    assert!(
        !disabled
            .iter()
            .any(|s| s.category == ProofCategory::Compliance)
    );
}

#[test]
fn occurrence_ignore_survives_unrelated_edits_and_resets_cleanly() {
    let mut engine = ProofEngine::with_default_packs_and_rules();
    engine.set_rule_config(rocx_contracts::ProofRuleConfig {
        check_spelling: false,
        check_grammar: false,
        check_style: false,
        ..Default::default()
    });

    let para = NodeId(99);
    let initial_runs = [ProofRunInput {
        text: "In this document, the colour of the first colour sample.",
        lang: Some("en-US"),
        no_proof: false,
    }];
    let initial = engine
        .check_paragraph(para, &initial_runs)
        .expect("initial");
    let colour_spans: Vec<_> = initial
        .iter()
        .filter(|s| s.code == "compliance.en-US.orthography.colour_to_color")
        .collect();
    assert_eq!(colour_spans.len(), 2);

    let first_meta = colour_spans[0]
        .compliance
        .as_ref()
        .expect("compliance meta");
    assert!(engine.ignore_compliance_occurrence(
        para,
        &colour_spans[0].code,
        first_meta.occurrence_hash
    ));
    assert_eq!(engine.ignored_compliance_occurrence_count(), 1);

    // Even after prepending an unrelated sentence earlier in the paragraph, the 16-char
    // context hash around the first occurrence stays identical and remains suppressed.
    let shifted_runs = [ProofRunInput {
        text: "Updated introduction. In this document, the colour of the first colour sample.",
        lang: Some("en-US"),
        no_proof: false,
    }];
    let after_shift = engine
        .check_paragraph(para, &shifted_runs)
        .expect("after shift");
    let remaining: Vec<_> = after_shift
        .iter()
        .filter(|s| s.code == "compliance.en-US.orthography.colour_to_color")
        .collect();
    assert_eq!(remaining.len(), 1);

    engine.clear_ignored_compliance_occurrences();
    assert_eq!(engine.ignored_compliance_occurrence_count(), 0);
    let restored = engine
        .check_paragraph(para, &shifted_runs)
        .expect("after clear");
    assert_eq!(
        restored
            .iter()
            .filter(|s| s.code == "compliance.en-US.orthography.colour_to_color")
            .count(),
        2
    );

    let h1 = compute_occurrence_hash("r", "colour", "The ", " of");
    let h2 = compute_occurrence_hash("r", "colour", "second ", " sample");
    assert_ne!(h1, h2);
}

#[test]
fn script_specific_matchers_and_user_pack_loading_work_and_validate() {
    let mut engine = ProofEngine::with_default_packs_and_rules();
    engine.set_rule_config(rocx_contracts::ProofRuleConfig {
        check_spelling: false,
        check_grammar: false,
        check_style: false,
        ..Default::default()
    });

    // Arabic script punctuation + German DIN 5008 NBSP + Japanese/Chinese + Hindi + Hebrew.
    let ar = engine
        .check_paragraph(
            NodeId(101),
            &[ProofRunInput {
                text: "مرحبا, كيف حالك?",
                lang: Some("ar"),
                no_proof: false,
            }],
        )
        .expect("ar");
    assert!(
        ar.iter()
            .any(|s| s.code == "compliance.ar.typography.arabic_punctuation")
    );

    let de = engine
        .check_paragraph(
            NodeId(102),
            &[ProofRunInput {
                text: "Es sind 25% und 10-20 Jahre daß wir warten.",
                lang: Some("de-DE"),
                no_proof: false,
            }],
        )
        .expect("de");
    assert!(
        de.iter()
            .any(|s| s.code == "compliance.de-DE.typography.number_unit_nbsp")
    );
    assert!(
        de.iter()
            .any(|s| s.code == "compliance.de-DE.typography.gedankenstrich")
    );
    assert!(
        de.iter()
            .any(|s| s.code == "compliance.de-DE.orthography.dass_reform")
    );

    let ja = engine
        .check_paragraph(
            NodeId(103),
            &[ProofRunInput {
                text: "日本語,テスト.",
                lang: Some("ja"),
                no_proof: false,
            }],
        )
        .expect("ja");
    assert!(
        ja.iter()
            .any(|s| s.code == "compliance.ja.typography.fullwidth_punctuation")
    );

    let hi = engine
        .check_paragraph(
            NodeId(104),
            &[ProofRunInput {
                text: "यह सही है.",
                lang: Some("hi"),
                no_proof: false,
            }],
        )
        .expect("hi");
    assert!(
        hi.iter()
            .any(|s| s.code == "compliance.hi.typography.devanagari_danda")
    );

    // User compliance pack installation, validation errors, and removal.
    let temp = TempDirGuard::new("user_pack");
    let custom_json = r#"{
            "id": "compliance.sv-SE",
            "language": "sv-SE",
            "version": "1.0.0",
            "sources": ["Svenska skrivregler"],
            "rules": [{
                "id": "compliance.sv-SE.orthography.dom",
                "domain": "orthography",
                "title": "Standard: de/dem",
                "description": "Avoid informal 'dom'.",
                "sourceRef": "Språkrådet",
                "matcher": {
                    "kind": "literal",
                    "pattern": "dom",
                    "replacement": "de",
                    "caseSensitive": false,
                    "wholeWord": true
                }
            }]
        }"#;
    std::fs::write(temp.path().join("sv-SE.json"), custom_json).expect("write user pack");
    let loaded = engine
        .load_user_compliance_packs_from_dir(temp.path())
        .expect("load dir");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].language, "sv-SE");
    assert_eq!(loaded[0].source, DictionaryPackSource::User);

    let sv = engine
        .check_paragraph(
            NodeId(105),
            &[ProofRunInput {
                text: "Vi såg dom igår.",
                lang: Some("sv-SE"),
                no_proof: false,
            }],
        )
        .expect("sv");
    assert_eq!(sv.len(), 1);
    assert!(
        engine
            .remove_user_compliance_pack(&LanguageTag::parse("sv-SE"))
            .expect("remove sv")
    );
    assert!(matches!(
        engine.remove_user_compliance_pack(&LanguageTag::parse("en-US")),
        Err(ProofError::InvalidCompliancePack(_))
    ));
    assert!(
        parse_and_validate_pack(
            "{\"id\":\"\",\"language\":\"en-US\",\"version\":\"1\",\"sources\":[],\"rules\":[]}"
        )
        .is_err()
    );
}

#[test]
fn opt_in_rule_and_pack_toggles_work_accurately() {
    let mut engine = ProofEngine::with_default_packs_and_rules();
    engine.set_rule_config(rocx_contracts::ProofRuleConfig {
        check_spelling: false,
        check_grammar: false,
        check_style: false,
        ..Default::default()
    });
    let rule_id = "compliance.en-US.orthography.latin_abbr_comma";
    let runs = [ProofRunInput {
        text: "Use examples, e.g. cats and dogs.",
        lang: Some("en-US"),
        no_proof: false,
    }];

    let rules_default = engine.list_compliance_rules(Some(&LanguageTag::parse("en-US")));
    let opt_in = rules_default
        .iter()
        .find(|r| r.id == rule_id)
        .expect("opt-in rule present");
    assert!(!opt_in.enabled_by_default);
    assert!(!opt_in.enabled);
    assert!(
        !engine
            .check_paragraph(NodeId(201), &runs)
            .expect("default check")
            .iter()
            .any(|s| s.code == rule_id)
    );

    let mut cfg = ComplianceConfig::default();
    cfg.enabled_rules.insert(rule_id.to_owned());
    engine.set_compliance_config(cfg.clone());
    let rules_enabled = engine.list_compliance_rules(Some(&LanguageTag::parse("en-US")));
    assert!(
        rules_enabled
            .iter()
            .find(|r| r.id == rule_id)
            .expect("opt-in rule")
            .enabled
    );
    assert!(
        engine
            .check_paragraph(NodeId(201), &runs)
            .expect("opt-in enabled check")
            .iter()
            .any(|s| s.code == rule_id)
    );

    // Pack-level disable stops the bundled pack from firing.
    cfg.disabled_packs.insert("compliance.en-US".to_owned());
    engine.set_compliance_config(cfg);
    assert!(
        engine
            .check_paragraph(NodeId(201), &runs)
            .expect("disabled pack")
            .is_empty()
    );
}

#[test]
fn layered_additive_extend_global_and_locked_managed_packs() {
    let mut engine = ProofEngine::with_default_packs_and_rules();
    engine.set_rule_config(rocx_contracts::ProofRuleConfig {
        check_spelling: false,
        check_grammar: false,
        check_style: false,
        ..Default::default()
    });

    let global_pack = r#"{
        "schemaVersion": 2,
        "id": "acme.global-brand",
        "name": "Acme Brand",
        "language": "*",
        "mode": "additive",
        "version": "1.0.0",
        "rules": [{
            "id": "acme.brand.casing",
            "domain": "orthography",
            "title": "Brand Casing",
            "description": "Use canonical product casing.",
            "sourceRef": "Acme Guide",
            "severity": "error",
            "matcher": {
                "kind": "terminology",
                "entries": [{
                    "patterns": ["utilize", "synergy"],
                    "replacements": [],
                    "message": "Avoid corporate jargon: {match}"
                }],
                "exactCasing": ["Rocx Pro"]
            }
        }]
    }"#;
    engine
        .install_user_compliance_pack_json(global_pack)
        .expect("install global additive");

    let extend_pack = r#"{
        "schemaVersion": 2,
        "id": "user.en-US-override",
        "language": "en-US",
        "mode": "extend",
        "extends": "compliance.en-US",
        "version": "1.0.0",
        "disabledRuleIds": ["compliance.en-US.orthography.colour_to_color"],
        "rules": [{
            "id": "user.en-US.no_exclamation",
            "domain": "writing",
            "title": "Limit Exclamations",
            "description": "No exclamation marks in formal text.",
            "sourceRef": "Internal",
            "matcher": { "kind": "paragraphMetrics", "maxExclamationMarks": 0 }
        }]
    }"#;
    engine
        .install_user_compliance_pack_json(extend_pack)
        .expect("install extend");

    let spans = engine
        .check_paragraph(
            NodeId(202),
            &[
                ProofRunInput {
                    text: "We utilize rocx pro colour! ",
                    lang: Some("en-US"),
                    no_proof: false,
                },
                ProofRunInput {
                    text: "Bon utilisation de rocx pro.",
                    lang: Some("fr-FR"),
                    no_proof: false,
                },
            ],
        )
        .expect("layered check");

    assert!(
        spans
            .iter()
            .any(|s| s.code == "acme.brand.casing" && s.severity == ProofSeverity::Error)
    );
    assert!(spans.iter().any(|s| s.code == "user.en-US.no_exclamation"));
    assert!(
        !spans
            .iter()
            .any(|s| s.code == "compliance.en-US.orthography.colour_to_color"),
        "extend pack disabledRuleIds must suppress colour_to_color"
    );
    // Global "*" pack also ran on fr-FR run.
    assert!(
        spans
            .iter()
            .filter(|s| s.code == "acme.brand.casing" && s.suggestions == vec!["Rocx Pro"])
            .count()
            == 2
    );

    // Locked managed pack runs even when user disables compliance master switch.
    let managed = crate::compliance::compile::parse_and_compile_pack(
        r#"{
            "schemaVersion": 2,
            "id": "corp.mandatory",
            "language": "*",
            "mode": "additive",
            "version": "1.0.0",
            "rules": [{
                "id": "corp.forbidden_word",
                "domain": "writing",
                "title": "Restricted Term",
                "description": "Do not use restricted term.",
                "sourceRef": "Policy 1",
                "matcher": { "kind": "literal", "pattern": "TOPSECRET", "caseSensitive": true, "wholeWord": true }
            }]
        }"#,
    )
    .expect("compile managed");
    engine
        .set_managed_compliance_packs(vec![managed])
        .expect("set managed");
    engine.set_managed_compliance_locked(true);
    engine.set_compliance_config(ComplianceConfig {
        enabled: false,
        ..Default::default()
    });
    let locked_spans = engine
        .check_paragraph(
            NodeId(203),
            &[ProofRunInput {
                text: "Contains TOPSECRET data.",
                lang: Some("en-US"),
                no_proof: false,
            }],
        )
        .expect("locked managed check");
    assert_eq!(locked_spans.len(), 1);
    assert_eq!(locked_spans[0].code, "corp.forbidden_word");
    assert!(locked_spans[0].suggestions.is_empty());
    assert!(
        !locked_spans[0]
            .compliance
            .as_ref()
            .expect("meta")
            .auto_fix_safe
    );
    assert!(matches!(
        engine.remove_user_compliance_pack_by_id("corp.mandatory"),
        Err(ProofError::InvalidCompliancePack(_))
    ));
}

#[test]
fn new_and_upgraded_text_matchers_regex_safety_export_and_validate() {
    let pack_json = r#"{
        "schemaVersion": 2,
        "id": "test.all-matchers",
        "language": "en-US",
        "mode": "additive",
        "version": "2.0.0",
        "rules": [
            {
                "id": "m.literal_multi",
                "domain": "writing",
                "title": "Multi Literal",
                "description": "Suggest multiple replacements.",
                "sourceRef": "Test",
                "matcher": { "kind": "literal", "pattern": "utilize", "replacements": ["use", "apply"] }
            },
            {
                "id": "m.punct_after",
                "domain": "typography",
                "title": "No Space After Open Paren",
                "description": "Trim space after '('.",
                "sourceRef": "Test",
                "matcher": { "kind": "punctuationSpacing", "punctuation": ["("], "forbidAfter": true }
            },
            {
                "id": "m.num_empty_sep",
                "domain": "typography",
                "title": "No Space Before Percent",
                "description": "Write 50% without space.",
                "sourceRef": "Test",
                "matcher": { "kind": "numberUnitSpace", "units": ["%"], "separator": "" }
            },
            {
                "id": "m.num_prefix",
                "domain": "typography",
                "title": "No Space After Dollar",
                "description": "Write $100 without space.",
                "sourceRef": "Test",
                "matcher": { "kind": "numberUnitSpace", "units": ["$"], "separator": "", "position": "before" }
            },
            {
                "id": "m.cap_required",
                "domain": "orthography",
                "title": "Required Casing",
                "description": "Canonical casing and sentence start.",
                "sourceRef": "Test",
                "matcher": { "kind": "capitalization", "requiredCasing": ["GitHub"], "requireSentenceInitial": true }
            },
            {
                "id": "m.regex_date",
                "domain": "orthography",
                "title": "ISO Date",
                "description": "Convert MM/DD/YYYY to YYYY-MM-DD.",
                "sourceRef": "Test",
                "excludePatterns": ["00/00/0000"],
                "matcher": {
                    "kind": "pattern",
                    "regex": "\\b(\\d{2})/(\\d{2})/(\\d{4})\\b",
                    "replacements": ["$3-$1-$2"]
                }
            },
            {
                "id": "m.delim",
                "domain": "typography",
                "title": "Balanced Parens",
                "description": "Check balanced parens and inner spaces.",
                "sourceRef": "Test",
                "matcher": {
                    "kind": "pairedDelimiter",
                    "pairs": [{ "open": "(", "close": ")" }],
                    "requireMatched": true,
                    "forbidSpaceAfterOpen": true,
                    "forbidSpaceBeforeClose": true
                }
            },
            {
                "id": "m.ws",
                "domain": "typography",
                "title": "Whitespace Hygiene",
                "description": "Flag tabs, double spaces, zero-width chars, trailing spaces.",
                "sourceRef": "Test",
                "matcher": {
                    "kind": "whitespace",
                    "forbidMultipleSpaces": true,
                    "forbidTrailingSpaces": true,
                    "forbidTabs": true,
                    "forbidChars": ["\u200B"]
                }
            },
            {
                "id": "m.metrics",
                "domain": "writing",
                "title": "Plain Language",
                "description": "Flag long sentences and ALL-CAPS runs.",
                "sourceRef": "Test",
                "matcher": { "kind": "paragraphMetrics", "maxSentenceWords": 4, "maxConsecutiveAllCapsWords": 3 }
            }
        ]
    }"#;

    let engine = ProofEngine::with_default_packs_and_rules();
    let report = engine
        .validate_compliance_pack_json(
            pack_json,
            Some(
                "hello github utilize ( text ) 12.5 % $ 99 12/31/2026 00/00/0000\tVERY LOUD NOW!  ",
            ),
            Some(&LanguageTag::parse("en-US")),
        )
        .expect("validate dry run");
    assert_eq!(report.pack.id, "test.all-matchers");
    assert!(
        engine
            .export_compliance_pack_json("test.all-matchers")
            .is_err()
    );

    let codes: Vec<&str> = report
        .sample_spans
        .iter()
        .map(|s| s.code.as_str())
        .collect();
    for expected in [
        "m.literal_multi",
        "m.punct_after",
        "m.num_empty_sep",
        "m.num_prefix",
        "m.cap_required",
        "m.regex_date",
        "m.delim",
        "m.ws",
        "m.metrics",
    ] {
        assert!(
            codes.contains(&expected),
            "missing `{expected}` in {codes:?}"
        );
    }
    assert!(
        report
            .sample_spans
            .iter()
            .any(|s| s.code == "m.regex_date" && s.suggestions == vec!["2026-12-31"])
    );
    assert!(
        !report
            .sample_spans
            .iter()
            .any(|s| s.code == "m.regex_date" && s.message.contains("00/00/0000"))
    );
    assert!(
        report
            .sample_spans
            .iter()
            .any(|s| s.code == "m.num_empty_sep" && s.suggestions == vec!["12.5%"])
    );
    assert!(
        report
            .sample_spans
            .iter()
            .any(|s| s.code == "m.num_prefix" && s.suggestions == vec!["$99"])
    );

    // Export bundled pack round-trip.
    let exported = engine
        .export_compliance_pack_json("compliance.en-US")
        .expect("export en-US");
    let reparsed = crate::compliance::compile::parse_and_compile_pack(&exported).expect("reparse");
    assert_eq!(reparsed.pack.id, "compliance.en-US");

    // Pack-ID slug security rejections.
    for bad_id in ["", "../escape", "CON", "NUL.json", "a/b", "bad..id"] {
        assert!(
            !crate::compliance::compile::is_valid_pack_id(bad_id),
            "expected invalid pack id `{bad_id}`"
        );
    }

    // Zero-width regex terminates safely and ReDoS-style pattern finishes linearly.
    let redos_pack = r#"{
        "schemaVersion": 2,
        "id": "test.redos",
        "language": "*",
        "mode": "additive",
        "version": "1.0.0",
        "rules": [
            {
                "id": "r.zero",
                "domain": "writing",
                "title": "Zero Width",
                "description": "Zero-width safe.",
                "sourceRef": "Test",
                "matcher": { "kind": "pattern", "regex": "a*" }
            },
            {
                "id": "r.redos",
                "domain": "writing",
                "title": "Linear Regex",
                "description": "Must stay linear.",
                "sourceRef": "Test",
                "matcher": { "kind": "pattern", "regex": "(a+)+$" }
            }
        ]
    }"#;
    let evil = format!("{}!", "a".repeat(2_000));
    let res = engine
        .validate_compliance_pack_json(redos_pack, Some(&evil), None)
        .expect("redos safe");
    assert!(res.sample_spans.len() <= crate::limits::MAX_COMPLIANCE_MATCHES_PER_RULE_PARAGRAPH);
}

#[test]
fn dir_loader_accepts_pack_id_filename_and_rejects_mismatched_stem() {
    let temp = TempDirGuard::new("id_filename");
    let pack = r#"{
        "schemaVersion": 2,
        "id": "team.style-en",
        "language": "*",
        "mode": "additive",
        "version": "1.0.0",
        "rules": [{
            "id": "team.r1",
            "domain": "writing",
            "title": "Prefer simple",
            "description": "Avoid utilize.",
            "sourceRef": "Team",
            "matcher": { "kind": "literal", "pattern": "utilize", "replacement": "use" }
        }]
    }"#;
    std::fs::write(temp.path().join("team.style-en.json"), pack).expect("write pack");
    let mut engine = ProofEngine::with_default_packs_and_rules();
    let loaded = engine
        .load_user_compliance_packs_from_dir(temp.path())
        .expect("load by id stem");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].id, "team.style-en");
    assert_eq!(loaded[0].language, "*");

    let bad_dir = TempDirGuard::new("bad_stem");
    std::fs::write(bad_dir.path().join("wrong-name.json"), pack).expect("write bad stem");
    assert!(
        engine
            .load_user_compliance_packs_from_dir(bad_dir.path())
            .is_err()
    );
}

#[test]
fn length_spec_and_term_limit_validation() {
    use crate::compliance::compile::parse_length_to_twips;
    use crate::compliance::schema::LengthSpec;

    assert_eq!(
        parse_length_to_twips(&LengthSpec::Text("1 in".to_owned())).unwrap(),
        1440
    );
    assert_eq!(
        parse_length_to_twips(&LengthSpec::Text("12 pt".to_owned())).unwrap(),
        240
    );
    assert!(
        (parse_length_to_twips(&LengthSpec::Text("4 cm".to_owned())).unwrap() - 2268).abs() <= 1
    );
    assert!(
        (parse_length_to_twips(&LengthSpec::Text("20 mm".to_owned())).unwrap() - 1134).abs() <= 1
    );
    assert!(parse_length_to_twips(&LengthSpec::Text("-1 cm".to_owned())).is_err());
    assert!(parse_length_to_twips(&LengthSpec::Text("10 px".to_owned())).is_err());

    let too_many_terms: Vec<String> = (0..2_005).map(|i| format!("term{i}")).collect();
    let json_val = serde_json::json!({
        "schemaVersion": 2,
        "id": "test.terms",
        "language": "*",
        "mode": "additive",
        "version": "1.0.0",
        "rules": [{
            "id": "r.terms",
            "domain": "orthography",
            "title": "Too many",
            "description": "Limit check.",
            "sourceRef": "Test",
            "matcher": { "kind": "terminology", "exactCasing": too_many_terms }
        }]
    });
    assert!(matches!(
        crate::compliance::compile::parse_and_compile_pack(&json_val.to_string()),
        Err(ProofError::ResourceLimitExceeded(_))
    ));
}

#[test]
fn live_run_format_checks_inline_style_and_invalidates_cache_on_format_change() {
    use crate::language::{RunFormatSnapshot, StyledProofRunInput};
    use rocx_contracts::ComplianceFixAction;

    let pack = r#"{
        "schemaVersion": 2,
        "id": "test.latin-italic",
        "language": "en-US",
        "mode": "additive",
        "version": "1.0.0",
        "rules": [{
            "id": "test.et_al_italic",
            "domain": "typography",
            "title": "Italicize et al.",
            "description": "Latin abbreviations must be italic.",
            "sourceRef": "Test",
            "matcher": {
                "kind": "runFormat",
                "pattern": "\\bet\\s+al\\.",
                "isRegex": true,
                "requireItalic": true
            }
        }]
    }"#;

    let mut engine = ProofEngine::with_default_packs_and_rules();
    engine
        .install_user_compliance_pack_json(pack)
        .expect("install pack");
    let pid = NodeId(42);

    let plain_fmt = RunFormatSnapshot {
        font_family: Some("Times New Roman"),
        font_size_pt: 12.0,
        italic: false,
        ..Default::default()
    };
    let italic_fmt = RunFormatSnapshot {
        italic: true,
        ..plain_fmt
    };

    let unformatted = [
        StyledProofRunInput {
            text: "Smith ",
            lang: Some("en-US"),
            no_proof: false,
            format: Some(plain_fmt),
        },
        StyledProofRunInput {
            text: "et al.",
            lang: Some("en-US"),
            no_proof: false,
            format: Some(plain_fmt),
        },
        StyledProofRunInput {
            text: " (2024).",
            lang: Some("en-US"),
            no_proof: false,
            format: Some(plain_fmt),
        },
    ];
    let spans = engine
        .check_paragraph_styled(pid, &unformatted)
        .expect("styled check");
    let hit = spans
        .iter()
        .find(|s| s.code == "test.et_al_italic")
        .expect("expected et al. italic violation");
    assert_eq!(
        hit.compliance.as_ref().and_then(|m| m.fix_action.as_ref()),
        Some(&ComplianceFixAction::SetRunFormat {
            font_family: None,
            font_size_half_pt: None,
            bold: None,
            italic: Some(true),
            underline: None,
            all_caps: None,
            small_caps: None,
            superscript: None,
            subscript: None,
            color_rgb: None,
        })
    );

    let formatted = [
        unformatted[0],
        StyledProofRunInput {
            format: Some(italic_fmt),
            ..unformatted[1]
        },
        unformatted[2],
    ];
    let clean = engine
        .check_paragraph_styled(pid, &formatted)
        .expect("recheck styled");
    assert!(
        !clean.iter().any(|s| s.code == "test.et_al_italic"),
        "expected cache invalidation and zero violations after italicizing"
    );
}

#[test]
fn document_matchers_cover_zone_typography_layout_structure_crossref_and_zone_scoping() {
    use crate::compliance::document::{
        DocumentComplianceSnapshot, ParagraphComplianceInput, ParagraphRunInput,
        SectionGeometryInput,
    };
    use crate::compliance::schema::{ComplianceStory, PageNumberLocation};
    use crate::language::OwnedRunFormat;
    use rocx_contracts::{ComplianceAlignment, ComplianceFixAction, ComplianceLineSpacing};
    use std::sync::Arc;

    let pack = r##"{
        "schemaVersion": 2,
        "id": "test.academic-all",
        "language": "pt-BR",
        "mode": "additive",
        "version": "1.0.0",
        "zones": {
            "abstract": {
                "kind": "sectionByHeading",
                "headingRegex": "^(?i)RESUMO$",
                "endParagraphRegex": "^(?i)Palavras-chave:"
            },
            "references": {
                "kind": "sectionByHeading",
                "headingRegex": "^(?i)REFERÊNCIAS$"
            }
        },
        "rules": [
            {
                "id": "brand.h1",
                "domain": "layout",
                "title": "Heading 1 typography",
                "description": "H1 must be Inter Bold 18 pt.",
                "sourceRef": "Brand §1",
                "matcher": {
                    "kind": "zoneTypography",
                    "zones": ["heading1"],
                    "allowedFontFamilies": ["Inter"],
                    "requiredStyle": "bold",
                    "fontSizePt": { "exact": 18.0 },
                    "allowedColorsHex": ["#1A1A1A"]
                }
            },
            {
                "id": "brand.body",
                "domain": "layout",
                "title": "Body typography",
                "description": "Body allows inline emphasis.",
                "sourceRef": "Brand §2",
                "scope": { "zones": ["body"], "excludeZones": ["heading", "references"] },
                "matcher": {
                    "kind": "zoneTypography",
                    "allowedFontFamilies": ["Inter"],
                    "requiredStyle": "regular",
                    "allowInlineEmphasis": true,
                    "fontSizePt": { "exact": 12.0 }
                }
            },
            {
                "id": "layout.para",
                "domain": "layout",
                "title": "Body paragraph format",
                "description": "Justify 1.5x, no outer quotes.",
                "sourceRef": "NBR 14724",
                "scope": { "zones": ["body"], "excludeZones": ["heading", "references", "abstract"] },
                "matcher": {
                    "kind": "paragraphFormat",
                    "allowedAlignments": ["justify"],
                    "lineSpacing": { "multiple": 1.5 },
                    "forbidOuterQuotes": true
                }
            },
            {
                "id": "layout.page",
                "domain": "layout",
                "title": "A4 margins",
                "description": "A4 with 3/3/2/2 cm and mirrored margins.",
                "sourceRef": "NBR 14724",
                "matcher": {
                    "kind": "pageSetup",
                    "paper": "A4",
                    "margins": { "top": "3 cm", "left": "3 cm", "bottom": "2 cm", "right": "2 cm", "mirrorMargins": true },
                    "pageNumbering": { "location": "header", "alignment": "right" }
                }
            },
            {
                "id": "struct.headings",
                "domain": "structure",
                "title": "Heading numbering",
                "description": "Progressive decimal without trailing dot.",
                "sourceRef": "NBR 6024",
                "matcher": {
                    "kind": "documentStructure",
                    "requiredZones": [{ "zone": "references", "required": true, "ordered": true }],
                    "headingNumbering": {
                        "progressiveDecimal": true,
                        "forbidTrailingDot": true,
                        "forbidSkippedLevels": true,
                        "unnumberedZones": ["references"]
                    }
                }
            },
            {
                "id": "metrics.abstract",
                "domain": "structure",
                "title": "Abstract length",
                "description": "Single paragraph, max 20 words, no citations.",
                "sourceRef": "NBR 6028",
                "matcher": {
                    "kind": "zoneMetrics",
                    "zone": "abstract",
                    "maxParagraphs": 1,
                    "maxWords": 20,
                    "forbidElements": ["citation"]
                }
            },
            {
                "id": "text.cite_case",
                "domain": "orthography",
                "title": "Author case in citation",
                "description": "Use Title Case outside references.",
                "sourceRef": "NBR 10520:2023",
                "scope": { "excludeZones": ["references"] },
                "matcher": {
                    "kind": "pattern",
                    "regex": "\\(([A-Z]{2,}),\\s*(\\d{4})\\)"
                }
            },
            {
                "id": "xref.cites",
                "domain": "structure",
                "title": "Citation cross-ref",
                "description": "Citations match references.",
                "sourceRef": "NBR 6023",
                "matcher": {
                    "kind": "crossReference",
                    "mode": "citationToBibliography",
                    "bibliographyZone": "references",
                    "citationRegex": "\\(([A-Za-z]+),\\s*\\d{4}\\)",
                    "entryKeyRegex": "^([A-Za-z]+),"
                }
            },
            {
                "id": "xref.acronym",
                "domain": "writing",
                "title": "Acronym first use",
                "description": "Define acronyms on first appearance.",
                "sourceRef": "Style",
                "matcher": {
                    "kind": "crossReference",
                    "mode": "acronymFirstUse",
                    "allowlist": ["NBR", "ABNT"]
                }
            },
            {
                "id": "xref.emphasis",
                "domain": "structure",
                "title": "Consistent ref emphasis",
                "description": "Use one emphasis style across references.",
                "sourceRef": "NBR 6023",
                "matcher": {
                    "kind": "crossReference",
                    "mode": "consistentEmphasisInZone",
                    "zone": "references"
                }
            },
            {
                "id": "layout.ref_gap",
                "domain": "layout",
                "title": "Reference spacing",
                "description": "Blank line between reference entries.",
                "sourceRef": "NBR 6023",
                "scope": { "zones": ["references"] },
                "matcher": {
                    "kind": "paragraphFormat",
                    "requireBlankLineBetweenEntries": true
                }
            }
        ]
    }"##;

    let mut engine = ProofEngine::with_default_packs_and_rules();
    engine
        .install_user_compliance_pack_json(pack)
        .expect("install");

    let mk_fmt = |family: &str, size: f32, bold: bool, italic: bool| OwnedRunFormat {
        font_family: Some(Arc::from(family)),
        font_size_pt: size,
        bold,
        italic,
        underline: false,
        all_caps: false,
        small_caps: false,
        superscript: false,
        subscript: false,
        color_rgb: Some([0x1A, 0x1A, 0x1A]),
    };
    let mk_para = |id: u64,
                   style_id: Option<&str>,
                   outline: Option<u8>,
                   align: ComplianceAlignment,
                   spacing: ComplianceLineSpacing,
                   runs: Vec<(&str, OwnedRunFormat)>| ParagraphComplianceInput {
        paragraph_id: NodeId(id),
        story: ComplianceStory::Body,
        section_index: 0,
        style_id: style_id.map(str::to_owned),
        style_name: None,
        outline_level: outline,
        alignment: align,
        indent_left_pt: 0.0,
        indent_right_pt: 0.0,
        indent_first_line_pt: 0.0,
        indent_hanging_pt: 0.0,
        line_spacing: spacing,
        space_before_pt: 0.0,
        space_after_pt: 0.0,
        laid_out_lines: 1,
        page_index: Some(0),
        runs: runs
            .into_iter()
            .map(|(t, f)| ParagraphRunInput {
                text: t.to_owned(),
                lang: Some("pt-BR".to_owned()),
                no_proof: false,
                format: Some(f),
            })
            .collect(),
        has_list_numbering: false,
        has_citation_field: false,
        citation_tags: Vec::new(),
        has_equation: false,
        has_image: false,
        is_in_table: false,
        is_table_header_row: false,
    };

    let body_fmt = mk_fmt("Inter", 12.0, false, false);
    let body_italic = mk_fmt("Inter", 12.0, false, true);
    let bad_h1 = mk_fmt("Arial", 14.0, false, false);
    let good_h1 = mk_fmt("Inter", 18.0, true, false);

    let mut abstract_p = mk_para(
        2,
        Some("Normal"),
        None,
        ComplianceAlignment::Justify,
        ComplianceLineSpacing::Multiple { hundredths: 150 },
        vec![("Short summary text with citation.", body_fmt.clone())],
    );
    abstract_p.has_citation_field = true;

    let snapshot = DocumentComplianceSnapshot {
        sections: vec![SectionGeometryInput {
            section_index: 0,
            anchor_paragraph_id: Some(NodeId(1)),
            paper_width_pt: 612.0,
            paper_height_pt: 792.0,
            margin_top_pt: 72.0,
            margin_bottom_pt: 72.0,
            margin_left_pt: 72.0,
            margin_right_pt: 72.0,
            mirror_margins: false,
            has_page_number_field: true,
            page_number_location: Some(PageNumberLocation::Footer),
            page_number_alignment: Some(ComplianceAlignment::Center),
            ..SectionGeometryInput::default()
        }],
        paragraphs: vec![
            mk_para(
                1,
                Some("Heading1"),
                Some(1),
                ComplianceAlignment::Left,
                ComplianceLineSpacing::Multiple { hundredths: 150 },
                vec![("RESUMO", good_h1.clone())],
            ),
            abstract_p,
            mk_para(
                3,
                Some("Heading1"),
                Some(1),
                ComplianceAlignment::Left,
                ComplianceLineSpacing::Multiple { hundredths: 150 },
                vec![("  1. INTRODUÇÃO", bad_h1)],
            ),
            // Body paragraph with short inline italic (< 50%), URL, outer quotes, and (SILVA, 2023)
            mk_para(
                4,
                Some("Normal"),
                None,
                ComplianceAlignment::Left,
                ComplianceLineSpacing::Multiple { hundredths: 100 },
                vec![
                    ("\"See https://example.com and ", body_fmt.clone()),
                    ("et al.", body_italic.clone()),
                    (" plus (SILVA, 2023) and NATO.\"", body_fmt.clone()),
                ],
            ),
            mk_para(
                5,
                Some("Heading1"),
                Some(1),
                ComplianceAlignment::Left,
                ComplianceLineSpacing::Multiple { hundredths: 150 },
                vec![("REFERÊNCIAS", good_h1)],
            ),
            // First entry after heading must NOT trigger requireBlankLineBetweenEntries.
            mk_para(
                6,
                Some("Normal"),
                None,
                ComplianceAlignment::Left,
                ComplianceLineSpacing::Multiple { hundredths: 100 },
                vec![
                    ("SILVA, João. ", body_fmt.clone()),
                    ("Title One.", mk_fmt("Inter", 12.0, true, false)),
                ],
            ),
            // Second consecutive entry triggers gap + inconsistent emphasis (italic vs bold).
            mk_para(
                7,
                Some("Normal"),
                None,
                ComplianceAlignment::Left,
                ComplianceLineSpacing::Multiple { hundredths: 100 },
                vec![
                    ("SOUZA, Maria. ", body_fmt.clone()),
                    ("Title Two.", body_italic),
                    (" (OTHER, 2020)", body_fmt),
                ],
            ),
        ],
        document_language: Some("pt-BR".to_owned()),
        ..DocumentComplianceSnapshot::default()
    };

    let spans = engine.check_document_compliance(&snapshot);
    let has_code = |code: &str| spans.iter().any(|s| s.code == code);

    assert!(has_code("brand.h1"), "expected H1 zoneTypography violation");
    assert!(
        !has_code("brand.body"),
        "short inline italic run (< 50%) should be allowed when allowInlineEmphasis is true"
    );
    let para_span = spans
        .iter()
        .find(|s| s.code == "layout.para")
        .expect("expected paragraphFormat violation even when URL is present");
    assert!(matches!(
        para_span
            .compliance
            .as_ref()
            .and_then(|m| m.fix_action.as_ref()),
        Some(ComplianceFixAction::Composite { .. })
    ));
    let page_span = spans
        .iter()
        .find(|s| {
            s.code == "layout.page"
                && s.compliance
                    .as_ref()
                    .and_then(|m| m.fix_action.as_ref())
                    .is_some()
        })
        .expect("expected pageSetup fixAction");
    assert!(matches!(
        page_span
            .compliance
            .as_ref()
            .and_then(|m| m.fix_action.as_ref()),
        Some(ComplianceFixAction::SetSectionPageSetup {
            mirror_margins: Some(true),
            ..
        })
    ));
    let dot_span = spans
        .iter()
        .find(|s| s.code == "struct.headings" && s.message.contains("trailing dot"))
        .expect("expected trailing dot on heading 3");
    assert_eq!((dot_span.utf16_start, dot_span.utf16_end), (3, 4));
    assert!(
        has_code("metrics.abstract"),
        "expected forbidden citation in abstract"
    );
    assert!(
        spans
            .iter()
            .any(|s| s.code == "text.cite_case" && s.paragraph_id == NodeId(4)),
        "expected (SILVA, 2023) flagged in body"
    );
    assert!(
        !spans
            .iter()
            .any(|s| s.code == "text.cite_case" && s.paragraph_id == NodeId(7)),
        "expected excludeZones references to suppress cite_case inside REFERÊNCIAS"
    );
    assert!(has_code("xref.cites"), "expected uncited SOUZA reference");
    assert!(has_code("xref.acronym"), "expected undefined NATO acronym");
    assert!(
        has_code("xref.emphasis"),
        "expected inconsistent emphasis in references"
    );
    assert!(
        !spans
            .iter()
            .any(|s| s.code == "layout.ref_gap" && s.paragraph_id == NodeId(6)),
        "first entry after heading must not trigger blank-line rule"
    );
    assert!(
        spans
            .iter()
            .any(|s| s.code == "layout.ref_gap" && s.paragraph_id == NodeId(7)),
        "second consecutive reference entry should trigger blank-line rule"
    );
}

#[test]
fn bundled_academic_packs_and_examples_compile_opt_in_and_extend_cleanly() {
    use crate::compliance::compile::parse_and_compile_pack;
    use crate::compliance::document::{
        DocumentComplianceSnapshot, ParagraphComplianceInput, ParagraphRunInput,
        SectionGeometryInput,
    };
    use crate::compliance::schema::ComplianceStory;
    use crate::language::OwnedRunFormat;
    use rocx_contracts::{ComplianceAlignment, ComplianceLineSpacing};
    use std::collections::BTreeSet;
    use std::sync::Arc;

    let reg = ComplianceRegistry::with_bundled_packs();
    let default_cfg = ComplianceConfig::default();
    for id in crate::compliance::BUNDLED_ACADEMIC_PACK_IDS {
        let info = reg
            .list_packs_with_config(&default_cfg)
            .into_iter()
            .find(|p| p.id == id)
            .unwrap_or_else(|| panic!("missing bundled academic pack {id}"));
        assert!(!info.enabled_by_default, "{id} must be opt-in");
        assert!(!info.enabled, "{id} must be inactive by default");
    }

    // Validate both starter example JSON packs under docs/examples/.
    for path in [
        "../../docs/examples/company-brand-style.json",
        "../../docs/examples/abnt-university-override.json",
    ] {
        let raw = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {path}: {e}"));
        parse_and_compile_pack(&raw).unwrap_or_else(|e| panic!("compile {path}: {e}"));
    }

    // Build a synthetic Brazilian academic document with a 120-word abstract.
    let abstract_text = "word ".repeat(120);
    let body_fmt = OwnedRunFormat {
        font_family: Some(Arc::from("Arial")),
        font_size_pt: 12.0,
        bold: false,
        italic: false,
        underline: false,
        all_caps: false,
        small_caps: false,
        superscript: false,
        subscript: false,
        color_rgb: None,
    };
    let mk_p = |id: u64, outline: Option<u8>, text: String| ParagraphComplianceInput {
        paragraph_id: NodeId(id),
        story: ComplianceStory::Body,
        section_index: 0,
        style_id: outline.map(|l| format!("Heading{l}")),
        style_name: None,
        outline_level: outline,
        alignment: ComplianceAlignment::Justify,
        indent_left_pt: 0.0,
        indent_right_pt: 0.0,
        indent_first_line_pt: 0.0,
        indent_hanging_pt: 0.0,
        line_spacing: ComplianceLineSpacing::Multiple { hundredths: 150 },
        space_before_pt: 0.0,
        space_after_pt: 0.0,
        laid_out_lines: 1,
        page_index: Some(0),
        runs: vec![ParagraphRunInput {
            text,
            lang: Some("pt-BR".to_owned()),
            no_proof: false,
            format: Some(body_fmt.clone()),
        }],
        has_list_numbering: false,
        has_citation_field: false,
        citation_tags: Vec::new(),
        has_equation: false,
        has_image: false,
        is_in_table: false,
        is_table_header_row: false,
    };
    let snapshot = DocumentComplianceSnapshot {
        sections: vec![SectionGeometryInput {
            section_index: 0,
            anchor_paragraph_id: Some(NodeId(1)),
            paper_width_pt: 595.28,
            paper_height_pt: 841.89,
            margin_top_pt: 85.04,
            margin_left_pt: 85.04,
            margin_bottom_pt: 56.69,
            margin_right_pt: 56.69,
            has_page_number_field: true,
            page_number_location: Some(crate::compliance::schema::PageNumberLocation::Header),
            page_number_alignment: Some(ComplianceAlignment::Right),
            ..SectionGeometryInput::default()
        }],
        paragraphs: vec![
            mk_p(1, Some(1), "RESUMO".to_owned()),
            mk_p(2, None, abstract_text),
            mk_p(3, None, "Palavras-chave: teste; norma.".to_owned()),
            mk_p(4, Some(1), "REFERÊNCIAS".to_owned()),
            mk_p(
                5,
                None,
                "SILVA, João. Teste. 2023. Acesso em: 10 maio. 2023.".to_owned(),
            ),
        ],
        document_language: Some("pt-BR".to_owned()),
        ..DocumentComplianceSnapshot::default()
    };

    // With default config, academic packs emit ZERO spans.
    let disabled_spans = reg.check_document_compliance(&snapshot, &default_cfg, &BTreeSet::new());
    assert!(
        !disabled_spans.iter().any(|s| s.code.starts_with("abnt.")),
        "opt-in academic packs must emit 0 spans when disabled"
    );

    // Enable abnt.academic-2023: 120-word abstract violates 150..=500.
    let mut abnt_cfg = ComplianceConfig::default();
    abnt_cfg
        .enabled_packs
        .insert("abnt.academic-2023".to_owned());
    let abnt_spans = reg.check_document_compliance(&snapshot, &abnt_cfg, &BTreeSet::new());
    assert!(
        abnt_spans
            .iter()
            .any(|s| s.code == "abnt.academic-2023.structure.abstract_metrics")
    );

    // Also enable abnt.article-2023 (extends abnt.academic-2023): 120-word abstract satisfies 100..=250!
    abnt_cfg
        .enabled_packs
        .insert("abnt.article-2023".to_owned());
    let article_spans = reg.check_document_compliance(&snapshot, &abnt_cfg, &BTreeSet::new());
    assert!(
        !article_spans
            .iter()
            .any(|s| s.code == "abnt.academic-2023.structure.abstract_metrics"),
        "extend pack abnt.article-2023 must override base abstract_metrics to 100..=250 words"
    );
}

#[test]
fn text_matchers_cover_delimiters_paragraph_limits_chars_and_all_caps() {
    let raw = r#"{
        "schemaVersion": 2,
        "id": "test.text-edges",
        "language": "en-US",
        "mode": "additive",
        "version": "1.0.0",
        "rules": [
            {
                "id": "test.delim",
                "domain": "typography",
                "title": "Paired parens",
                "description": "Match parens.",
                "sourceRef": "S",
                "matcher": {
                    "kind": "pairedDelimiter",
                    "pairs": [{ "open": "(", "close": ")" }],
                    "requireMatched": true,
                    "forbidSpaceAfterOpen": true,
                    "forbidSpaceBeforeClose": true
                }
            },
            {
                "id": "test.ws",
                "domain": "typography",
                "title": "Char policy",
                "description": "Clean chars.",
                "sourceRef": "S",
                "matcher": {
                    "kind": "whitespace",
                    "forbidTabs": true,
                    "forbidChars": ["\u00a0"],
                    "replaceChars": [{ "from": "\u00b4", "to": "'", "message": "Use apostrophe" }]
                }
            },
            {
                "id": "test.metrics",
                "domain": "writing",
                "title": "Paragraph metrics",
                "description": "Keep concise.",
                "sourceRef": "S",
                "matcher": {
                    "kind": "paragraphMetrics",
                    "maxSentenceWords": 4,
                    "maxParagraphWords": 5,
                    "maxParagraphSentences": 2,
                    "maxConsecutiveAllCapsWords": 2
                }
            }
        ]
    }"#;

    let mut reg = ComplianceRegistry::empty();
    reg.install_user_pack_json(raw).expect("install");
    let tag = LanguageTag::parse("en-US");

    let bad_text = ") bad ( open\t\u{00a0}\u{00b4} ONE TWO THREE. Next. Third.";
    let report = reg
        .validate_pack_json(raw, Some(bad_text), Some(&tag))
        .expect("validate with sample");
    let spans = report.sample_spans;
    assert!(
        spans
            .iter()
            .any(|s| s.message.contains("Unmatched closing"))
    );
    assert!(spans.iter().any(|s| s.message.contains("Unclosed")));
    assert!(
        spans
            .iter()
            .any(|s| s.message.contains("Avoid tab character"))
    );
    assert!(spans.iter().any(|s| s.message.contains("U+00A0")));
    assert!(spans.iter().any(|s| s.message.contains("Use apostrophe")));
    assert!(spans.iter().any(|s| s.message.contains("Paragraph has")));
    assert!(spans.iter().any(|s| s.message.contains("sentences")));
    assert!(spans.iter().any(|s| s.message.contains("ALL-CAPS")));
}

#[test]
fn document_matchers_cover_zone_page_suppression_format_min_paragraphs_and_heading_depth() {
    use crate::compliance::document::{
        DocumentComplianceSnapshot, ParagraphComplianceInput, ParagraphRunInput,
        SectionGeometryInput,
    };
    use crate::compliance::schema::{PageNumberFormat, PageNumberLocation};
    use rocx_contracts::ComplianceAlignment;
    use std::collections::BTreeSet;

    let raw = r#"{
        "schemaVersion": 2,
        "id": "test.doc-edges",
        "language": "*",
        "mode": "additive",
        "version": "1.0.0",
        "zones": {
            "cover": {
                "kind": "sectionByHeading",
                "headingRegex": "^COVER$"
            },
            "body_start": {
                "kind": "sectionByHeading",
                "headingRegex": "^1 INTRO$"
            }
        },
        "rules": [
            {
                "id": "test.page",
                "domain": "layout",
                "title": "Page rules",
                "description": "Page setup.",
                "sourceRef": "S",
                "matcher": {
                    "kind": "pageSetup",
                    "paper": { "width": "21cm", "height": "29.7cm", "tolerance": "1mm" },
                    "margins": { "top": "3cm", "mirrorMargins": true },
                    "pageNumbering": {
                        "suppressedBeforeZone": "body_start",
                        "requiredFromZone": "body_start",
                        "location": "header",
                        "alignment": "right",
                        "format": "decimal"
                    }
                }
            },
            {
                "id": "test.zone_min",
                "domain": "structure",
                "title": "Zone min",
                "description": "Need paragraphs.",
                "sourceRef": "S",
                "scope": { "zones": ["cover"] },
                "matcher": { "kind": "zoneMetrics", "zone": "cover", "minParagraphs": 5 }
            },
            {
                "id": "test.headings",
                "domain": "structure",
                "title": "Heading rules",
                "description": "Heading depth.",
                "sourceRef": "S",
                "matcher": {
                    "kind": "documentStructure",
                    "headingNumbering": {
                        "progressiveDecimal": true,
                        "forbidSkippedLevels": true,
                        "maxDepth": 2
                    }
                }
            }
        ]
    }"#;

    let mut reg = ComplianceRegistry::empty();
    reg.install_user_pack_json(raw).expect("install");
    let mut cfg = ComplianceConfig::default();
    cfg.enabled_packs.insert("test.doc-edges".to_owned());

    let mk = |id: u64, page: usize, outline: Option<u8>, txt: &str| ParagraphComplianceInput {
        paragraph_id: NodeId(id),
        story: crate::compliance::schema::ComplianceStory::Body,
        section_index: 0,
        style_id: None,
        style_name: None,
        outline_level: outline,
        alignment: ComplianceAlignment::Left,
        indent_left_pt: 0.0,
        indent_right_pt: 0.0,
        indent_first_line_pt: 0.0,
        indent_hanging_pt: 0.0,
        line_spacing: rocx_contracts::ComplianceLineSpacing::Multiple { hundredths: 100 },
        space_before_pt: 0.0,
        space_after_pt: 0.0,
        laid_out_lines: 1,
        page_index: Some(page),
        runs: vec![ParagraphRunInput {
            text: txt.to_owned(),
            lang: Some("en-US".to_owned()),
            no_proof: false,
            format: None,
        }],
        has_list_numbering: false,
        has_citation_field: false,
        citation_tags: Vec::new(),
        has_equation: false,
        has_image: false,
        is_in_table: false,
        is_table_header_row: false,
    };

    let snapshot = DocumentComplianceSnapshot {
        sections: vec![
            SectionGeometryInput {
                section_index: 0,
                anchor_paragraph_id: Some(NodeId(1)),
                first_page_index: 0,
                page_count: 1,
                paper_width_pt: 500.0,
                paper_height_pt: 700.0,
                margin_top_pt: 40.0,
                mirror_margins: false,
                has_page_number_field: true,
                page_number_location: Some(PageNumberLocation::Footer),
                page_number_alignment: Some(ComplianceAlignment::Left),
                page_number_format: Some(PageNumberFormat::LowerRoman),
                ..SectionGeometryInput::default()
            },
            SectionGeometryInput {
                section_index: 1,
                anchor_paragraph_id: Some(NodeId(2)),
                first_page_index: 1,
                page_count: 1,
                paper_width_pt: 595.28,
                paper_height_pt: 841.89,
                margin_top_pt: 85.04,
                mirror_margins: true,
                has_page_number_field: false,
                ..SectionGeometryInput::default()
            },
        ],
        paragraphs: vec![
            mk(1, 0, Some(1), "COVER"),
            mk(10, 0, None, "Subtitle"),
            mk(2, 1, Some(1), "1 INTRO"),
            mk(3, 1, Some(4), "Deep heading"),
        ],
        document_language: Some("en-US".to_owned()),
        ..DocumentComplianceSnapshot::default()
    };

    let spans = reg.check_document_compliance(&snapshot, &cfg, &BTreeSet::new());
    assert!(spans.iter().any(|s| s.message.contains("suppressed")));
    assert!(
        spans
            .iter()
            .any(|s| s.message.contains("missing page number"))
    );
    assert!(spans.iter().any(|s| s.message.contains("format")));
    assert!(
        spans
            .iter()
            .any(|s| s.message.contains("exceeds maximum depth"))
    );
    assert!(spans.iter().any(|s| s.code == "test.zone_min"));
}

#[test]
fn compile_rejects_invalid_pack_ids_colors_lengths_and_empty_matchers() {
    use crate::compliance::compile::parse_and_compile_pack;

    let wrap = |id: &str, matcher: &str| {
        format!(
            r#"{{
                "schemaVersion": 2,
                "id": "{id}",
                "language": "en-US",
                "mode": "additive",
                "version": "1.0.0",
                "rules": [{{
                    "id": "r1",
                    "domain": "writing",
                    "title": "T",
                    "description": "D",
                    "sourceRef": "S",
                    "matcher": {matcher}
                }}]
            }}"#
        )
    };

    let valid_lit = r#"{"kind":"literal","pattern":"foo"}"#;
    for bad_id in ["", "../bad", "CON"] {
        assert!(
            parse_and_compile_pack(&wrap(bad_id, valid_lit)).is_err(),
            "id={bad_id}"
        );
    }
    let bad_cases = [
        r#"{"kind":"whitespace"}"#,
        r#"{"kind":"paragraphMetrics"}"#,
        r#"{"kind":"zoneTypography"}"#,
        r##"{"kind":"zoneTypography","allowedColorsHex":["#12345"]}"##,
        r#"{"kind":"runFormat","pattern":"","requireBold":true}"#,
        r#"{"kind":"runFormat","pattern":"x"}"#,
        r#"{"kind":"paragraphFormat"}"#,
        r#"{"kind":"paragraphFormat","indentLeft":"12xx"}"#,
        r#"{"kind":"regex","pattern":"[unclosed"}"#,
    ];
    for matcher in bad_cases {
        assert!(
            parse_and_compile_pack(&wrap("valid.id", matcher)).is_err(),
            "matcher={matcher}"
        );
    }
}

#[test]
fn registry_loads_managed_packs_from_dir_and_exports_json() {
    let dir = TempDirGuard::new("managed_dir");
    let managed_json = r#"{
        "schemaVersion": 2,
        "id": "corp.managed-policy",
        "language": "en-US",
        "mode": "additive",
        "version": "1.0.0",
        "rules": [{
            "id": "corp.r1",
            "domain": "writing",
            "title": "Corp term",
            "description": "Desc",
            "sourceRef": "Corp",
            "matcher": { "kind": "literal", "pattern": "synergy", "replacement": "teamwork" }
        }]
    }"#;
    std::fs::write(dir.path().join("corp.managed-policy.json"), managed_json).expect("write json");
    std::fs::write(dir.path().join("notes.txt"), "ignored").expect("write txt");

    let mut reg = ComplianceRegistry::with_bundled_packs();
    reg.set_managed_locked(true);
    let loaded = reg
        .load_managed_packs_from_dir(dir.path())
        .expect("load managed dir");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].id, "corp.managed-policy");
    assert_eq!(loaded[0].source, DictionaryPackSource::Managed);
    assert!(loaded[0].locked);

    assert!(
        reg.export_pack_json("abnt.academic-2023")
            .unwrap()
            .contains("abnt.academic-2023")
    );
    assert!(
        reg.export_pack_json("corp.managed-policy")
            .unwrap()
            .contains("corp.managed-policy")
    );
    assert!(reg.export_pack_json("does.not.exist").is_err());

    let bad_dir = TempDirGuard::new("managed_bad");
    std::fs::write(bad_dir.path().join("broken.json"), "{ invalid").expect("write broken");
    assert!(reg.load_managed_packs_from_dir(bad_dir.path()).is_err());
}
