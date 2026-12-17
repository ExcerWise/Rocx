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
    assert_eq!(reg.len(), BUNDLED_COMPLIANCE_LOCALES.len());
    let packs = reg.list_packs();
    assert_eq!(packs.len(), 18);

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
