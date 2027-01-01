//! Declarative writing, orthography, typography, layout, and structure compliance rule packages.

pub mod compile;
pub mod document;
mod document_matchers;
pub mod evaluator;
mod format_matchers;
pub mod schema;
mod text_matchers;
mod zones;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use rocx_contracts::{
    ComplianceConfig, ComplianceDomain, CompliancePackInfo, CompliancePackMode,
    ComplianceRuleSummary, DictionaryPackSource, NodeId,
};

use crate::ProofError;
use crate::compliance::compile::{is_valid_pack_id, parse_and_compile_pack};
use crate::compliance::document::DocumentComplianceSnapshot;
use crate::compliance::document_matchers::{
    CrossRefSpec, DocEvalContext, ZoneMetricsSpec, eval_cross_reference, eval_document_structure,
    eval_page_setup, eval_zone_metrics, is_doc_rule_enabled,
};
use crate::compliance::evaluator::{
    ComplianceEvalContext, RuleEvalCtx, collect_compliance_exclusions, evaluate_pack_on_paragraph,
    evaluate_single_rule_for_document, is_rule_enabled, is_rule_live_eligible,
};
use crate::compliance::format_matchers::{
    ParagraphFormatSpec, ZoneTypographySpec, eval_paragraph_format, eval_zone_typography,
};
use crate::compliance::schema::{
    CompiledCompliancePack, CompiledZoneRegexes, ComplianceMatcher, CompliancePackValidationReport,
    ComplianceRulePack, ZoneSelector,
};
use crate::compliance::zones::resolve_document_zones;
use crate::language::{LanguageTag, ProofRunInput, RunFormatSnapshot};
use crate::limits::{
    MAX_COMPLIANCE_PACK_BYTES, MAX_DOCUMENT_COMPLIANCE_ISSUES, MAX_DOCUMENT_COMPLIANCE_PARAGRAPHS,
    MAX_INSTALLED_COMPLIANCE_PACKS, MAX_MANAGED_COMPLIANCE_PACKS, MAX_SPANS_PER_PARAGRAPH,
};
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

/// Stable pack IDs for all 8 bundled opt-in (`enabledByDefault: false`) academic rule packages.
pub const BUNDLED_ACADEMIC_PACK_IDS: [&str; 8] = [
    "abnt.academic-2023",
    "abnt.article-2023",
    "apa.7th",
    "mla.9th",
    "din.academic",
    "nf.academic",
    "gost.732",
    "gbt.7714",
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

const BUNDLED_ABNT_ACADEMIC_JSON: &str =
    include_str!("../../assets/compliance/academic/abnt_academic_2023.json");
const BUNDLED_ABNT_ARTICLE_JSON: &str =
    include_str!("../../assets/compliance/academic/abnt_article_2023.json");
const BUNDLED_APA_7TH_JSON: &str = include_str!("../../assets/compliance/academic/apa_7th.json");
const BUNDLED_MLA_9TH_JSON: &str = include_str!("../../assets/compliance/academic/mla_9th.json");
const BUNDLED_DIN_ACADEMIC_JSON: &str =
    include_str!("../../assets/compliance/academic/din_academic.json");
const BUNDLED_NF_ACADEMIC_JSON: &str =
    include_str!("../../assets/compliance/academic/nf_academic.json");
const BUNDLED_GOST_732_JSON: &str = include_str!("../../assets/compliance/academic/gost_732.json");
const BUNDLED_GBT_7714_JSON: &str = include_str!("../../assets/compliance/academic/gbt_7714.json");

static BUNDLED_PACKS_CACHE: OnceLock<BTreeMap<String, Arc<CompiledCompliancePack>>> =
    OnceLock::new();

fn init_bundled_packs() -> BTreeMap<String, Arc<CompiledCompliancePack>> {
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
        if let Ok(compiled) = parse_and_compile_pack(raw)
            && compiled.pack.language == expected_lang
        {
            map.insert(compiled.pack.id.clone(), Arc::new(compiled));
        }
    }
    let academic_entries = [
        ("abnt.academic-2023", BUNDLED_ABNT_ACADEMIC_JSON),
        ("abnt.article-2023", BUNDLED_ABNT_ARTICLE_JSON),
        ("apa.7th", BUNDLED_APA_7TH_JSON),
        ("mla.9th", BUNDLED_MLA_9TH_JSON),
        ("din.academic", BUNDLED_DIN_ACADEMIC_JSON),
        ("nf.academic", BUNDLED_NF_ACADEMIC_JSON),
        ("gost.732", BUNDLED_GOST_732_JSON),
        ("gbt.7714", BUNDLED_GBT_7714_JSON),
    ];
    for (expected_id, raw) in academic_entries {
        if let Ok(compiled) = parse_and_compile_pack(raw)
            && compiled.pack.id == expected_id
        {
            map.insert(compiled.pack.id.clone(), Arc::new(compiled));
        }
    }
    map
}

#[derive(Clone)]
struct ResolvedPackEntry<'a> {
    source: DictionaryPackSource,
    compiled: &'a Arc<CompiledCompliancePack>,
    locked: bool,
    disabled_override_ids: BTreeSet<String>,
}

/// Registry managing bundled offline, user-installed, and IT-managed compliance rule packages.
#[derive(Debug, Clone, Default)]
pub struct ComplianceRegistry {
    bundled: BTreeMap<String, Arc<CompiledCompliancePack>>,
    user: BTreeMap<String, Arc<CompiledCompliancePack>>,
    managed: BTreeMap<String, Arc<CompiledCompliancePack>>,
    managed_locked: bool,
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
            managed: BTreeMap::new(),
            managed_locked: false,
        }
    }

    /// Returns the number of distinct active pack identifiers across all tiers.
    #[must_use]
    pub fn len(&self) -> usize {
        self.all_pack_ids().len()
    }

    /// Returns `true` when no rule packages are installed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bundled.is_empty() && self.user.is_empty() && self.managed.is_empty()
    }

    /// Locks or unlocks read-only managed compliance packs against user disable toggles.
    pub fn set_managed_locked(&mut self, locked: bool) {
        self.managed_locked = locked;
    }

    /// Returns whether managed compliance packs are currently policy-locked.
    #[must_use]
    pub const fn is_managed_locked(&self) -> bool {
        self.managed_locked
    }

    /// Resolves the highest-precedence `replace` compliance pack matching `tag`.
    #[must_use]
    pub fn resolve(&self, tag: &LanguageTag) -> Option<&ComplianceRulePack> {
        self.resolve_compiled_replace(tag).map(|c| &c.pack)
    }

    /// Returns the active pack definition for an exact pack `id` or canonical BCP-47 `language`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&ComplianceRulePack> {
        self.get_compiled(key).map(|c| &c.pack)
    }

    /// Returns the active compiled package for an exact pack `id` or canonical BCP-47 `language`.
    #[must_use]
    pub fn get_compiled(&self, key: &str) -> Option<&Arc<CompiledCompliancePack>> {
        if let Some(pack) = self
            .managed
            .get(key)
            .or_else(|| self.user.get(key))
            .or_else(|| self.bundled.get(key))
        {
            return Some(pack);
        }
        self.find_replace_by_exact_lang(key)
    }

    /// Resolves the highest-precedence `replace` compiled pack for `tag` with BCP-47 fallback.
    #[must_use]
    pub fn resolve_compiled_replace(
        &self,
        tag: &LanguageTag,
    ) -> Option<&Arc<CompiledCompliancePack>> {
        if let Some(exact) = self.find_replace_by_exact_lang(tag.as_str()) {
            return Some(exact);
        }
        let primary = tag.language();
        if let Some(base) = self.find_replace_by_exact_lang(primary) {
            return Some(base);
        }
        if primary == "en"
            && let Some(en_us) = self.find_replace_by_exact_lang("en-US")
        {
            return Some(en_us);
        }
        let prefix = format!("{primary}-");
        self.managed
            .values()
            .chain(self.user.values())
            .chain(self.bundled.values())
            .find(|c| {
                c.pack.mode == CompliancePackMode::Replace && c.pack.language.starts_with(&prefix)
            })
    }

    fn find_replace_by_exact_lang(&self, lang: &str) -> Option<&Arc<CompiledCompliancePack>> {
        self.managed
            .values()
            .chain(self.user.values())
            .chain(self.bundled.values())
            .find(|c| c.pack.mode == CompliancePackMode::Replace && c.pack.language == lang)
    }

    /// Installs or replaces a user compliance package from JSON text.
    pub fn install_user_pack_json(
        &mut self,
        raw_json: &str,
    ) -> Result<CompliancePackInfo, ProofError> {
        let compiled = parse_and_compile_pack(raw_json)?;
        let id = compiled.pack.id.clone();
        if !self.user.contains_key(&id) && self.user.len() >= MAX_INSTALLED_COMPLIANCE_PACKS {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "installed compliance packs exceed MAX_INSTALLED_COMPLIANCE_PACKS ({MAX_INSTALLED_COMPLIANCE_PACKS})"
            )));
        }
        let arc_pack = Arc::new(compiled);
        let info = pack_to_info(
            &arc_pack,
            DictionaryPackSource::User,
            &ComplianceConfig::default(),
            false,
        );
        self.user.insert(id, arc_pack);
        Ok(info)
    }

    /// Removes a user-installed compliance pack by its stable pack identifier.
    pub fn remove_user_pack_by_id(&mut self, pack_id: &str) -> Result<bool, ProofError> {
        if self.user.remove(pack_id).is_some() {
            return Ok(true);
        }
        if self.managed.contains_key(pack_id) {
            return Err(ProofError::InvalidCompliancePack(format!(
                "cannot remove managed compliance pack `{pack_id}`"
            )));
        }
        if self.bundled.contains_key(pack_id) {
            return Err(ProofError::InvalidCompliancePack(format!(
                "cannot remove bundled compliance pack `{pack_id}`"
            )));
        }
        Ok(false)
    }

    /// Removes a user-installed `replace` compliance override for `language` (legacy API).
    pub fn remove_user_pack(&mut self, language: &LanguageTag) -> Result<bool, ProofError> {
        let key = language.as_str();
        let to_remove: Vec<String> = self
            .user
            .iter()
            .filter(|(_, c)| c.pack.language == key && c.pack.mode == CompliancePackMode::Replace)
            .map(|(id, _)| id.clone())
            .collect();
        if !to_remove.is_empty() {
            for id in to_remove {
                self.user.remove(&id);
            }
            return Ok(true);
        }
        if self
            .managed
            .values()
            .any(|c| c.pack.language == key && c.pack.mode == CompliancePackMode::Replace)
        {
            return Err(ProofError::InvalidCompliancePack(format!(
                "cannot remove managed compliance pack `{key}`"
            )));
        }
        if self
            .bundled
            .values()
            .any(|c| c.pack.language == key && c.pack.mode == CompliancePackMode::Replace)
        {
            return Err(ProofError::InvalidCompliancePack(format!(
                "cannot remove bundled compliance pack `{key}`"
            )));
        }
        Ok(false)
    }

    /// Replaces all read-only IT-managed compliance packs atomically.
    pub fn set_managed_packs(
        &mut self,
        packs: Vec<CompiledCompliancePack>,
    ) -> Result<(), ProofError> {
        if packs.len() > MAX_MANAGED_COMPLIANCE_PACKS {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "managed compliance packs exceed MAX_MANAGED_COMPLIANCE_PACKS ({MAX_MANAGED_COMPLIANCE_PACKS})"
            )));
        }
        let mut next = BTreeMap::new();
        for compiled in packs {
            let id = compiled.pack.id.clone();
            if next.contains_key(&id) {
                return Err(ProofError::InvalidCompliancePack(format!(
                    "duplicate managed compliance pack id `{id}`"
                )));
            }
            next.insert(id, Arc::new(compiled));
        }
        self.managed = next;
        Ok(())
    }

    /// Atomically loads `*.json` user compliance packs from `dir` without following symlinks.
    pub fn load_user_packs_from_dir(
        &mut self,
        dir: &Path,
    ) -> Result<Vec<CompliancePackInfo>, ProofError> {
        let staged = load_packs_from_dir_staged(dir)?;
        let mut projected: BTreeSet<String> = self.user.keys().cloned().collect();
        for (id, _) in &staged {
            projected.insert(id.clone());
        }
        if projected.len() > MAX_INSTALLED_COMPLIANCE_PACKS {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "installed compliance packs exceed MAX_INSTALLED_COMPLIANCE_PACKS ({MAX_INSTALLED_COMPLIANCE_PACKS})"
            )));
        }
        let mut loaded = Vec::with_capacity(staged.len());
        for (id, pack) in staged {
            loaded.push(pack_to_info(
                &pack,
                DictionaryPackSource::User,
                &ComplianceConfig::default(),
                false,
            ));
            self.user.insert(id, pack);
        }
        Ok(loaded)
    }

    /// Atomically loads `*.json` IT-managed compliance packs from `dir` without following symlinks.
    pub fn load_managed_packs_from_dir(
        &mut self,
        dir: &Path,
    ) -> Result<Vec<CompliancePackInfo>, ProofError> {
        let staged = load_packs_from_dir_staged(dir)?;
        let mut projected: BTreeSet<String> = self.managed.keys().cloned().collect();
        for (id, _) in &staged {
            projected.insert(id.clone());
        }
        if projected.len() > MAX_MANAGED_COMPLIANCE_PACKS {
            return Err(ProofError::ResourceLimitExceeded(format!(
                "managed compliance packs exceed MAX_MANAGED_COMPLIANCE_PACKS ({MAX_MANAGED_COMPLIANCE_PACKS})"
            )));
        }
        let mut loaded = Vec::with_capacity(staged.len());
        for (id, pack) in staged {
            loaded.push(pack_to_info(
                &pack,
                DictionaryPackSource::Managed,
                &ComplianceConfig::default(),
                self.managed_locked,
            ));
            self.managed.insert(id, pack);
        }
        Ok(loaded)
    }

    /// Lists all active compliance packages sorted by `(language, id)` using default config.
    #[must_use]
    pub fn list_packs(&self) -> Vec<CompliancePackInfo> {
        self.list_packs_with_config(&ComplianceConfig::default())
    }

    /// Lists all installed compliance packages sorted by `(language, id)` with live state.
    #[must_use]
    pub fn list_packs_with_config(&self, config: &ComplianceConfig) -> Vec<CompliancePackInfo> {
        let mut out: Vec<CompliancePackInfo> = self
            .all_pack_ids()
            .into_iter()
            .filter_map(|id| {
                let (source, pack) = self.source_and_pack(&id)?;
                let locked = source == DictionaryPackSource::Managed && self.managed_locked;
                Some(pack_to_info(pack, source, config, locked))
            })
            .collect();
        out.sort_by(|a, b| a.language.cmp(&b.language).then_with(|| a.id.cmp(&b.id)));
        out
    }

    /// Lists individual compliance rules (optionally filtered to `language`) with active state.
    #[must_use]
    pub fn list_rules(
        &self,
        config: &ComplianceConfig,
        language: Option<&LanguageTag>,
    ) -> Vec<ComplianceRuleSummary> {
        let mut out = Vec::new();
        for id in self.all_pack_ids() {
            let Some((source, compiled)) = self.source_and_pack(&id) else {
                continue;
            };
            if let Some(filter_tag) = language
                && !pack_matches_language(&compiled.pack, filter_tag)
            {
                continue;
            }
            let locked = source == DictionaryPackSource::Managed && self.managed_locked;
            let pack_active = is_pack_active(&compiled.pack, source, config, locked);
            for rule in &compiled.pack.rules {
                let rule_active = pack_active && is_rule_enabled(rule, config, locked);
                out.push(ComplianceRuleSummary {
                    id: rule.id.clone(),
                    pack_id: compiled.pack.id.clone(),
                    domain: rule.domain,
                    severity: rule.severity,
                    language: compiled.pack.language.clone(),
                    title: rule.title.clone(),
                    description: rule.description.clone(),
                    source_ref: rule.source_ref.clone(),
                    enabled_by_default: rule.enabled_by_default,
                    enabled: rule_active,
                    locked,
                    auto_fix_safe: rule.auto_fix_safe,
                });
            }
        }
        out
    }

    /// Serializes the compliance pack identified by `pack_id` (or BCP-47 `language`) as pretty JSON.
    pub fn export_pack_json(&self, pack_id: &str) -> Result<String, ProofError> {
        let compiled = self.get_compiled(pack_id).ok_or_else(|| {
            ProofError::InvalidCompliancePack(format!("compliance pack `{pack_id}` not found"))
        })?;
        serde_json::to_string_pretty(&compiled.pack).map_err(|err| {
            ProofError::InvalidCompliancePack(format!(
                "failed to serialize pack `{pack_id}`: {err}"
            ))
        })
    }

    /// Validates `raw_json` without mutating the registry, optionally dry-running against `sample_text`.
    pub fn validate_pack_json(
        &self,
        raw_json: &str,
        sample_text: Option<&str>,
        sample_lang: Option<&LanguageTag>,
    ) -> Result<CompliancePackValidationReport, ProofError> {
        let compiled = Arc::new(parse_and_compile_pack(raw_json)?);
        let mut warnings = Vec::new();
        if compiled.pack.mode == CompliancePackMode::Extend
            && let Some(ref target) = compiled.pack.extends
            && self.get_compiled(target).is_none()
        {
            warnings.push(format!("base pack `{target}` is not currently installed"));
        }
        let info = pack_to_info(
            &compiled,
            DictionaryPackSource::User,
            &ComplianceConfig::default(),
            false,
        );
        let mut sample_spans = Vec::new();
        if let Some(text) = sample_text
            && !text.is_empty()
        {
            let lang_tag = sample_lang.cloned().unwrap_or_else(|| {
                if compiled.pack.language == "*" {
                    LanguageTag::en_us()
                } else {
                    LanguageTag::parse(&compiled.pack.language)
                }
            });
            let runs = [crate::language::ProofRunInput {
                text,
                lang: Some(lang_tag.as_str()),
                no_proof: false,
            }];
            let flattened = FlattenedParagraph::from_runs(&runs);
            let excluded = collect_compliance_exclusions(&flattened);
            let empty_ignores = BTreeSet::new();
            let mut cfg = ComplianceConfig::default();
            if !compiled.pack.enabled_by_default {
                cfg.enabled_packs.insert(compiled.pack.id.clone());
            }
            let ctx = ComplianceEvalContext {
                paragraph_id: NodeId(0),
                flattened: &flattened,
                run_formats: &[],
                excluded: &excluded,
                pack_id: &compiled.pack.id,
                pack_language: &compiled.pack.language,
                config: &cfg,
                ignored_occurrences: &empty_ignores,
                locked_managed: false,
            };
            let empty_disabled = BTreeSet::new();
            evaluate_pack_on_paragraph(
                &ctx,
                &compiled,
                &empty_disabled,
                |_| true,
                &mut sample_spans,
            );
        }
        Ok(CompliancePackValidationReport {
            pack: info,
            warnings,
            sample_spans,
        })
    }

    /// Evaluates active layered compliance packs across all runs in `flattened`.
    pub(crate) fn check_flattened_paragraph(
        &self,
        paragraph_id: NodeId,
        flattened: &FlattenedParagraph,
        run_formats: &[Option<RunFormatSnapshot<'_>>],
        config: &ComplianceConfig,
        ignored_occurrences: &BTreeSet<(NodeId, String, u64)>,
        out: &mut Vec<ProofSpan>,
    ) {
        let has_locked_managed = self.managed_locked && !self.managed.is_empty();
        if (!config.enabled && !has_locked_managed) || self.is_empty() || flattened.text.is_empty()
        {
            return;
        }
        let excluded = collect_compliance_exclusions(flattened);
        let mut run_langs = BTreeSet::new();
        for run in &flattened.runs {
            if run.no_proof || run.range.is_empty() {
                continue;
            }
            run_langs.insert(run.lang.clone());
        }

        let stack_by_id = self.collect_layered_stack_for_langs(&run_langs, config);

        // Collect spans tagged with pack source precedence for deterministic overlap deduplication.
        let mut tagged: Vec<(DictionaryPackSource, String, ProofSpan)> = Vec::new();
        for entry in stack_by_id.into_values() {
            let mut local_spans = Vec::new();
            let ctx = ComplianceEvalContext {
                paragraph_id,
                flattened,
                run_formats,
                excluded: &excluded,
                pack_id: &entry.compiled.pack.id,
                pack_language: &entry.compiled.pack.language,
                config,
                ignored_occurrences,
                locked_managed: entry.locked,
            };
            evaluate_pack_on_paragraph(
                &ctx,
                entry.compiled,
                &entry.disabled_override_ids,
                |byte_idx| {
                    flattened
                        .language_at_byte(byte_idx)
                        .is_some_and(|tag| pack_matches_language(&entry.compiled.pack, tag))
                },
                &mut local_spans,
            );
            for span in local_spans {
                tagged.push((entry.source, entry.compiled.pack.id.clone(), span));
            }
        }

        deduplicate_overlapping_compliance_spans(&mut tagged);
        for (_, _, span) in tagged {
            if out.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            out.push(span);
        }
    }

    /// Runs Scope 3/4 document-level compliance auditing (plus deferred zone-scoped text and
    /// `runFormat` rules) across `snapshot`, bounded by document limits.
    #[must_use]
    pub fn check_document_compliance(
        &self,
        snapshot: &DocumentComplianceSnapshot,
        config: &ComplianceConfig,
        ignored_occurrences: &BTreeSet<(NodeId, String, u64)>,
    ) -> Vec<ProofSpan> {
        let has_locked_managed = self.managed_locked && !self.managed.is_empty();
        if (!config.enabled && !has_locked_managed)
            || self.is_empty()
            || snapshot.paragraphs.is_empty()
        {
            return Vec::new();
        }
        let para_count = snapshot
            .paragraphs
            .len()
            .min(MAX_DOCUMENT_COMPLIANCE_PARAGRAPHS);
        let paragraphs = &snapshot.paragraphs[..para_count];
        let mut doc_langs = BTreeSet::new();
        if let Some(ref doc_lang) = snapshot.document_language {
            doc_langs.insert(LanguageTag::parse(doc_lang));
        }
        for para in paragraphs {
            for run in &para.runs {
                if !run.no_proof && !run.text.is_empty() {
                    doc_langs.insert(LanguageTag::from_ooxml(run.lang.as_deref()));
                }
            }
        }
        if doc_langs.is_empty() {
            doc_langs.insert(LanguageTag::en_us());
        }

        let stack_by_id = self.collect_layered_stack_for_langs(&doc_langs, config);
        let mut tagged: Vec<(DictionaryPackSource, String, ProofSpan)> = Vec::new();

        for entry in stack_by_id.values() {
            if tagged.len() >= MAX_DOCUMENT_COMPLIANCE_ISSUES {
                break;
            }
            let (zone_defs, zone_regexes) = self.merged_zones_for_entry(entry, &stack_by_id);
            let resolved_zones = resolve_document_zones(paragraphs, &zone_defs, &zone_regexes);
            let dctx = DocEvalContext {
                snapshot,
                zones: &resolved_zones,
                pack_id: &entry.compiled.pack.id,
                pack_language: &entry.compiled.pack.language,
                ignored_occurrences,
            };
            let mut local_spans = Vec::new();
            evaluate_document_pack_rules(&dctx, entry, paragraphs, config, &mut local_spans);
            for span in local_spans {
                if tagged.len() >= MAX_DOCUMENT_COMPLIANCE_ISSUES {
                    break;
                }
                tagged.push((entry.source, entry.compiled.pack.id.clone(), span));
            }
        }

        deduplicate_overlapping_compliance_spans(&mut tagged);
        tagged.truncate(MAX_DOCUMENT_COMPLIANCE_ISSUES);
        tagged.into_iter().map(|(_, _, span)| span).collect()
    }

    fn collect_layered_stack_for_langs<'a>(
        &'a self,
        langs: &BTreeSet<LanguageTag>,
        config: &ComplianceConfig,
    ) -> BTreeMap<String, ResolvedPackEntry<'a>> {
        let mut stack_by_id: BTreeMap<String, ResolvedPackEntry<'_>> = BTreeMap::new();
        for lang in langs {
            for entry in self.resolve_layered_stack_for_language(lang, config) {
                stack_by_id
                    .entry(entry.compiled.pack.id.clone())
                    .and_modify(|existing| {
                        if entry.source > existing.source {
                            *existing = entry.clone();
                        }
                    })
                    .or_insert(entry);
            }
        }
        stack_by_id
    }

    fn merged_zones_for_entry(
        &self,
        entry: &ResolvedPackEntry<'_>,
        stack_by_id: &BTreeMap<String, ResolvedPackEntry<'_>>,
    ) -> (
        BTreeMap<String, ZoneSelector>,
        BTreeMap<String, CompiledZoneRegexes>,
    ) {
        let mut defs = BTreeMap::new();
        let mut regexes = BTreeMap::new();
        if let Some(ref base_id) = entry.compiled.pack.extends
            && let Some(base) = stack_by_id
                .get(base_id)
                .map(|e| e.compiled)
                .or_else(|| self.get_compiled(base_id))
        {
            defs.extend(base.pack.zones.clone());
            regexes.extend(base.zone_regexes.clone());
        }
        defs.extend(entry.compiled.pack.zones.clone());
        regexes.extend(entry.compiled.zone_regexes.clone());
        (defs, regexes)
    }

    fn resolve_layered_stack_for_language<'a>(
        &'a self,
        tag: &LanguageTag,
        config: &ComplianceConfig,
    ) -> Vec<ResolvedPackEntry<'a>> {
        let mut entries = Vec::new();
        let mut active_ids = BTreeSet::new();

        if let Some((source, base)) = self.find_active_replace(tag, config) {
            let locked = source == DictionaryPackSource::Managed && self.managed_locked;
            let disabled_override_ids = if locked {
                BTreeSet::new()
            } else {
                self.collect_extend_overrides(&base.pack.id, config)
            };
            active_ids.insert(base.pack.id.clone());
            entries.push(ResolvedPackEntry {
                source,
                compiled: base,
                locked,
                disabled_override_ids,
            });
        }

        for (source, pack) in self.additive_candidates_for_language(tag, config) {
            let locked = source == DictionaryPackSource::Managed && self.managed_locked;
            let disabled_override_ids = if locked {
                BTreeSet::new()
            } else {
                self.collect_extend_overrides(&pack.pack.id, config)
            };
            active_ids.insert(pack.pack.id.clone());
            entries.push(ResolvedPackEntry {
                source,
                compiled: pack,
                locked,
                disabled_override_ids,
            });
        }

        let extend_list: Vec<ResolvedPackEntry<'a>> = active_ids
            .iter()
            .flat_map(|base_id| self.matching_extends(base_id, config))
            .collect();
        entries.extend(extend_list);
        entries
    }

    fn collect_extend_overrides(
        &self,
        base_id: &str,
        config: &ComplianceConfig,
    ) -> BTreeSet<String> {
        let mut overrides = BTreeSet::new();
        for ext in self.matching_extends(base_id, config) {
            overrides.extend(ext.compiled.pack.disabled_rule_ids.iter().cloned());
            overrides.extend(ext.compiled.pack.rules.iter().map(|r| r.id.clone()));
        }
        overrides
    }

    fn find_active_replace<'a>(
        &'a self,
        tag: &LanguageTag,
        config: &ComplianceConfig,
    ) -> Option<(DictionaryPackSource, &'a Arc<CompiledCompliancePack>)> {
        let tiers: [(
            DictionaryPackSource,
            &'a BTreeMap<String, Arc<CompiledCompliancePack>>,
        ); 3] = [
            (DictionaryPackSource::Managed, &self.managed),
            (DictionaryPackSource::User, &self.user),
            (DictionaryPackSource::Bundled, &self.bundled),
        ];
        let exact = tag.as_str();
        let primary = tag.language();
        let prefix = format!("{primary}-");

        // Resolve best matching replace pack first so disabling an exact pack (e.g. `en-US`)
        // never silently falls back to a sibling region pack (e.g. `en-GB`).
        let is_replace =
            |c: &&Arc<CompiledCompliancePack>| c.pack.mode == CompliancePackMode::Replace;
        let candidates = |pred: &dyn Fn(&str) -> bool| {
            tiers.iter().find_map(|(source, map)| {
                map.values()
                    .filter(is_replace)
                    .find(|c| pred(&c.pack.language))
                    .map(|c| (*source, c))
            })
        };

        let resolved = candidates(&|lang| lang == exact)
            .or_else(|| candidates(&|lang| lang == primary))
            .or_else(|| {
                (primary == "en")
                    .then(|| candidates(&|lang| lang == "en-US"))
                    .flatten()
            })
            .or_else(|| candidates(&|lang| lang.starts_with(&prefix)))?;

        let (source, compiled) = resolved;
        let locked = source == DictionaryPackSource::Managed && self.managed_locked;
        if is_pack_active(&compiled.pack, source, config, locked) {
            Some((source, compiled))
        } else {
            None
        }
    }

    fn additive_candidates_for_language<'a>(
        &'a self,
        tag: &LanguageTag,
        config: &ComplianceConfig,
    ) -> Vec<(DictionaryPackSource, &'a Arc<CompiledCompliancePack>)> {
        let mut out = Vec::new();
        let tiers: [(
            DictionaryPackSource,
            &'a BTreeMap<String, Arc<CompiledCompliancePack>>,
        ); 3] = [
            (DictionaryPackSource::Bundled, &self.bundled),
            (DictionaryPackSource::User, &self.user),
            (DictionaryPackSource::Managed, &self.managed),
        ];
        for (source, map) in tiers {
            let locked = source == DictionaryPackSource::Managed && self.managed_locked;
            for compiled in map.values() {
                if compiled.pack.mode == CompliancePackMode::Additive
                    && is_pack_active(&compiled.pack, source, config, locked)
                    && pack_matches_language(&compiled.pack, tag)
                {
                    out.push((source, compiled));
                }
            }
        }
        out
    }

    fn matching_extends<'a>(
        &'a self,
        base_id: &str,
        config: &ComplianceConfig,
    ) -> Vec<ResolvedPackEntry<'a>> {
        let mut out = Vec::new();
        let tiers: [(
            DictionaryPackSource,
            &'a BTreeMap<String, Arc<CompiledCompliancePack>>,
        ); 3] = [
            (DictionaryPackSource::Bundled, &self.bundled),
            (DictionaryPackSource::User, &self.user),
            (DictionaryPackSource::Managed, &self.managed),
        ];
        for (source, map) in tiers {
            let locked = source == DictionaryPackSource::Managed && self.managed_locked;
            for compiled in map.values() {
                if compiled.pack.mode == CompliancePackMode::Extend
                    && compiled.pack.extends.as_deref() == Some(base_id)
                    && is_pack_active(&compiled.pack, source, config, locked)
                {
                    out.push(ResolvedPackEntry {
                        source,
                        compiled,
                        locked,
                        disabled_override_ids: BTreeSet::new(),
                    });
                }
            }
        }
        out
    }

    fn all_pack_ids(&self) -> BTreeSet<String> {
        self.bundled
            .keys()
            .chain(self.user.keys())
            .chain(self.managed.keys())
            .cloned()
            .collect()
    }

    fn source_and_pack(
        &self,
        id: &str,
    ) -> Option<(DictionaryPackSource, &Arc<CompiledCompliancePack>)> {
        if let Some(p) = self.managed.get(id) {
            Some((DictionaryPackSource::Managed, p))
        } else if let Some(p) = self.user.get(id) {
            Some((DictionaryPackSource::User, p))
        } else {
            self.bundled
                .get(id)
                .map(|p| (DictionaryPackSource::Bundled, p))
        }
    }
}

fn exact_or_fallback_lang_match(pack_lang: &str, tag: &LanguageTag) -> bool {
    if pack_lang == tag.as_str() {
        return true;
    }
    let primary = tag.language();
    pack_lang == primary
        || (primary == "en" && pack_lang == "en-US")
        || pack_lang
            .strip_prefix(primary)
            .is_some_and(|rest| rest.starts_with('-'))
}

fn pack_matches_language(pack: &ComplianceRulePack, tag: &LanguageTag) -> bool {
    pack.language == "*" || exact_or_fallback_lang_match(&pack.language, tag)
}

fn is_pack_active(
    pack: &ComplianceRulePack,
    source: DictionaryPackSource,
    config: &ComplianceConfig,
    locked: bool,
) -> bool {
    if source == DictionaryPackSource::Managed && locked {
        return pack.enabled_by_default || config.enabled_packs.contains(&pack.id);
    }
    if pack.enabled_by_default {
        !config.disabled_packs.contains(&pack.id)
    } else {
        config.enabled_packs.contains(&pack.id)
    }
}

fn evaluate_document_pack_rules(
    dctx: &DocEvalContext<'_>,
    entry: &ResolvedPackEntry<'_>,
    paragraphs: &[crate::compliance::document::ParagraphComplianceInput],
    config: &ComplianceConfig,
    out: &mut Vec<ProofSpan>,
) {
    let compiled = entry.compiled;
    for (rule_idx, rule) in compiled.pack.rules.iter().enumerate() {
        if out.len() >= MAX_DOCUMENT_COMPLIANCE_ISSUES {
            break;
        }
        if !is_doc_rule_enabled(rule, &entry.disabled_override_ids, config, entry.locked) {
            continue;
        }
        let compiled_rx = compiled.regexes_for_rule(rule_idx);
        match &rule.matcher {
            ComplianceMatcher::ZoneMetrics {
                zone,
                min_paragraphs,
                max_paragraphs,
                min_words,
                max_words,
                forbid_elements,
                require_followed_by_zone,
            } => eval_zone_metrics(
                dctx,
                rule,
                &ZoneMetricsSpec {
                    zone,
                    min_paragraphs: *min_paragraphs,
                    max_paragraphs: *max_paragraphs,
                    min_words: *min_words,
                    max_words: *max_words,
                    forbid_elements,
                    require_followed_by_zone: require_followed_by_zone.as_deref(),
                },
                out,
            ),
            ComplianceMatcher::PageSetup {
                paper,
                margins,
                page_numbering,
            } => eval_page_setup(
                dctx,
                rule,
                paper.as_deref(),
                margins.as_deref(),
                page_numbering.as_deref(),
                out,
            ),
            ComplianceMatcher::DocumentStructure {
                required_zones,
                heading_numbering,
                forbid_trailing_punctuation_on_headings,
            } => eval_document_structure(
                dctx,
                rule,
                required_zones,
                heading_numbering.as_ref(),
                forbid_trailing_punctuation_on_headings,
                out,
            ),
            ComplianceMatcher::CrossReference {
                mode,
                zone,
                bibliography_zone,
                include_ooxml_and_zotero_citations,
                allowlist,
                emphasis_kinds,
                ..
            } => eval_cross_reference(
                dctx,
                rule,
                compiled_rx,
                &CrossRefSpec {
                    mode: *mode,
                    zone: bibliography_zone.as_deref().or(zone.as_deref()),
                    include_ooxml_and_zotero_citations: *include_ooxml_and_zotero_citations,
                    allowlist,
                    emphasis_kinds,
                },
                out,
            ),
            _ => {
                // Skip unscoped live-eligible rules already executed in live path; run
                // zone-scoped text/runFormat rules plus zoneTypography and paragraphFormat.
                if is_rule_live_eligible(rule) {
                    continue;
                }
                evaluate_doc_paragraph_rule(
                    dctx,
                    entry,
                    rule,
                    compiled_rx,
                    paragraphs,
                    config,
                    out,
                );
            }
        }
    }
}

fn evaluate_doc_paragraph_rule(
    dctx: &DocEvalContext<'_>,
    entry: &ResolvedPackEntry<'_>,
    rule: &crate::compliance::schema::ComplianceRuleDef,
    compiled_rx: Option<&crate::compliance::schema::CompiledRuleRegexes>,
    paragraphs: &[crate::compliance::document::ParagraphComplianceInput],
    config: &ComplianceConfig,
    out: &mut Vec<ProofSpan>,
) {
    let extra_zones: &[String] = match &rule.matcher {
        ComplianceMatcher::ZoneTypography { zones, .. } => zones.as_slice(),
        _ => &[],
    };
    let exclude_rx = compiled_rx.map_or(&[][..], |r| r.exclude_regexes.as_slice());
    let mut prev_matched_idx: Option<usize> = None;

    for (idx, para) in paragraphs.iter().enumerate() {
        if out.len() >= MAX_DOCUMENT_COMPLIANCE_ISSUES {
            break;
        }
        if !dctx
            .zones
            .matches_scope(idx, para, rule.scope.as_ref(), extra_zones)
        {
            continue;
        }
        let prev_in_scope = prev_matched_idx
            .filter(|&p| p.saturating_add(1) == idx)
            .and_then(|p| paragraphs.get(p));
        prev_matched_idx = Some(idx);
        let plain_runs: Vec<ProofRunInput<'_>> = para
            .runs
            .iter()
            .map(|r| ProofRunInput {
                text: &r.text,
                lang: r.lang.as_deref(),
                no_proof: r.no_proof,
            })
            .collect();
        let run_formats: Vec<Option<RunFormatSnapshot<'_>>> = para
            .runs
            .iter()
            .map(|r| {
                r.format
                    .as_ref()
                    .map(crate::language::OwnedRunFormat::as_snapshot)
            })
            .collect();
        let flattened = FlattenedParagraph::from_runs(&plain_runs);
        let excluded = collect_compliance_exclusions(&flattened);
        let eval_ctx = ComplianceEvalContext {
            paragraph_id: para.paragraph_id,
            flattened: &flattened,
            run_formats: &run_formats,
            excluded: &excluded,
            pack_id: dctx.pack_id,
            pack_language: dctx.pack_language,
            config,
            ignored_occurrences: dctx.ignored_occurrences,
            locked_managed: entry.locked,
        };
        let mut match_lang = |byte_idx: usize| {
            flattened
                .language_at_byte(byte_idx)
                .is_some_and(|tag| pack_matches_language(&entry.compiled.pack, tag))
        };

        match &rule.matcher {
            ComplianceMatcher::ZoneTypography {
                allowed_font_families,
                forbid_font_families,
                required_style,
                require_bold,
                require_italic,
                require_underline,
                require_all_caps,
                require_small_caps,
                allow_inline_emphasis,
                font_size_pt,
                allowed_colors_hex,
                ..
            } => {
                let mut rctx = RuleEvalCtx {
                    ctx: &eval_ctx,
                    rule,
                    exclude_regexes: exclude_rx,
                    rule_matches: 0,
                };
                let zone_label = dctx.zones.label_for_paragraph(idx, extra_zones);
                eval_zone_typography(
                    &mut rctx,
                    para,
                    &zone_label,
                    &ZoneTypographySpec {
                        allowed_font_families,
                        forbid_font_families,
                        required_style: *required_style,
                        require_bold: *require_bold,
                        require_italic: *require_italic,
                        require_underline: *require_underline,
                        require_all_caps: *require_all_caps,
                        require_small_caps: *require_small_caps,
                        allow_inline_emphasis: *allow_inline_emphasis,
                        font_size_pt: *font_size_pt,
                        allowed_colors_hex,
                    },
                    &mut match_lang,
                    out,
                );
            }
            ComplianceMatcher::ParagraphFormat {
                allowed_alignments,
                line_spacing,
                indent_left,
                indent_right,
                indent_first_line,
                indent_hanging,
                space_before,
                space_after,
                require_blank_line_between_entries,
                forbid_outer_quotes,
                require_outer_quotes,
            } => {
                let mut rctx = RuleEvalCtx {
                    ctx: &eval_ctx,
                    rule,
                    exclude_regexes: exclude_rx,
                    rule_matches: 0,
                };
                eval_paragraph_format(
                    &mut rctx,
                    para,
                    prev_in_scope,
                    &ParagraphFormatSpec {
                        allowed_alignments,
                        line_spacing: line_spacing.as_deref(),
                        indent_left: indent_left.as_deref(),
                        indent_right: indent_right.as_deref(),
                        indent_first_line: indent_first_line.as_deref(),
                        indent_hanging: indent_hanging.as_deref(),
                        space_before: space_before.as_deref(),
                        space_after: space_after.as_deref(),
                        require_blank_line_between_entries: *require_blank_line_between_entries,
                        forbid_outer_quotes: *forbid_outer_quotes,
                        require_outer_quotes: *require_outer_quotes,
                    },
                    &mut match_lang,
                    out,
                );
            }
            _ => {
                evaluate_single_rule_for_document(
                    &eval_ctx,
                    rule,
                    compiled_rx,
                    &mut match_lang,
                    out,
                );
            }
        }
    }
}

fn deduplicate_overlapping_compliance_spans(
    tagged: &mut Vec<(DictionaryPackSource, String, ProofSpan)>,
) {
    tagged.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.code.cmp(&b.2.code))
    });
    let mut kept: Vec<(DictionaryPackSource, String, ProofSpan)> = Vec::with_capacity(tagged.len());
    for candidate in tagged.drain(..) {
        let cand_is_point = candidate.2.utf16_start == candidate.2.utf16_end;
        let overlaps_higher = kept.iter().any(|existing| {
            if existing.2.paragraph_id != candidate.2.paragraph_id {
                return false;
            }
            let same_domain = existing.2.compliance.as_ref().map(|m| m.domain)
                == candidate.2.compliance.as_ref().map(|m| m.domain);
            let exist_is_point = existing.2.utf16_start == existing.2.utf16_end;
            if cand_is_point || exist_is_point {
                return existing.2.utf16_start == candidate.2.utf16_start
                    && existing.2.utf16_end == candidate.2.utf16_end
                    && ((existing.2.code == candidate.2.code
                        && existing.2.message == candidate.2.message)
                        || (existing.0 > candidate.0
                            && same_domain
                            && existing.2.code == candidate.2.code));
            }
            (existing.2.utf16_start == candidate.2.utf16_start
                && existing.2.utf16_end == candidate.2.utf16_end
                && existing.2.code == candidate.2.code)
                || (existing.0 > candidate.0
                    && existing.2.utf16_start < candidate.2.utf16_end
                    && candidate.2.utf16_start < existing.2.utf16_end
                    && same_domain)
        });
        if !overlaps_higher {
            kept.push(candidate);
        }
    }
    *tagged = kept;
}

fn load_packs_from_dir_staged(
    dir: &Path,
) -> Result<Vec<(String, Arc<CompiledCompliancePack>)>, ProofError> {
    if !validate_dictionary_dir(dir)? {
        return Ok(Vec::new());
    }
    let entries = read_sorted_dir_entries(dir)?;
    let mut staged = Vec::new();

    for (file_name, path) in entries {
        let meta = std::fs::symlink_metadata(&path).map_err(|err| {
            ProofError::InvalidCompliancePack(format!("failed to stat `{}`: {err}", path.display()))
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
        let raw = read_bounded_utf8_file_labeled(
            &path,
            MAX_COMPLIANCE_PACK_BYTES,
            "MAX_COMPLIANCE_PACK_BYTES",
        )?;
        let compiled = parse_and_compile_pack(&raw)?;
        let matches_id = is_valid_pack_id(stem) && stem == compiled.pack.id;
        let matches_legacy_lang =
            parse_strict_bcp47_tag(stem).is_ok_and(|tag| tag.as_str() == compiled.pack.language);
        if !matches_id && !matches_legacy_lang {
            return Err(ProofError::InvalidCompliancePack(format!(
                "compliance file `{file_name}` stem must match pack id `{}` or language `{}`",
                compiled.pack.id, compiled.pack.language
            )));
        }
        staged.push((compiled.pack.id.clone(), Arc::new(compiled)));
    }
    Ok(staged)
}

fn pack_to_info(
    compiled: &CompiledCompliancePack,
    source: DictionaryPackSource,
    config: &ComplianceConfig,
    locked: bool,
) -> CompliancePackInfo {
    let pack = &compiled.pack;
    let mut writing_count = 0usize;
    let mut orthography_count = 0usize;
    let mut typography_count = 0usize;
    let mut layout_count = 0usize;
    let mut structure_count = 0usize;
    for r in &pack.rules {
        match r.domain {
            ComplianceDomain::Writing => writing_count += 1,
            ComplianceDomain::Orthography => orthography_count += 1,
            ComplianceDomain::Typography => typography_count += 1,
            ComplianceDomain::Layout => layout_count += 1,
            ComplianceDomain::Structure => structure_count += 1,
        }
    }
    let enabled = is_pack_active(pack, source, config, locked);
    CompliancePackInfo {
        id: pack.id.clone(),
        name: compiled.display_name().to_owned(),
        description: pack.description.clone(),
        language: pack.language.clone(),
        mode: pack.mode,
        extends: pack.extends.clone(),
        source,
        version: pack.version.clone(),
        rule_count: pack.rules.len(),
        writing_count,
        orthography_count,
        typography_count,
        layout_count,
        structure_count,
        enabled_by_default: pack.enabled_by_default,
        enabled,
        locked,
        sources: pack.sources.clone(),
    }
}

#[cfg(test)]
mod tests;
