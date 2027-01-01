use super::{
    Arc, BTreeMap, BTreeSet, BuiltinProofRule, CachedProofEntry, ComplianceConfig,
    CompliancePackInfo, ComplianceRegistry, ComplianceRuleSummary, CustomDictionary,
    DictionaryPackInfo, DictionaryProvider, DictionaryRegistry, FlattenedParagraph, HashMap,
    HyphenatorRegistry, LanguageTag, LanguageToolConfig, LiangHyphenator,
    MAX_IGNORED_COMPLIANCE_OCCURRENCES, MAX_PROOF_CACHE_ENTRIES, MAX_SPANS_PER_PARAGRAPH,
    MAX_SUGGESTION_CACHE_ENTRIES, MAX_SUGGESTIONS_PER_WORD, NodeId, ParagraphRuleContext, Path,
    ProofCategory, ProofEngine, ProofError, ProofRule, ProofRuleConfig, ProofRunInput, ProofSpan,
    RegisteredRule, ThesaurusEntry, ThesaurusIndex, ThesaurusRegistry,
    validate_languagetool_endpoint,
};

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

    pub(super) fn empty_with_registries(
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

    pub(super) fn sync_dictionaries_from_registry(&mut self) {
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
        self.rules.push(RegisteredRule::Custom(rule));
        self.clear_cache();
    }

    /// Registers all 14 built-in grammar and style rules without duplicating rule IDs, invalidating cached spans.
    pub fn register_builtin_grammar_rules(&mut self) {
        let mut changed = false;
        for rule in BuiltinProofRule::ALL {
            if !self.rules.iter().any(|existing| existing.id() == rule.id()) {
                self.rules.push(RegisteredRule::Builtin(rule));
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

    /// Lists all active compliance rule packages sorted by `(language, id)`.
    #[must_use]
    pub fn list_compliance_packs(&self) -> Vec<CompliancePackInfo> {
        self.compliance_registry
            .list_packs_with_config(&self.compliance_config)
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

    /// Removes a user-installed compliance pack by its stable pack ID and clears cached spans.
    pub fn remove_user_compliance_pack_by_id(&mut self, pack_id: &str) -> Result<bool, ProofError> {
        let removed = self.compliance_registry.remove_user_pack_by_id(pack_id)?;
        if removed {
            self.clear_cache();
        }
        Ok(removed)
    }

    /// Replaces all read-only IT-managed compliance packs and clears cached spans.
    pub fn set_managed_compliance_packs(
        &mut self,
        packs: Vec<crate::compliance::schema::CompiledCompliancePack>,
    ) -> Result<(), ProofError> {
        self.compliance_registry.set_managed_packs(packs)?;
        self.clear_cache();
        Ok(())
    }

    /// Atomically loads read-only IT-managed compliance packs from `dir` and clears cached spans if any loaded.
    pub fn load_managed_compliance_packs_from_dir(
        &mut self,
        dir: &Path,
    ) -> Result<Vec<CompliancePackInfo>, ProofError> {
        let loaded = self.compliance_registry.load_managed_packs_from_dir(dir)?;
        if !loaded.is_empty() {
            self.clear_cache();
        }
        Ok(loaded)
    }

    /// Locks or unlocks read-only IT-managed compliance packs against user disable toggles.
    pub fn set_managed_compliance_locked(&mut self, locked: bool) {
        if self.compliance_registry.is_managed_locked() != locked {
            self.compliance_registry.set_managed_locked(locked);
            self.clear_cache();
        }
    }

    /// Returns whether IT-managed compliance packs are policy-locked.
    #[must_use]
    pub const fn is_managed_compliance_locked(&self) -> bool {
        self.compliance_registry.is_managed_locked()
    }

    /// Serializes a compliance pack identified by `pack_id` (or BCP-47 language) as pretty JSON.
    pub fn export_compliance_pack_json(&self, pack_id: &str) -> Result<String, ProofError> {
        self.compliance_registry.export_pack_json(pack_id)
    }

    /// Validates `raw_json` without mutating engine state, optionally running against `sample_text`.
    pub fn validate_compliance_pack_json(
        &self,
        raw_json: &str,
        sample_text: Option<&str>,
        sample_lang: Option<&LanguageTag>,
    ) -> Result<crate::compliance::schema::CompliancePackValidationReport, ProofError> {
        self.compliance_registry
            .validate_pack_json(raw_json, sample_text, sample_lang)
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
        let Some((dict_key, dict)) = self.resolve_dictionary_with_key(lang) else {
            return Vec::new();
        };
        let cache_key = (dict_key.to_owned(), word.to_owned());
        if let Some(cached) = self.suggestion_cache.get(&cache_key) {
            return cached.to_vec();
        }
        let mut suggestions = Vec::new();
        dict.suggest(word, &mut suggestions);
        suggestions.truncate(MAX_SUGGESTIONS_PER_WORD);
        if self.suggestion_cache.len() >= MAX_SUGGESTION_CACHE_ENTRIES {
            self.suggestion_cache.clear();
        }
        self.suggestion_cache
            .insert(cache_key, Arc::from(suggestions.as_slice()));
        suggestions
    }

    /// Runs Scope 3/4 document-level compliance auditing over `snapshot`.
    #[must_use]
    pub fn check_document_compliance(
        &self,
        snapshot: &crate::compliance::document::DocumentComplianceSnapshot,
    ) -> Vec<ProofSpan> {
        self.compliance_registry.check_document_compliance(
            snapshot,
            &self.compliance_config,
            &self.ignored_compliance_occurrences,
        )
    }

    /// Checks a paragraph's runs, returning cached spans (including spelling suggestions)
    /// when `(paragraph_id, content_hash)` is clean.
    pub fn check_paragraph(
        &mut self,
        paragraph_id: NodeId,
        runs: &[ProofRunInput<'_>],
    ) -> Result<Arc<[ProofSpan]>, ProofError> {
        let plain_hash = super::hash_runs(runs);
        self.check_paragraph_with_mode(paragraph_id, runs, &[], plain_hash, plain_hash, true)
    }

    /// Checks a paragraph's runs with resolved formatting snapshots for live Scope 2 rules.
    pub fn check_paragraph_styled(
        &mut self,
        paragraph_id: NodeId,
        runs: &[crate::language::StyledProofRunInput<'_>],
    ) -> Result<Arc<[ProofSpan]>, ProofError> {
        let plain: Vec<ProofRunInput<'_>> = runs.iter().map(|r| r.as_plain()).collect();
        let formats: Vec<Option<crate::language::RunFormatSnapshot<'_>>> =
            runs.iter().map(|r| r.format).collect();
        let cache_hash = super::hash_styled_runs(runs);
        let overlay_hash = super::hash_runs(&plain);
        self.check_paragraph_with_mode(
            paragraph_id,
            &plain,
            &formats,
            cache_hash,
            overlay_hash,
            true,
        )
    }

    /// Checks a paragraph's runs for squiggle diagnostics without eagerly computing
    /// expensive Hunspell edit-distance suggestions.
    pub fn check_paragraph_squiggles(
        &mut self,
        paragraph_id: NodeId,
        runs: &[ProofRunInput<'_>],
    ) -> Result<Arc<[ProofSpan]>, ProofError> {
        let plain_hash = super::hash_runs(runs);
        self.check_paragraph_with_mode(paragraph_id, runs, &[], plain_hash, plain_hash, false)
    }

    /// Checks a paragraph's styled runs for squiggle diagnostics without eagerly computing
    /// expensive Hunspell edit-distance suggestions.
    pub fn check_paragraph_squiggles_styled(
        &mut self,
        paragraph_id: NodeId,
        runs: &[crate::language::StyledProofRunInput<'_>],
    ) -> Result<Arc<[ProofSpan]>, ProofError> {
        let plain: Vec<ProofRunInput<'_>> = runs.iter().map(|r| r.as_plain()).collect();
        let formats: Vec<Option<crate::language::RunFormatSnapshot<'_>>> =
            runs.iter().map(|r| r.format).collect();
        let cache_hash = super::hash_styled_runs(runs);
        let overlay_hash = super::hash_runs(&plain);
        self.check_paragraph_with_mode(
            paragraph_id,
            &plain,
            &formats,
            cache_hash,
            overlay_hash,
            false,
        )
    }

    pub(super) fn allocate_cache_stamp(&mut self) -> u64 {
        let stamp = self.next_cache_stamp;
        self.next_cache_stamp = self.next_cache_stamp.saturating_add(1);
        stamp
    }

    pub(super) fn get_cached_spans(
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

    pub(super) fn store_cache_entry(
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

    pub(super) fn resolve_dictionary_with_key(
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
        self.dictionaries
            .iter()
            .find(|(key, _)| {
                key.strip_prefix(primary)
                    .is_some_and(|rest| rest.starts_with('-'))
            })
            .map(|(k, provider)| (k.as_str(), provider.as_ref()))
    }

    pub(super) fn is_rule_active(&self, rule: &RegisteredRule) -> bool {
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

    pub(super) fn is_overlay_span_active(&self, span: &ProofSpan) -> bool {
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

    pub(super) fn merge_languagetool_overlay(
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

    pub(super) fn run_rules(
        &self,
        paragraph_id: NodeId,
        runs: &[ProofRunInput<'_>],
        flattened: &FlattenedParagraph,
        spans: &mut Vec<ProofSpan>,
    ) {
        let mut ctx = ParagraphRuleContext::new(flattened);
        for rule in &self.rules {
            if spans.len() >= MAX_SPANS_PER_PARAGRAPH {
                break;
            }
            if !self.is_rule_active(rule) {
                continue;
            }
            match rule {
                RegisteredRule::Builtin(builtin) => builtin.check(paragraph_id, &mut ctx, spans),
                RegisteredRule::Custom(custom) => custom.check_paragraph(paragraph_id, runs, spans),
            }
            if spans.len() > MAX_SPANS_PER_PARAGRAPH {
                spans.truncate(MAX_SPANS_PER_PARAGRAPH);
                break;
            }
        }
    }
}
