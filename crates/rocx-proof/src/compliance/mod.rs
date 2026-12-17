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
mod tests;
