//! Declarative writing, orthography, and typography compliance rule packages and evaluator.

pub mod evaluator;
pub mod schema;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use rocx_contracts::{
    ComplianceConfig, ComplianceDomain, CompliancePackInfo, ComplianceRuleSummary,
    DictionaryPackSource, NodeId,
};

use crate::ProofError;
use crate::compliance::evaluator::{
    ComplianceEvalContext, collect_compliance_exclusions, evaluate_pack_on_paragraph,
};
use crate::compliance::schema::{ComplianceRulePack, parse_and_validate_pack};
use crate::language::LanguageTag;
use crate::limits::{MAX_COMPLIANCE_PACK_BYTES, MAX_INSTALLED_COMPLIANCE_PACKS};
use crate::packs::{
    parse_strict_bcp47_tag, read_bounded_utf8_file_labeled, read_sorted_dir_entries,
    validate_dictionary_dir,
};
use crate::rules::{FlattenedParagraph, ProofSpan};

/// Canonical BCP-47 language tags for all 18 bundled compliance rule packages.
pub const BUNDLED_COMPLIANCE_LOCALES: [&str; 18] = [
    "en-US", "en-GB", "de-DE", "fr-FR", "es-ES", "it-IT", "pt-BR", "nl-NL", "pl-PL", "ru-RU",
    "tr-TR", "id-ID", "ar", "he", "hi", "ja", "ko", "zh-CN",
];

const BUNDLED_EN_US_JSON: &str = include_str!("../../assets/compliance/en_US.json");
const BUNDLED_EN_GB_JSON: &str = include_str!("../../assets/compliance/en_GB.json");
const BUNDLED_DE_DE_JSON: &str = include_str!("../../assets/compliance/de_DE.json");
const BUNDLED_FR_FR_JSON: &str = include_str!("../../assets/compliance/fr_FR.json");
const BUNDLED_ES_ES_JSON: &str = include_str!("../../assets/compliance/es_ES.json");
const BUNDLED_IT_IT_JSON: &str = include_str!("../../assets/compliance/it_IT.json");
const BUNDLED_PT_BR_JSON: &str = include_str!("../../assets/compliance/pt_BR.json");
const BUNDLED_NL_NL_JSON: &str = include_str!("../../assets/compliance/nl_NL.json");
const BUNDLED_PL_PL_JSON: &str = include_str!("../../assets/compliance/pl_PL.json");
const BUNDLED_RU_RU_JSON: &str = include_str!("../../assets/compliance/ru_RU.json");
const BUNDLED_TR_TR_JSON: &str = include_str!("../../assets/compliance/tr_TR.json");
const BUNDLED_ID_ID_JSON: &str = include_str!("../../assets/compliance/id_ID.json");
const BUNDLED_AR_JSON: &str = include_str!("../../assets/compliance/ar.json");
const BUNDLED_HE_JSON: &str = include_str!("../../assets/compliance/he.json");
const BUNDLED_HI_JSON: &str = include_str!("../../assets/compliance/hi.json");
const BUNDLED_JA_JSON: &str = include_str!("../../assets/compliance/ja.json");
const BUNDLED_KO_JSON: &str = include_str!("../../assets/compliance/ko.json");
const BUNDLED_ZH_CN_JSON: &str = include_str!("../../assets/compliance/zh_CN.json");

static BUNDLED_PACKS_CACHE: OnceLock<BTreeMap<String, Arc<ComplianceRulePack>>> = OnceLock::new();

fn init_bundled_packs() -> BTreeMap<String, Arc<ComplianceRulePack>> {
    let raw_entries = [
        ("en-US", BUNDLED_EN_US_JSON),
        ("en-GB", BUNDLED_EN_GB_JSON),
        ("de-DE", BUNDLED_DE_DE_JSON),
        ("fr-FR", BUNDLED_FR_FR_JSON),
        ("es-ES", BUNDLED_ES_ES_JSON),
        ("it-IT", BUNDLED_IT_IT_JSON),
        ("pt-BR", BUNDLED_PT_BR_JSON),
        ("nl-NL", BUNDLED_NL_NL_JSON),
        ("pl-PL", BUNDLED_PL_PL_JSON),
        ("ru-RU", BUNDLED_RU_RU_JSON),
        ("tr-TR", BUNDLED_TR_TR_JSON),
        ("id-ID", BUNDLED_ID_ID_JSON),
        ("ar", BUNDLED_AR_JSON),
        ("he", BUNDLED_HE_JSON),
        ("hi", BUNDLED_HI_JSON),
        ("ja", BUNDLED_JA_JSON),
        ("ko", BUNDLED_KO_JSON),
        ("zh-CN", BUNDLED_ZH_CN_JSON),
    ];
    let mut map = BTreeMap::new();
    for (expected_lang, raw) in raw_entries {
        if let Ok((tag, pack)) = parse_and_validate_pack(raw)
            && tag.as_str() == expected_lang
        {
            map.insert(tag.as_str().to_owned(), Arc::new(pack));
        }
    }
    map
}

/// Registry managing bundled offline and user-installed compliance rule packages.
#[derive(Debug, Clone, Default)]
pub struct ComplianceRegistry {
    bundled: BTreeMap<String, Arc<ComplianceRulePack>>,
    user: BTreeMap<String, Arc<ComplianceRulePack>>,
}

impl ComplianceRegistry {
    /// Creates an empty compliance registry with no loaded rule packages.
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// Creates a registry preloaded with all 18 cached bundled rule packages.
    #[must_use]
    pub fn with_bundled_packs() -> Self {
        let bundled = BUNDLED_PACKS_CACHE.get_or_init(init_bundled_packs).clone();
        Self {
            bundled,
            user: BTreeMap::new(),
        }
    }

    /// Returns the number of distinct active language packages.
    #[must_use]
    pub fn len(&self) -> usize {
        self.all_language_keys().len()
    }

    /// Returns `true` when no rule packages are installed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bundled.is_empty() && self.user.is_empty()
    }

    /// Resolves the best matching compliance package for `tag` (user overrides bundled).
    #[must_use]
    pub fn resolve(&self, tag: &LanguageTag) -> Option<&Arc<ComplianceRulePack>> {
        if let Some(exact) = self.get(tag.as_str()) {
            return Some(exact);
        }
        let primary = tag.language();
        if let Some(base) = self.get(primary) {
            return Some(base);
        }
        if primary == "en"
            && let Some(en_us) = self.get("en-US")
        {
            return Some(en_us);
        }
        let prefix = format!("{primary}-");
        self.user
            .iter()
            .chain(self.bundled.iter())
            .find(|(key, _)| key.starts_with(&prefix))
            .map(|(_, pack)| pack)
    }

    /// Returns the active package for an exact canonical `language` key.
    #[must_use]
    pub fn get(&self, language: &str) -> Option<&Arc<ComplianceRulePack>> {
        self.user
            .get(language)
            .or_else(|| self.bundled.get(language))
    }

    /// Installs or replaces a user compliance package from JSON text.
    pub fn install_user_pack_json(
        &mut self,
        raw_json: &str,
    ) -> Result<CompliancePackInfo, ProofError> {
        let (tag, pack) = parse_and_validate_pack(raw_json)?;
        let key = tag.as_str().to_owned();
        let is_new_slot = !self.bundled.contains_key(&key) && !self.user.contains_key(&key);
        if is_new_slot && self.len() >= MAX_INSTALLED_COMPLIANCE_PACKS {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "installed compliance packs exceed MAX_INSTALLED_COMPLIANCE_PACKS ({MAX_INSTALLED_COMPLIANCE_PACKS})"
            )));
        }
        let arc_pack = Arc::new(pack);
        let info = pack_to_info(&arc_pack, DictionaryPackSource::User);
        self.user.insert(key, arc_pack);
        Ok(info)
    }

    /// Removes a user-installed compliance override for `language`.
    pub fn remove_user_pack(&mut self, language: &LanguageTag) -> Result<bool, ProofError> {
        let key = language.as_str();
        if self.user.remove(key).is_some() {
            return Ok(true);
        }
        if self.bundled.contains_key(key) {
            return Err(ProofError::InvalidCompliancePack(format!(
                "cannot remove bundled compliance pack `{key}`"
            )));
        }
        Ok(false)
    }

    /// Atomically loads `*.json` user compliance packs from `dir` without following symlinks.
    pub fn load_user_packs_from_dir(
        &mut self,
        dir: &Path,
    ) -> Result<Vec<CompliancePackInfo>, ProofError> {
        if !validate_dictionary_dir(dir)? {
            return Ok(Vec::new());
        }
        let entries = read_sorted_dir_entries(dir)?;
        let mut staged = Vec::new();
        let mut projected = self.all_language_keys();

        for (file_name, path) in entries {
            let meta = std::fs::symlink_metadata(&path).map_err(|err| {
                ProofError::InvalidCompliancePack(format!(
                    "failed to stat `{}`: {err}",
                    path.display()
                ))
            })?;
            if meta.file_type().is_symlink() {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "symlinked compliance entry `{}` is forbidden",
                    path.display()
                )));
            }
            if meta.is_dir() || !file_name.ends_with(".json") {
                continue;
            }
            let stem = file_name.trim_end_matches(".json");
            let file_tag = parse_strict_bcp47_tag(stem).map_err(|err| {
                ProofError::InvalidCompliancePack(format!(
                    "invalid compliance filename `{file_name}`: {err}"
                ))
            })?;
            let raw = read_bounded_utf8_file_labeled(
                &path,
                MAX_COMPLIANCE_PACK_BYTES,
                "MAX_COMPLIANCE_PACK_BYTES",
            )?;
            let (pack_tag, pack) = parse_and_validate_pack(&raw)?;
            if pack_tag != file_tag {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "compliance file `{file_name}` language `{}` mismatches filename",
                    pack_tag.as_str()
                )));
            }
            projected.insert(pack_tag.as_str().to_owned());
            staged.push((pack_tag.as_str().to_owned(), Arc::new(pack)));
        }

        if projected.len() > MAX_INSTALLED_COMPLIANCE_PACKS {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "installed compliance packs exceed MAX_INSTALLED_COMPLIANCE_PACKS ({MAX_INSTALLED_COMPLIANCE_PACKS})"
            )));
        }

        let mut loaded = Vec::with_capacity(staged.len());
        for (key, pack) in staged {
            loaded.push(pack_to_info(&pack, DictionaryPackSource::User));
            self.user.insert(key, pack);
        }
        Ok(loaded)
    }

    /// Lists all active compliance packages sorted by BCP-47 language tag.
    #[must_use]
    pub fn list_packs(&self) -> Vec<CompliancePackInfo> {
        self.all_language_keys()
            .into_iter()
            .filter_map(|lang| {
                let (source, pack) = if let Some(user_pack) = self.user.get(&lang) {
                    (DictionaryPackSource::User, user_pack)
                } else {
                    (DictionaryPackSource::Bundled, self.bundled.get(&lang)?)
                };
                Some(pack_to_info(pack, source))
            })
            .collect()
    }

    /// Lists individual compliance rules (optionally filtered to `language`) with active state.
    #[must_use]
    pub fn list_rules(
        &self,
        config: &ComplianceConfig,
        language: Option<&LanguageTag>,
    ) -> Vec<ComplianceRuleSummary> {
        let mut out = Vec::new();
        for lang_key in self.all_language_keys() {
            if let Some(filter_tag) = language {
                let resolved_key = self.resolve(filter_tag).map(|p| p.language.as_str());
                if resolved_key != Some(lang_key.as_str()) {
                    continue;
                }
            }
            let Some(pack) = self.get(&lang_key) else {
                continue;
            };
            for rule in &pack.rules {
                let enabled = config.is_domain_enabled(rule.domain)
                    && rule.enabled_by_default
                    && !config.disabled_rules.contains(&rule.id);
                out.push(ComplianceRuleSummary {
                    id: rule.id.clone(),
                    domain: rule.domain,
                    language: pack.language.clone(),
                    title: rule.title.clone(),
                    description: rule.description.clone(),
                    source_ref: rule.source_ref.clone(),
                    enabled,
                    auto_fix_safe: rule.auto_fix_safe,
                });
            }
        }
        out
    }

    /// Evaluates active compliance packs across all runs in `flattened`.
    pub(crate) fn check_flattened_paragraph(
        &self,
        paragraph_id: NodeId,
        flattened: &FlattenedParagraph,
        config: &ComplianceConfig,
        ignored_occurrences: &BTreeSet<(NodeId, String, u64)>,
        out: &mut Vec<ProofSpan>,
    ) {
        if !config.enabled || self.is_empty() || flattened.text.is_empty() {
            return;
        }
        let excluded = collect_compliance_exclusions(flattened);
        let mut resolved_langs = BTreeSet::new();
        for run in &flattened.runs {
            if run.no_proof || run.range.is_empty() {
                continue;
            }
            if let Some(pack) = self.resolve(&run.lang) {
                resolved_langs.insert(pack.language.clone());
            }
        }

        for pack_lang in resolved_langs {
            let Some(pack) = self.get(&pack_lang) else {
                continue;
            };
            let ctx = ComplianceEvalContext {
                paragraph_id,
                flattened,
                excluded: &excluded,
                pack_language: &pack.language,
                config,
                ignored_occurrences,
            };
            evaluate_pack_on_paragraph(
                &ctx,
                pack,
                |byte_idx| {
                    flattened
                        .language_at_byte(byte_idx)
                        .and_then(|tag| self.resolve(tag))
                        .is_some_and(|p| p.language == pack.language)
                },
                out,
            );
        }
    }

    fn all_language_keys(&self) -> BTreeSet<String> {
        self.bundled
            .keys()
            .chain(self.user.keys())
            .cloned()
            .collect()
    }
}

fn pack_to_info(pack: &ComplianceRulePack, source: DictionaryPackSource) -> CompliancePackInfo {
    let mut writing_count = 0usize;
    let mut orthography_count = 0usize;
    let mut typography_count = 0usize;
    for r in &pack.rules {
        match r.domain {
            ComplianceDomain::Writing => writing_count += 1,
            ComplianceDomain::Orthography => orthography_count += 1,
            ComplianceDomain::Typography => typography_count += 1,
        }
    }
    CompliancePackInfo {
        language: pack.language.clone(),
        source,
        version: pack.version.clone(),
        rule_count: pack.rules.len(),
        writing_count,
        orthography_count,
        typography_count,
        sources: pack.sources.clone(),
    }
}

#[cfg(test)]
mod tests {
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
}
