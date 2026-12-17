use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::path::Path;
use std::sync::Arc;

use rocx_contracts::{
    ComplianceConfig, CompliancePackInfo, ComplianceRuleSummary, DictionaryPackInfo,
    LanguageToolConfig, NodeId, ProofRuleConfig, ThesaurusEntry,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::ProofError;
use crate::compliance::ComplianceRegistry;
use crate::grammar::{
    ArticleAnRule, ConfusedWordsRule, MixedCaseWordRule, MultilingualPunctuationRule,
    PassiveVoiceRule, PunctuationSpacingRule, RepeatedPunctuationRule, SentenceCapitalizationRule,
    SubjectVerbCommonRule, TypographyQuotesDashesRule, UnpairedBracketsRule, WordinessRule,
};
use crate::hunspell::{CustomDictionary, DictionaryProvider, should_skip_token};
use crate::hyphenation::{HyphenatorRegistry, LiangHyphenator};
use crate::language::{LanguageTag, ProofRunInput};
use crate::languagetool::validate_languagetool_endpoint;
use crate::limits::{
    MAX_IGNORED_COMPLIANCE_OCCURRENCES, MAX_PROOF_CACHE_ENTRIES, MAX_PROOF_PARAGRAPH_CHARS,
    MAX_SPANS_PER_PARAGRAPH, MAX_SUGGESTIONS_PER_WORD,
};
use crate::packs::DictionaryRegistry;
use crate::rules::{
    DoubleSpaceRule, FlattenedParagraph, ProofCategory, ProofRule, ProofSeverity, ProofSpan,
    RepeatedWordRule,
};
use crate::thesaurus::{ThesaurusIndex, ThesaurusRegistry};

const MAX_SUGGESTION_CACHE_ENTRIES: usize = 4_096;

#[derive(Debug, Clone)]
struct CachedProofEntry {
    content_hash: u64,
    spans: Arc<[ProofSpan]>,
    has_suggestions: bool,
    stamp: u64,
}

/// Stateful paragraph proofing coordinator combining Hunspell spellchecking,
/// [`CustomDictionary`] exclusions, pluggable [`ProofRule`] checks, and dirty-paragraph caching.
pub struct ProofEngine {
    registry: DictionaryRegistry,
    compliance_registry: ComplianceRegistry,
    hyphenators: HyphenatorRegistry,
    thesaurus: ThesaurusRegistry,
    dictionaries: BTreeMap<String, Arc<dyn DictionaryProvider>>,
    custom_dictionary: CustomDictionary,
    managed_custom_dictionary: CustomDictionary,
    ignored_words: CustomDictionary,
    rule_config: ProofRuleConfig,
    compliance_config: ComplianceConfig,
    ignored_rules: BTreeSet<String>,
    ignored_compliance_occurrences: BTreeSet<(NodeId, String, u64)>,
    rules: Vec<Box<dyn ProofRule>>,
    languagetool_config: LanguageToolConfig,
    languagetool_overlays: BTreeMap<NodeId, (u64, Arc<[ProofSpan]>)>,
    cache: BTreeMap<NodeId, CachedProofEntry>,
    cache_order: BTreeMap<u64, NodeId>,
    suggestion_cache: HashMap<(String, String), Arc<[String]>>,
    next_cache_stamp: u64,
}

impl fmt::Debug for ProofEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProofEngine")
            .field("languages", &self.dictionaries.keys().collect::<Vec<_>>())
            .field("custom_word_count", &self.custom_dictionary.len())
            .field(
                "managed_custom_word_count",
                &self.managed_custom_dictionary.len(),
            )
            .field("ignored_word_count", &self.ignored_words.len())
            .field("rule_config", &self.rule_config)
            .field("compliance_config", &self.compliance_config)
            .field("ignored_rule_count", &self.ignored_rules.len())
            .field(
                "ignored_compliance_count",
                &self.ignored_compliance_occurrences.len(),
            )
            .field("rule_count", &self.rules.len())
            .field("languagetool_enabled", &self.languagetool_config.enabled)
            .field(
                "languagetool_overlay_count",
                &self.languagetool_overlays.len(),
            )
            .field("cached_paragraphs", &self.cache.len())
            .finish()
    }
}

impl Default for ProofEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl ProofEngine {
    /// Creates a proofing engine preloaded with the bundled offline `en-US` dictionary and bundled hyphenators.
    #[must_use]
    pub fn new() -> Self {
        let mut engine = Self::empty_with_registries(
            DictionaryRegistry::bundled_en_us_only(),
            ComplianceRegistry::empty(),
            HyphenatorRegistry::with_bundled_packs(),
            ThesaurusRegistry::with_bundled_packs(),
        );
        engine.sync_dictionaries_from_registry();
        engine
    }

    /// Creates a proofing engine with 26 bundled dictionaries and eight hyphenation locales
    /// and all 18 compliance rule packages (compliance disabled until enabled via [`Self::set_compliance_config`]).
    #[must_use]
    pub fn with_bundled_packs() -> Self {
        let mut engine = Self::empty_with_registries(
            DictionaryRegistry::with_bundled_packs(),
            ComplianceRegistry::with_bundled_packs(),
            HyphenatorRegistry::with_bundled_packs(),
            ThesaurusRegistry::with_bundled_packs(),
        );
        engine.compliance_config.enabled = false;
        engine.sync_dictionaries_from_registry();
        engine
    }

    /// Creates a proofing engine preloaded with all 26 bundled Hunspell packs, 18 compliance packages,
    /// and all 14 built-in grammar/style rules.
    #[must_use]
    pub fn with_default_packs_and_rules() -> Self {
        let mut engine = Self::with_bundled_packs();
        engine.register_builtin_grammar_rules();
        engine.set_compliance_config(ComplianceConfig::default());
        engine
    }

    /// Creates an empty proofing engine with no registered dictionaries, compliance packs, hyphenators, or rules.
    #[must_use]
    pub fn empty() -> Self {
        Self::empty_with_registries(
            DictionaryRegistry::empty(),
            ComplianceRegistry::empty(),
            HyphenatorRegistry::empty(),
            ThesaurusRegistry::empty(),
        )
    }

    fn empty_with_registries(
        registry: DictionaryRegistry,
        compliance_registry: ComplianceRegistry,
        hyphenators: HyphenatorRegistry,
        thesaurus: ThesaurusRegistry,
    ) -> Self {
        Self {
            registry,
            compliance_registry,
            hyphenators,
            thesaurus,
            dictionaries: BTreeMap::new(),
            custom_dictionary: CustomDictionary::new(),
            managed_custom_dictionary: CustomDictionary::new(),
            ignored_words: CustomDictionary::new(),
            rule_config: ProofRuleConfig::default(),
            compliance_config: ComplianceConfig::default(),
            ignored_rules: BTreeSet::new(),
            ignored_compliance_occurrences: BTreeSet::new(),
            rules: Vec::new(),
            languagetool_config: LanguageToolConfig::default(),
            languagetool_overlays: BTreeMap::new(),
            cache: BTreeMap::new(),
            cache_order: BTreeMap::new(),
            suggestion_cache: HashMap::new(),
            next_cache_stamp: 0,
        }
    }

    fn sync_dictionaries_from_registry(&mut self) {
        self.dictionaries = self.registry.providers();
    }

    /// Registers or replaces the [`DictionaryProvider`] for `language`, invalidating cached spans.
    pub fn register_dictionary(
        &mut self,
        language: LanguageTag,
        provider: Arc<dyn DictionaryProvider>,
    ) {
        self.dictionaries
            .insert(language.as_str().to_owned(), provider);
        self.clear_cache();
    }

    /// Installs or replaces a user Hunspell dictionary pack and invalidates cached spans.
    pub fn install_user_dictionary(
        &mut self,
        language: LanguageTag,
        aff: &str,
        dic: &str,
    ) -> Result<DictionaryPackInfo, ProofError> {
        let info = self.registry.install_user_pack(language, aff, dic)?;
        if let Some(dict) = self.registry.get(&info.language) {
            self.dictionaries.insert(
                info.language.clone(),
                Arc::clone(dict) as Arc<dyn DictionaryProvider>,
            );
        }
        self.clear_cache();
        Ok(info)
    }

    /// Removes a user-installed dictionary pack, reverting any bundled override and clearing cache.
    pub fn remove_user_dictionary(&mut self, language: &LanguageTag) -> Result<bool, ProofError> {
        let removed = self.registry.remove_user_pack(language)?;
        if removed {
            let key = language.as_str();
            if let Some(bundled) = self.registry.get(key) {
                self.dictionaries.insert(
                    key.to_owned(),
                    Arc::clone(bundled) as Arc<dyn DictionaryProvider>,
                );
            } else {
                self.dictionaries.remove(key);
            }
            self.clear_cache();
        }
        Ok(removed)
    }

    /// Safely loads user Hunspell dictionary packs from `dir` and invalidates cached spans if any loaded.
    pub fn load_user_dictionaries_from_dir(
        &mut self,
        dir: &Path,
    ) -> Result<Vec<DictionaryPackInfo>, ProofError> {
        let loaded = self.registry.load_user_packs_from_dir(dir)?;
        if !loaded.is_empty() {
            for info in &loaded {
                if let Some(dict) = self.registry.get(&info.language) {
                    self.dictionaries.insert(
                        info.language.clone(),
                        Arc::clone(dict) as Arc<dyn DictionaryProvider>,
                    );
                }
            }
            self.clear_cache();
        }
        Ok(loaded)
    }

    /// Lists all active dictionary packs in deterministic BCP-47 sorted order.
    #[must_use]
    pub fn list_dictionary_packs(&self) -> Vec<DictionaryPackInfo> {
        self.registry.list_packs_with_capabilities(|lang| {
            let tag = LanguageTag::parse(lang);
            (
                self.hyphenators.has_pack(&tag),
                self.thesaurus.has_pack(&tag),
            )
        })
    }

    /// Returns a shared reference to the active [`HyphenatorRegistry`].
    #[must_use]
    pub const fn hyphenators(&self) -> &HyphenatorRegistry {
        &self.hyphenators
    }

    /// Returns a mutable reference to the active [`HyphenatorRegistry`].
    pub const fn hyphenators_mut(&mut self) -> &mut HyphenatorRegistry {
        &mut self.hyphenators
    }

    /// Resolves the [`LiangHyphenator`] for `tag` using BCP-47 fallback.
    #[must_use]
    pub fn hyphenator_for(&self, tag: &LanguageTag) -> Option<&LiangHyphenator> {
        self.hyphenators.resolve(tag)
    }

    /// Registers an additional [`LiangHyphenator`] pack for `language` and invalidates cached spans.
    pub fn register_hyphenator(
        &mut self,
        language: LanguageTag,
        hyphenator: LiangHyphenator,
    ) -> Result<(), ProofError> {
        self.hyphenators.register(language, Arc::new(hyphenator))?;
        self.clear_cache();
        Ok(())
    }

    /// Returns a shared reference to the active [`ThesaurusRegistry`].
    #[must_use]
    pub const fn thesaurus(&self) -> &ThesaurusRegistry {
        &self.thesaurus
    }

    /// Returns a mutable reference to the active [`ThesaurusRegistry`].
    pub const fn thesaurus_mut(&mut self) -> &mut ThesaurusRegistry {
        &mut self.thesaurus
    }

    /// Registers an additional [`ThesaurusIndex`] pack for `language`.
    pub fn register_thesaurus(
        &mut self,
        language: LanguageTag,
        index: ThesaurusIndex,
    ) -> Result<(), ProofError> {
        self.thesaurus.register(language, Arc::new(index))
    }

    /// Looks up offline synonyms and antonyms for `word` using the thesaurus resolved for `language`.
    #[must_use]
    pub fn lookup_thesaurus(&self, word: &str, language: &LanguageTag) -> Option<ThesaurusEntry> {
        self.thesaurus.lookup(word, language)
    }

    /// Registers an extensible [`ProofRule`] to run alongside spellchecking, invalidating cached spans.
    pub fn register_rule(&mut self, rule: Box<dyn ProofRule>) {
        self.rules.push(rule);
        self.clear_cache();
    }

    /// Registers all 14 built-in grammar and style rules without duplicating rule IDs, invalidating cached spans.
    pub fn register_builtin_grammar_rules(&mut self) {
        let builtins: Vec<Box<dyn ProofRule>> = vec![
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
        let mut changed = false;
        for rule in builtins {
            if !self.rules.iter().any(|existing| existing.id() == rule.id()) {
                self.rules.push(rule);
                changed = true;
            }
        }
        if changed {
            self.clear_cache();
        }
    }

    /// Returns a shared reference to the active [`ProofRuleConfig`].
    #[must_use]
    pub const fn rule_config(&self) -> &ProofRuleConfig {
        &self.rule_config
    }

    /// Replaces the active [`ProofRuleConfig`] and invalidates cached spans when changed.
    pub fn set_rule_config(&mut self, config: ProofRuleConfig) {
        if self.rule_config != config {
            self.rule_config = config;
            self.clear_cache();
        }
    }

    /// Enables or disables a single rule identifier in [`ProofRuleConfig::disabled_rules`], clearing cache if changed.
    pub fn set_rule_enabled(&mut self, rule_id: &str, enabled: bool) {
        let trimmed = rule_id.trim();
        if trimmed.is_empty() {
            return;
        }
        let changed = if enabled {
            self.rule_config.disabled_rules.remove(trimmed)
        } else {
            self.rule_config.disabled_rules.insert(trimmed.to_owned())
        };
        if changed {
            self.clear_cache();
        }
    }

    /// Suppresses `rule_id` for the current session and clears cached spans when newly added.
    pub fn ignore_rule(&mut self, rule_id: &str) -> bool {
        let trimmed = rule_id.trim();
        if trimmed.is_empty() {
            return false;
        }
        let inserted = self.ignored_rules.insert(trimmed.to_owned());
        if inserted {
            self.clear_cache();
        }
        inserted
    }

    /// Returns the session-scoped set of ignored rule identifiers.
    #[must_use]
    pub const fn ignored_rules(&self) -> &BTreeSet<String> {
        &self.ignored_rules
    }

    /// Clears all session-scoped ignored rule identifiers and clears cached spans when non-empty.
    pub fn clear_ignored_rules(&mut self) {
        if !self.ignored_rules.is_empty() {
            self.ignored_rules.clear();
            self.clear_cache();
        }
    }

    /// Returns a shared reference to the active [`ComplianceConfig`].
    #[must_use]
    pub const fn compliance_config(&self) -> &ComplianceConfig {
        &self.compliance_config
    }

    /// Replaces the active [`ComplianceConfig`] and invalidates cached spans when changed.
    pub fn set_compliance_config(&mut self, config: ComplianceConfig) {
        if self.compliance_config != config {
            self.compliance_config = config;
            self.clear_cache();
        }
    }

    /// Ignores a specific compliance rule occurrence (`"Don't check this"`) for this session.
    pub fn ignore_compliance_occurrence(
        &mut self,
        paragraph_id: NodeId,
        rule_id: &str,
        occurrence_hash: u64,
    ) -> bool {
        let trimmed = rule_id.trim();
        if trimmed.is_empty() {
            return false;
        }
        if self.ignored_compliance_occurrences.len() >= MAX_IGNORED_COMPLIANCE_OCCURRENCES {
            let _ = self.ignored_compliance_occurrences.pop_first();
        }
        let inserted = self.ignored_compliance_occurrences.insert((
            paragraph_id,
            trimmed.to_owned(),
            occurrence_hash,
        ));
        if inserted {
            self.invalidate_paragraph(paragraph_id);
        }
        inserted
    }

    /// Returns the number of session-scoped ignored compliance occurrences.
    #[must_use]
    pub fn ignored_compliance_occurrence_count(&self) -> usize {
        self.ignored_compliance_occurrences.len()
    }

    /// Clears all session-scoped ignored compliance occurrences and invalidates cached spans.
    pub fn clear_ignored_compliance_occurrences(&mut self) {
        if !self.ignored_compliance_occurrences.is_empty() {
            self.ignored_compliance_occurrences.clear();
            self.clear_cache();
        }
    }

    /// Lists all active compliance rule packages sorted by BCP-47 language tag.
    #[must_use]
    pub fn list_compliance_packs(&self) -> Vec<CompliancePackInfo> {
        self.compliance_registry.list_packs()
    }

    /// Lists compliance rules (optionally filtered to `language`) with their active status.
    #[must_use]
    pub fn list_compliance_rules(
        &self,
        language: Option<&LanguageTag>,
    ) -> Vec<ComplianceRuleSummary> {
        self.compliance_registry
            .list_rules(&self.compliance_config, language)
    }

    /// Installs or replaces a user compliance package from JSON and invalidates cached spans.
    pub fn install_user_compliance_pack_json(
        &mut self,
        raw_json: &str,
    ) -> Result<CompliancePackInfo, ProofError> {
        let info = self.compliance_registry.install_user_pack_json(raw_json)?;
        self.clear_cache();
        Ok(info)
    }

    /// Removes a user-installed compliance override for `language` and clears cached spans.
    pub fn remove_user_compliance_pack(
        &mut self,
        language: &LanguageTag,
    ) -> Result<bool, ProofError> {
        let removed = self.compliance_registry.remove_user_pack(language)?;
        if removed {
            self.clear_cache();
        }
        Ok(removed)
    }

    /// Atomically loads `*.json` compliance packages from `dir` and invalidates cached spans if any loaded.
    pub fn load_user_compliance_packs_from_dir(
        &mut self,
        dir: &Path,
    ) -> Result<Vec<CompliancePackInfo>, ProofError> {
        let loaded = self.compliance_registry.load_user_packs_from_dir(dir)?;
        if !loaded.is_empty() {
            self.clear_cache();
        }
        Ok(loaded)
    }

    /// Resolves the active compliance pack language for `tag`, if any.
    #[must_use]
    pub fn resolve_compliance_pack_language(&self, tag: &LanguageTag) -> Option<&str> {
        self.compliance_registry
            .resolve(tag)
            .map(|p| p.language.as_str())
    }

    /// Returns a shared reference to the read-only managed [`CustomDictionary`].
    #[must_use]
    pub const fn managed_custom_dictionary(&self) -> &CustomDictionary {
        &self.managed_custom_dictionary
    }

    /// Replaces the read-only managed [`CustomDictionary`] and invalidates cached spans.
    pub fn set_managed_custom_dictionary(&mut self, dict: CustomDictionary) {
        self.managed_custom_dictionary = dict;
        self.clear_cache();
    }

    /// Returns a shared reference to the active [`CustomDictionary`].
    #[must_use]
    pub fn custom_dictionary(&self) -> &CustomDictionary {
        &self.custom_dictionary
    }

    /// Returns a mutable reference to the active [`CustomDictionary`] and invalidates cached spans.
    pub fn custom_dictionary_mut(&mut self) -> &mut CustomDictionary {
        self.clear_cache();
        &mut self.custom_dictionary
    }

    /// Adds `word` to the custom dictionary and clears cached spans if it was newly inserted.
    pub fn add_custom_word(&mut self, word: &str) -> bool {
        let added = self.custom_dictionary.add(word);
        if added {
            self.clear_cache();
        }
        added
    }

    /// Removes `word` from the custom dictionary and clears cached spans if it was present.
    pub fn remove_custom_word(&mut self, word: &str) -> bool {
        let removed = self.custom_dictionary.remove(word);
        if removed {
            self.clear_cache();
        }
        removed
    }

    /// Adds `word` to the session-scoped ignored words dictionary and clears cached spans if newly inserted.
    pub fn ignore_word(&mut self, word: &str) -> bool {
        let added = self.ignored_words.add(word);
        if added {
            self.clear_cache();
        }
        added
    }

    /// Returns a shared reference to the session-scoped ignored words [`CustomDictionary`].
    #[must_use]
    pub const fn ignored_words(&self) -> &CustomDictionary {
        &self.ignored_words
    }

    /// Returns a mutable reference to the session-scoped ignored words [`CustomDictionary`] and clears cached spans.
    pub fn ignored_words_mut(&mut self) -> &mut CustomDictionary {
        self.clear_cache();
        &mut self.ignored_words
    }

    /// Clears all session-scoped ignored words and clears cached spans when non-empty.
    pub fn clear_ignored_words(&mut self) {
        if !self.ignored_words.is_empty() {
            self.ignored_words.clear();
            self.clear_cache();
        }
    }

    /// Returns a shared reference to the active [`LanguageToolConfig`].
    #[must_use]
    pub const fn languagetool_config(&self) -> &LanguageToolConfig {
        &self.languagetool_config
    }

    /// Updates [`LanguageToolConfig`] after validating bounds and endpoint security rules.
    pub fn set_languagetool_config(
        &mut self,
        config: LanguageToolConfig,
    ) -> Result<(), ProofError> {
        config.validate()?;
        if config.enabled {
            validate_languagetool_endpoint(&config)?;
        }
        if self.languagetool_config != config {
            if self.languagetool_config.enabled && !config.enabled {
                self.languagetool_overlays.clear();
            }
            self.languagetool_config = config;
            self.clear_cache();
        }
        Ok(())
    }

    /// Stores a LanguageTool diagnostic overlay keyed by `(paragraph_id, content_hash)` and invalidates paragraph cache.
    pub fn set_languagetool_overlay(
        &mut self,
        paragraph_id: NodeId,
        content_hash: u64,
        spans: impl Into<Arc<[ProofSpan]>>,
    ) {
        let arc_spans: Arc<[ProofSpan]> = spans.into();
        if !self.languagetool_overlays.contains_key(&paragraph_id)
            && self.languagetool_overlays.len() >= MAX_PROOF_CACHE_ENTRIES
        {
            self.languagetool_overlays.pop_first();
        }
        self.languagetool_overlays
            .insert(paragraph_id, (content_hash, arc_spans));
        self.invalidate_paragraph(paragraph_id);
    }

    /// Clears all cached LanguageTool paragraph overlays and invalidates affected cached spans.
    pub fn clear_languagetool_overlays(&mut self) {
        if !self.languagetool_overlays.is_empty() {
            let affected: Vec<NodeId> = self.languagetool_overlays.keys().copied().collect();
            self.languagetool_overlays.clear();
            for id in affected {
                self.invalidate_paragraph(id);
            }
        }
    }

    /// Removes any cached proofing results associated with `paragraph_id`.
    pub fn invalidate_paragraph(&mut self, paragraph_id: NodeId) {
        if let Some(removed) = self.cache.remove(&paragraph_id) {
            self.cache_order.remove(&removed.stamp);
        }
    }

    /// Clears all cached paragraph proofing results and spelling suggestions.
    pub fn clear_cache(&mut self) {
        self.cache.clear();
        self.cache_order.clear();
        self.suggestion_cache.clear();
        self.next_cache_stamp = 0;
    }

    /// Computes up to `MAX_SUGGESTIONS_PER_WORD` spelling suggestions for `word` under `lang`,
    /// backed by a bounded per-dictionary cache.
    pub fn suggest_word(&mut self, word: &str, lang: &LanguageTag) -> Vec<String> {
        let Some((dict_key, _)) = self.resolve_dictionary_with_key(lang) else {
            return Vec::new();
        };
        let cache_key = (dict_key.to_owned(), word.to_owned());
        if let Some(cached) = self.suggestion_cache.get(&cache_key) {
            return cached.to_vec();
        }
        let mut suggestions = Vec::new();
        if let Some((_, dict)) = self.resolve_dictionary_with_key(lang) {
            dict.suggest(word, &mut suggestions);
        }
        suggestions.truncate(MAX_SUGGESTIONS_PER_WORD);
        if self.suggestion_cache.len() >= MAX_SUGGESTION_CACHE_ENTRIES {
            self.suggestion_cache.clear();
        }
        self.suggestion_cache
            .insert(cache_key, Arc::from(suggestions.as_slice()));
        suggestions
    }

    /// Checks a paragraph's runs, returning cached spans (including spelling suggestions)
    /// when `(paragraph_id, content_hash)` is clean.
    pub fn check_paragraph(
        &mut self,
        paragraph_id: NodeId,
        runs: &[ProofRunInput<'_>],
    ) -> Result<Arc<[ProofSpan]>, ProofError> {
        self.check_paragraph_with_mode(paragraph_id, runs, true)
    }

    /// Checks a paragraph's runs for squiggle diagnostics without eagerly computing
    /// expensive Hunspell edit-distance suggestions.
    pub fn check_paragraph_squiggles(
        &mut self,
        paragraph_id: NodeId,
        runs: &[ProofRunInput<'_>],
    ) -> Result<Arc<[ProofSpan]>, ProofError> {
        self.check_paragraph_with_mode(paragraph_id, runs, false)
    }

    fn check_paragraph_with_mode(
        &mut self,
        paragraph_id: NodeId,
        runs: &[ProofRunInput<'_>],
        include_suggestions: bool,
    ) -> Result<Arc<[ProofSpan]>, ProofError> {
        validate_paragraph_char_budget(runs)?;

        let content_hash = hash_runs(runs);
        if let Some(cached_spans) =
            self.get_cached_spans(paragraph_id, content_hash, include_suggestions)
        {
            return Ok(cached_spans);
        }

        let flattened = FlattenedParagraph::from_runs(runs);
        let mut spans = Vec::new();
        if self.rule_config.check_spelling {
            self.spellcheck_paragraph(paragraph_id, &flattened, &mut spans, include_suggestions);
        }
        self.run_rules(paragraph_id, runs, &mut spans);
        let mut compliance_spans = Vec::new();
        if self.compliance_config.enabled {
            self.compliance_registry.check_flattened_paragraph(
                paragraph_id,
                &flattened,
                &self.compliance_config,
                &self.ignored_compliance_occurrences,
                &mut compliance_spans,
            );
        }
        deduplicate_overlapped_legacy_spans(&mut spans, &compliance_spans);
        spans.extend(compliance_spans);
        self.merge_languagetool_overlay(paragraph_id, content_hash, &mut spans);

        spans.sort_by_key(|span| {
            (
                span.utf16_start,
                span.utf16_end,
                span.category,
                span.severity,
            )
        });
        spans.truncate(MAX_SPANS_PER_PARAGRAPH);

        let result: Arc<[ProofSpan]> = Arc::from(spans);
        self.store_cache_entry(
            paragraph_id,
            content_hash,
            Arc::clone(&result),
            include_suggestions,
        );
        Ok(result)
    }

    fn allocate_cache_stamp(&mut self) -> u64 {
        let stamp = self.next_cache_stamp;
        self.next_cache_stamp = self.next_cache_stamp.saturating_add(1);
        stamp
    }

    fn get_cached_spans(
        &mut self,
        paragraph_id: NodeId,
        content_hash: u64,
        require_suggestions: bool,
    ) -> Option<Arc<[ProofSpan]>> {
        let (old_stamp, spans) = {
            let entry = self.cache.get(&paragraph_id)?;
            if entry.content_hash != content_hash || (require_suggestions && !entry.has_suggestions)
            {
                return None;
            }
            (entry.stamp, Arc::clone(&entry.spans))
        };
        let new_stamp = self.allocate_cache_stamp();
        self.cache_order.remove(&old_stamp);
        self.cache_order.insert(new_stamp, paragraph_id);
        if let Some(entry) = self.cache.get_mut(&paragraph_id) {
            entry.stamp = new_stamp;
        }
        Some(spans)
    }

    fn store_cache_entry(
        &mut self,
        paragraph_id: NodeId,
        content_hash: u64,
        spans: Arc<[ProofSpan]>,
        has_suggestions: bool,
    ) {
        if MAX_PROOF_CACHE_ENTRIES == 0 {
            return;
        }
        if let Some(existing) = self.cache.get(&paragraph_id) {
            let old_stamp = existing.stamp;
            self.cache_order.remove(&old_stamp);
        } else {
            while self.cache.len() >= MAX_PROOF_CACHE_ENTRIES {
                let Some((_oldest_stamp, oldest_id)) = self.cache_order.pop_first() else {
                    break;
                };
                self.cache.remove(&oldest_id);
            }
        }
        let stamp = self.allocate_cache_stamp();
        self.cache.insert(
            paragraph_id,
            CachedProofEntry {
                content_hash,
                spans,
                has_suggestions,
                stamp,
            },
        );
        self.cache_order.insert(stamp, paragraph_id);
    }

    fn spellcheck_paragraph(
        &mut self,
        paragraph_id: NodeId,
        flattened: &FlattenedParagraph,
        spans: &mut Vec<ProofSpan>,
        include_suggestions: bool,
    ) {
        let mut idx = 0usize;
        let text = &flattened.text;

        while idx < text.len() && spans.len() < MAX_SPANS_PER_PARAGRAPH {
            let Some(rel_start) = text[idx..].find(|ch: char| !ch.is_whitespace()) else {
                break;
            };
            let chunk_start = idx + rel_start;
            let chunk_end = text[chunk_start..]
                .find(char::is_whitespace)
                .map_or(text.len(), |rel| chunk_start + rel);

            self.spellcheck_chunk(
                paragraph_id,
                flattened,
                (chunk_start, chunk_end),
                spans,
                include_suggestions,
            );
            idx = chunk_end;
        }
    }

    fn spellcheck_chunk(
        &mut self,
        paragraph_id: NodeId,
        flattened: &FlattenedParagraph,
        chunk_range: (usize, usize),
        spans: &mut Vec<ProofSpan>,
        include_suggestions: bool,
    ) {
        let (chunk_start, chunk_end) = chunk_range;
        let chunk = &flattened.text[chunk_start..chunk_end];
        let trimmed = chunk.trim_matches(is_wrapper_punctuation);
        if trimmed.is_empty() || should_skip_token(trimmed) {
            return;
        }

        for (rel_start, token) in chunk.split_word_bound_indices() {
            if spans.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            if !token.chars().any(char::is_alphabetic) || should_skip_token(token) {
                continue;
            }

            let word_start = chunk_start + rel_start;
            let word_end = word_start + token.len();
            if flattened.overlaps_no_proof(word_start..word_end) {
                continue;
            }
            if self.custom_dictionary.contains(token)
                || self.managed_custom_dictionary.contains(token)
                || self.ignored_words.contains(token)
            {
                continue;
            }

            let Some(lang) = flattened.language_at_byte(word_start) else {
                continue;
            };
            let Some((_, dict)) = self.resolve_dictionary_with_key(lang) else {
                continue;
            };
            if dict.check(token) || check_with_unbalanced_leading_glottal(chunk, rel_start, token, dict) {
                continue;
            }

            let suggestions = if include_suggestions {
                self.suggest_word(token, lang)
            } else {
                Vec::new()
            };

            spans.push(ProofSpan {
                paragraph_id,
                utf16_start: flattened.utf16_at_byte(word_start),
                utf16_end: flattened.utf16_at_byte(word_end),
                category: ProofCategory::Spelling,
                severity: ProofSeverity::Error,
                code: "spelling.unknown_word".to_owned(),
                message: format!("Unknown word \"{token}\""),
                suggestions,
                compliance: None,
            });
        }
    }

    fn resolve_dictionary_with_key(
        &self,
        tag: &LanguageTag,
    ) -> Option<(&str, &dyn DictionaryProvider)> {
        if let Some((k, exact)) = self.dictionaries.get_key_value(tag.as_str()) {
            return Some((k.as_str(), exact.as_ref()));
        }
        let primary = tag.language();
        if let Some((k, base)) = self.dictionaries.get_key_value(primary) {
            return Some((k.as_str(), base.as_ref()));
        }
        if primary == "en"
            && let Some((k, en_us)) = self.dictionaries.get_key_value("en-US")
        {
            return Some((k.as_str(), en_us.as_ref()));
        }
        let prefix = format!("{primary}-");
        self.dictionaries
            .iter()
            .find(|(key, _)| key.starts_with(&prefix))
            .map(|(k, provider)| (k.as_str(), provider.as_ref()))
    }

    fn is_rule_active(&self, rule: &dyn ProofRule) -> bool {
        let category_enabled = match rule.category() {
            ProofCategory::Spelling => self.rule_config.check_spelling,
            ProofCategory::Grammar => self.rule_config.check_grammar,
            ProofCategory::Style => self.rule_config.check_style,
            ProofCategory::Compliance => self.compliance_config.enabled,
        };
        if !category_enabled {
            return false;
        }
        let id = rule.id();
        !self.rule_config.disabled_rules.contains(id) && !self.ignored_rules.contains(id)
    }

    fn is_overlay_span_active(&self, span: &ProofSpan) -> bool {
        let category_enabled = match span.category {
            ProofCategory::Spelling => self.rule_config.check_spelling,
            ProofCategory::Grammar => self.rule_config.check_grammar,
            ProofCategory::Style => self.rule_config.check_style,
            ProofCategory::Compliance => self.compliance_config.enabled,
        };
        category_enabled
            && !self.rule_config.disabled_rules.contains(&span.code)
            && !self.ignored_rules.contains(&span.code)
    }

    fn merge_languagetool_overlay(
        &mut self,
        paragraph_id: NodeId,
        content_hash: u64,
        spans: &mut Vec<ProofSpan>,
    ) {
        let Some(&(overlay_hash, _)) = self.languagetool_overlays.get(&paragraph_id) else {
            return;
        };
        if overlay_hash != content_hash {
            self.languagetool_overlays.remove(&paragraph_id);
            return;
        }
        if let Some((_, overlay_spans)) = self.languagetool_overlays.get(&paragraph_id) {
            for span in overlay_spans.iter() {
                if self.is_overlay_span_active(span) {
                    spans.push(span.clone());
                }
            }
        }
    }

    fn run_rules(
        &self,
        paragraph_id: NodeId,
        runs: &[ProofRunInput<'_>],
        spans: &mut Vec<ProofSpan>,
    ) {
        for rule in &self.rules {
            if spans.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            if !self.is_rule_active(rule.as_ref()) {
                continue;
            }
            rule.check_paragraph(paragraph_id, runs, spans);
            if spans.len() > MAX_SPANS_PER_PARAGRAPH {
                spans.truncate(MAX_SPANS_PER_PARAGRAPH);
                break;
            }
        }
    }
}

fn deduplicate_overlapped_legacy_spans(spans: &mut Vec<ProofSpan>, compliance_spans: &[ProofSpan]) {
    if compliance_spans.is_empty() {
        return;
    }
    spans.retain(|sp| {
        if !matches!(
            sp.code.as_str(),
            "style.typography_quotes_dashes"
                | "grammar.multilingual_punctuation"
                | "style.punctuation_spacing"
                | "style.double_space"
                | "style.wordiness"
                | "style.passive_voice"
        ) {
            return true;
        }
        !compliance_spans
            .iter()
            .any(|c| c.utf16_start < sp.utf16_end && sp.utf16_start < c.utf16_end)
    });
}

fn validate_paragraph_char_budget(runs: &[ProofRunInput<'_>]) -> Result<(), ProofError> {
    let mut total_chars = 0usize;
    for run in runs {
        for _ in run.text.chars() {
            total_chars += 1;
            if total_chars > MAX_PROOF_PARAGRAPH_CHARS {
                return Err(ProofError::ResourceLimitExceeded(format!(
                    "paragraph character count exceeds MAX_PROOF_PARAGRAPH_CHARS ({MAX_PROOF_PARAGRAPH_CHARS})"
                )));
            }
        }
    }
    Ok(())
}

fn is_wrapper_punctuation(ch: char) -> bool {
    matches!(
        ch,
        '(' | ')'
            | '['
            | ']'
            | '{'
            | '}'
            | '<'
            | '>'
            | '"'
            | '\''
            | '“'
            | '”'
            | '‘'
            | '’'
            | ','
            | '.'
            | ';'
            | ':'
            | '!'
            | '?'
    )
}

fn check_with_unbalanced_leading_glottal(
    chunk: &str,
    rel_start: usize,
    token: &str,
    dict: &dyn DictionaryProvider,
) -> bool {
    let Some(prev) = chunk[..rel_start].chars().next_back() else {
        return false;
    };
    if !matches!(prev, '\'' | '’' | 'ʼ' | 'ꞌ') {
        return false;
    }
    let after = &chunk[rel_start + token.len()..];
    if after.starts_with(['\'', '’']) {
        return false;
    }
    let mut prefixed = String::with_capacity(prev.len_utf8() + token.len());
    prefixed.push(prev);
    prefixed.push_str(token);
    dict.check(&prefixed)
}

/// Computes the deterministic content hash used by [`ProofEngine`] for paragraph cache and LanguageTool overlays.
#[must_use]
pub fn hash_paragraph_runs(runs: &[ProofRunInput<'_>]) -> u64 {
    hash_runs(runs)
}

fn hash_runs(runs: &[ProofRunInput<'_>]) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;

    let mut hash = FNV_OFFSET;
    let feed_bytes = |h: &mut u64, bytes: &[u8]| {
        for &byte in bytes {
            *h ^= u64::from(byte);
            *h = h.wrapping_mul(FNV_PRIME);
        }
    };

    feed_bytes(&mut hash, &(runs.len() as u64).to_le_bytes());
    for run in runs {
        feed_bytes(&mut hash, &(run.text.len() as u64).to_le_bytes());
        feed_bytes(&mut hash, run.text.as_bytes());
        let tag = LanguageTag::from_ooxml(run.lang);
        feed_bytes(&mut hash, &(tag.as_str().len() as u64).to_le_bytes());
        feed_bytes(&mut hash, tag.as_str().as_bytes());
        feed_bytes(&mut hash, &[u8::from(run.no_proof)]);
    }

    hash
}

#[cfg(test)]
mod tests;
