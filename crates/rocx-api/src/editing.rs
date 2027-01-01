//! Typed document editing, formatting, styles, tables, proofing, and file I/O facades for [`crate::DocxClient`].

use std::path::{Path, PathBuf};

use rocx_commands::CommandOutcome;
use rocx_contracts::{
    ComplianceConfig, ComplianceDomain, CompliancePackInfo, DictionaryPackInfo,
    HyphenationSettings, LanguageToolConfig, NodeId, ProofRuleConfig, ThesaurusEntry,
};
use serde_json::{Map, Value, json};

use crate::client::DocxClient;
use crate::error::ApiError;
use crate::types::{
    ComplianceCheckReport, ComplianceConfigInfo, CompliancePackListEnvelope, ConvertFormat,
    DictionaryListEnvelope, ExportReport, GrammarConfigInfo, ParagraphAlign, ProofCheckEnvelope,
    ProofIssue, ReplaceParams, SaveReport, StyleEntry, StyleListEnvelope, ThesaurusLookupEnvelope,
};

impl DocxClient {
    /// Inserts `text` at the current caret or replaces the active selection (`edit.insertText`).
    pub fn insert_text(&mut self, text: &str) -> Result<CommandOutcome, ApiError> {
        self.execute_json("edit.insertText", json!({ "text": text }))
    }

    /// Splits the active paragraph at the caret (`edit.splitParagraph`).
    pub fn split_paragraph(&mut self) -> Result<CommandOutcome, ApiError> {
        self.execute_json("edit.splitParagraph", json!({}))
    }

    /// Inserts an explicit page break at the caret (`edit.insertPageBreak`).
    pub fn insert_page_break(&mut self) -> Result<CommandOutcome, ApiError> {
        self.execute_json("edit.insertPageBreak", json!({}))
    }

    /// Deletes the active selection or one grapheme backward (`edit.deleteBackward`).
    pub fn delete_backward(&mut self) -> Result<CommandOutcome, ApiError> {
        self.execute_json("edit.deleteBackward", json!({}))
    }

    /// Deletes the active selection or one grapheme forward (`edit.deleteForward`).
    pub fn delete_forward(&mut self) -> Result<CommandOutcome, ApiError> {
        self.execute_json("edit.deleteForward", json!({}))
    }

    /// Selects all paragraphs in the active story (`edit.selectAll`).
    pub fn select_all(&mut self) -> Result<CommandOutcome, ApiError> {
        self.execute_json("edit.selectAll", json!({}))
    }

    /// Replaces the selected match or next match matching `params` (`doc.replace`).
    pub fn replace(&mut self, params: &ReplaceParams) -> Result<CommandOutcome, ApiError> {
        let json_params = serde_json::to_value(params).map_err(|err| {
            ApiError::InvalidArgument(format!("failed to serialize replace parameters: {err}"))
        })?;
        self.execute_json("doc.replace", json_params)
    }

    /// Atomically replaces all matches matching `params` in one undo step (`doc.replaceAll`).
    pub fn replace_all(&mut self, params: &ReplaceParams) -> Result<CommandOutcome, ApiError> {
        self.execute_json(
            "doc.replaceAll",
            json!({
                "query": params.query,
                "replacement": params.replacement,
                "matchCase": params.match_case,
                "wholeWord": params.whole_word,
                "wrap": params.wrap,
            }),
        )
    }

    /// Undoes the most recent edit group (`edit.undo`).
    pub fn undo(&mut self) -> Result<CommandOutcome, ApiError> {
        self.execute_json("edit.undo", json!({}))
    }

    /// Redoes the most recently undone edit group (`edit.redo`).
    pub fn redo(&mut self) -> Result<CommandOutcome, ApiError> {
        self.execute_json("edit.redo", json!({}))
    }

    /// Sets or toggles bold character formatting on the selection (`text.bold`).
    pub fn set_bold(&mut self, value: Option<bool>) -> Result<CommandOutcome, ApiError> {
        self.execute_json("text.bold", toggle_bool_param(value))
    }

    /// Sets or toggles italic character formatting on the selection (`text.italic`).
    pub fn set_italic(&mut self, value: Option<bool>) -> Result<CommandOutcome, ApiError> {
        self.execute_json("text.italic", toggle_bool_param(value))
    }

    /// Sets or toggles underline character formatting on the selection (`text.underline`).
    pub fn set_underline(&mut self, value: Option<bool>) -> Result<CommandOutcome, ApiError> {
        self.execute_json("text.underline", toggle_bool_param(value))
    }

    /// Sets the run font family on the selection (`text.fontFamily`).
    pub fn set_font_family(&mut self, family: &str) -> Result<CommandOutcome, ApiError> {
        self.execute_json("text.fontFamily", json!({ "family": family }))
    }

    /// Sets the run font size in points (`1.0..=1638.0`) on the selection (`text.fontSize`).
    pub fn set_font_size(&mut self, size_pt: f64) -> Result<CommandOutcome, ApiError> {
        if !size_pt.is_finite() {
            return Err(ApiError::InvalidArgument(
                "font size must be a finite number in 1.0..=1638.0 pt".to_owned(),
            ));
        }
        self.execute_json("text.fontSize", json!({ "sizePt": size_pt }))
    }

    /// Sets the run text color (`RRGGBB`, `#RRGGBB`, or `"auto"`) on the selection (`text.color`).
    pub fn set_text_color(&mut self, color: &str) -> Result<CommandOutcome, ApiError> {
        self.execute_json("text.color", json!({ "color": color }))
    }

    /// Sets horizontal paragraph alignment on selected paragraphs (`paragraph.align`).
    pub fn set_alignment(&mut self, align: ParagraphAlign) -> Result<CommandOutcome, ApiError> {
        self.execute_json("paragraph.align", json!({ "align": align.as_str() }))
    }

    /// Applies a paragraph or character style by `style_id` (`style.apply`).
    pub fn apply_style(&mut self, style_id: &str) -> Result<CommandOutcome, ApiError> {
        self.execute_json("style.apply", json!({ "styleId": style_id }))
    }

    /// Lists style definitions available in `word/styles.xml` (`style.list`).
    pub fn list_styles(&mut self) -> Result<Vec<StyleEntry>, ApiError> {
        let envelope: StyleListEnvelope = self.execute_typed("style.list", json!({}))?;
        Ok(envelope.styles)
    }

    /// Inserts a `rows x cols` table after the active anchor block (`table.insert`).
    pub fn insert_table(&mut self, rows: u32, cols: u32) -> Result<CommandOutcome, ApiError> {
        self.execute_json("table.insert", json!({ "rows": rows, "cols": cols }))
    }

    /// Inserts a sanitized hyperlink over the selection or newly inserted `text`
    /// (`insert.hyperlink`).
    pub fn insert_hyperlink(
        &mut self,
        url: &str,
        text: Option<&str>,
    ) -> Result<CommandOutcome, ApiError> {
        let params = match text {
            Some(display) => json!({ "url": url, "text": display }),
            None => json!({ "url": url }),
        };
        self.execute_json("insert.hyperlink", params)
    }

    /// Runs document spelling, grammar, and style proofing (`proof.checkDocument`).
    pub fn check_spelling(&mut self) -> Result<Vec<ProofIssue>, ApiError> {
        let envelope: ProofCheckEnvelope = self.execute_typed("proof.checkDocument", json!({}))?;
        Ok(envelope.spans)
    }

    /// Lists all active bundled and user-installed dictionary packs (`proof.listDictionaries`).
    pub fn list_dictionaries(&mut self) -> Result<Vec<DictionaryPackInfo>, ApiError> {
        let envelope: DictionaryListEnvelope =
            self.execute_typed("proof.listDictionaries", json!({}))?;
        Ok(envelope.packs)
    }

    /// Returns active grammar/style rules, optional LanguageTool config, and built-in rule metadata
    /// (`proof.getGrammarConfig`).
    pub fn get_grammar_config(&mut self) -> Result<GrammarConfigInfo, ApiError> {
        self.execute_typed("proof.getGrammarConfig", json!({}))
    }

    /// Updates proofing category/rule toggles and optional LanguageTool settings
    /// (`proof.setGrammarConfig`).
    pub fn set_grammar_config(
        &mut self,
        config: &ProofRuleConfig,
        language_tool: Option<&LanguageToolConfig>,
    ) -> Result<CommandOutcome, ApiError> {
        let mut map = Map::new();
        map.insert("checkSpelling".to_owned(), json!(config.check_spelling));
        map.insert("checkGrammar".to_owned(), json!(config.check_grammar));
        map.insert("checkStyle".to_owned(), json!(config.check_style));
        map.insert("disabledRules".to_owned(), json!(config.disabled_rules));
        if let Some(lt) = language_tool {
            map.insert(
                "languageTool".to_owned(),
                json!({
                    "enabled": lt.enabled,
                    "endpoint": lt.endpoint,
                    "allowRemote": lt.allow_remote,
                    "timeoutMs": lt.timeout_ms,
                }),
            );
        }
        self.execute_json("proof.setGrammarConfig", Value::Object(map))
    }

    /// Returns the document's automatic hyphenation and word-spacing settings (`proof.getHyphenation`).
    pub fn get_hyphenation(&mut self) -> Result<HyphenationSettings, ApiError> {
        self.execute_typed("proof.getHyphenation", json!({}))
    }

    /// Atomically updates automatic hyphenation and justified word-spacing settings
    /// (`proof.setHyphenation`).
    pub fn set_hyphenation(
        &mut self,
        settings: &HyphenationSettings,
    ) -> Result<CommandOutcome, ApiError> {
        settings
            .validate()
            .map_err(|err| ApiError::InvalidArgument(err.to_string()))?;
        self.execute_json(
            "proof.setHyphenation",
            json!({
                "autoHyphenation": settings.auto_hyphenation,
                "hyphenateCaps": settings.hyphenate_caps,
                "hyphenationZoneTwips": settings.hyphenation_zone_twips,
                "consecutiveHyphenLimit": settings.consecutive_hyphen_limit,
                "minWordLength": settings.min_word_length,
                "minLeadingChars": settings.min_leading_chars,
                "minTrailingChars": settings.min_trailing_chars,
                "acrossPageRule": settings.across_page_rule.as_id_str(),
                "wordSpacing": {
                    "enabled": settings.word_spacing.enabled,
                    "minPct": settings.word_spacing.min_pct,
                    "desiredPct": settings.word_spacing.desired_pct,
                    "maxPct": settings.word_spacing.max_pct,
                },
            }),
        )
    }

    /// Looks up offline synonyms and antonyms for `word` (or the caret word when `None`) using
    /// `language` (or the caret run's `w:lang` when `None`) (`proof.thesaurusLookup`).
    pub fn thesaurus_lookup(
        &mut self,
        word: Option<&str>,
        language: Option<&str>,
    ) -> Result<Option<ThesaurusEntry>, ApiError> {
        let mut map = Map::new();
        if let Some(w) = word {
            map.insert("word".to_owned(), json!(w));
        }
        if let Some(lang) = language {
            map.insert("language".to_owned(), json!(lang));
        }
        let envelope: ThesaurusLookupEnvelope =
            self.execute_typed("proof.thesaurusLookup", Value::Object(map))?;
        Ok(envelope.entry)
    }

    /// Replaces the word at the caret or explicit `(paragraph_id, start, end)` span with
    /// `synonym`, preserving query casing in one undoable tracked-change-aware transaction
    /// (`proof.replaceWithSynonym`).
    pub fn replace_with_synonym(
        &mut self,
        synonym: &str,
        target: Option<(NodeId, u32, u32)>,
    ) -> Result<CommandOutcome, ApiError> {
        let mut map = Map::new();
        map.insert("synonym".to_owned(), json!(synonym));
        if let Some((pid, start, end)) = target {
            map.insert("paragraphId".to_owned(), json!(pid.0));
            map.insert("start".to_owned(), json!(start));
            map.insert("end".to_owned(), json!(end));
        }
        self.execute_json("proof.replaceWithSynonym", Value::Object(map))
    }

    /// Runs writing, orthography, and typography compliance verification (`proof.checkCompliance`).
    pub fn check_compliance(
        &mut self,
        domain: Option<ComplianceDomain>,
        language: Option<&str>,
    ) -> Result<ComplianceCheckReport, ApiError> {
        let mut map = Map::new();
        if let Some(d) = domain {
            map.insert("domain".to_owned(), json!(d.as_str()));
        }
        if let Some(lang) = language {
            map.insert("language".to_owned(), json!(lang));
        }
        self.execute_typed("proof.checkCompliance", Value::Object(map))
    }

    /// Returns compliance settings, installed packages, and rule catalog (`proof.getComplianceConfig`).
    pub fn get_compliance_config(
        &mut self,
        language: Option<&str>,
    ) -> Result<ComplianceConfigInfo, ApiError> {
        let mut map = Map::new();
        if let Some(lang) = language {
            map.insert("language".to_owned(), json!(lang));
        }
        self.execute_typed("proof.getComplianceConfig", Value::Object(map))
    }

    /// Updates compliance monitoring toggles and rule/pack override lists (`proof.setComplianceConfig`).
    pub fn set_compliance_config(
        &mut self,
        config: &ComplianceConfig,
    ) -> Result<CommandOutcome, ApiError> {
        self.execute_json(
            "proof.setComplianceConfig",
            json!({
                "enabled": config.enabled,
                "checkWriting": config.check_writing,
                "checkOrthography": config.check_orthography,
                "checkTypography": config.check_typography,
                "checkLayout": config.check_layout,
                "checkStructure": config.check_structure,
                "disabledRules": config.disabled_rules,
                "enabledRules": config.enabled_rules,
                "disabledPacks": config.disabled_packs,
                "enabledPacks": config.enabled_packs,
            }),
        )
    }

    /// Applies a compliance replacement at `(paragraph_id, start, end)` (`proof.applyComplianceFix`).
    pub fn apply_compliance_fix(
        &mut self,
        paragraph_id: NodeId,
        start: u32,
        end: u32,
        replacement: &str,
        expected_text: Option<&str>,
    ) -> Result<CommandOutcome, ApiError> {
        let mut map = Map::new();
        map.insert("paragraphId".to_owned(), json!(paragraph_id.0));
        map.insert("start".to_owned(), json!(start));
        map.insert("end".to_owned(), json!(end));
        map.insert("replacement".to_owned(), json!(replacement));
        if let Some(exp) = expected_text {
            map.insert("expectedText".to_owned(), json!(exp));
        }
        self.execute_json("proof.applyComplianceFix", Value::Object(map))
    }

    /// Applies a typed structured [`rocx_contracts::ComplianceFixAction`] (`proof.applyComplianceFix`).
    pub fn apply_compliance_fix_action(
        &mut self,
        paragraph_id: NodeId,
        start: u32,
        end: u32,
        action: &rocx_contracts::ComplianceFixAction,
        expected_text: Option<&str>,
    ) -> Result<CommandOutcome, ApiError> {
        let mut map = Map::new();
        map.insert("paragraphId".to_owned(), json!(paragraph_id.0));
        map.insert("start".to_owned(), json!(start));
        map.insert("end".to_owned(), json!(end));
        map.insert("fixAction".to_owned(), json!(action));
        if let Some(exp) = expected_text {
            map.insert("expectedText".to_owned(), json!(exp));
        }
        self.execute_json("proof.applyComplianceFix", Value::Object(map))
    }

    /// Suppresses one compliance rule occurrence (`"Don't check this"`) for this session
    /// (`proof.ignoreComplianceOccurrence`).
    pub fn ignore_compliance_occurrence(
        &mut self,
        paragraph_id: NodeId,
        rule_id: &str,
        occurrence_hash: u64,
    ) -> Result<CommandOutcome, ApiError> {
        self.execute_json(
            "proof.ignoreComplianceOccurrence",
            json!({
                "paragraphId": paragraph_id.0,
                "ruleId": rule_id,
                "occurrenceHash": occurrence_hash,
            }),
        )
    }

    /// Clears all session-ignored compliance occurrences (`proof.clearIgnoredComplianceOccurrences`).
    pub fn clear_ignored_compliance_occurrences(&mut self) -> Result<CommandOutcome, ApiError> {
        self.execute_json("proof.clearIgnoredComplianceOccurrences", json!({}))
    }

    /// Lists all active compliance rule packages (`proof.listCompliancePacks`).
    pub fn list_compliance_packs(&mut self) -> Result<Vec<CompliancePackInfo>, ApiError> {
        let envelope: CompliancePackListEnvelope =
            self.execute_typed("proof.listCompliancePacks", json!({}))?;
        Ok(envelope.packs)
    }

    /// Installs a user compliance rule package from a sandboxed JSON path (`proof.installCompliancePack`).
    pub fn install_compliance_pack(&mut self, path: &Path) -> Result<CommandOutcome, ApiError> {
        self.execute_json(
            "proof.installCompliancePack",
            json!({ "path": path.to_string_lossy() }),
        )
    }

    /// Removes a user compliance rule package by its pack identifier (`proof.removeCompliancePack`).
    pub fn remove_compliance_pack(&mut self, pack_id: &str) -> Result<CommandOutcome, ApiError> {
        self.execute_json("proof.removeCompliancePack", json!({ "packId": pack_id }))
    }

    /// Exports a compliance pack as pretty JSON, optionally writing atomically to `path`
    /// (`proof.exportCompliancePack`).
    pub fn export_compliance_pack(
        &mut self,
        pack_id: &str,
        path: Option<&Path>,
    ) -> Result<CommandOutcome, ApiError> {
        let mut map = Map::new();
        map.insert("packId".to_owned(), json!(pack_id));
        if let Some(p) = path {
            map.insert("path".to_owned(), json!(p.to_string_lossy()));
        }
        self.execute_json("proof.exportCompliancePack", Value::Object(map))
    }

    /// Validates a compliance pack JSON string without modifying active packs
    /// (`proof.validateCompliancePack`).
    pub fn validate_compliance_pack_json(
        &mut self,
        pack_json: &str,
        sample_text: Option<&str>,
        sample_language: Option<&str>,
    ) -> Result<CommandOutcome, ApiError> {
        let mut map = Map::new();
        map.insert("json".to_owned(), json!(pack_json));
        if let Some(text) = sample_text {
            map.insert("sampleText".to_owned(), json!(text));
        }
        if let Some(lang) = sample_language {
            map.insert("sampleLanguage".to_owned(), json!(lang));
        }
        self.execute_json("proof.validateCompliancePack", Value::Object(map))
    }

    /// Saves the document back to its bound native `.docx`/`.dotx`/`.md`/`.odt` path (`file.save`).
    pub fn save(&mut self) -> Result<PathBuf, ApiError> {
        Ok(self.save_with_report()?.path)
    }

    /// Saves the document back to its bound native `.docx`/`.dotx`/`.md`/`.odt` path (`file.save`)
    /// and returns synchronization metadata (`stripped_categories`, `synced_from_markdown`,
    /// `synced_from_odt`).
    pub fn save_with_report(&mut self) -> Result<SaveReport, ApiError> {
        self.execute_typed("file.save", json!({}))
    }

    /// Saves the document as `.docx` (or `.dotx`/`.md`/`.odt` inferred from `path` extension)
    /// inside the sandbox (`file.saveAs`).
    pub fn save_as(&mut self, path: &Path) -> Result<PathBuf, ApiError> {
        Ok(self.save_as_with_report(path)?.path)
    }

    /// Saves the document as `.docx` (or `.dotx`/`.md`/`.odt` inferred from `path` extension)
    /// inside the sandbox (`file.saveAs`) and returns synchronization metadata.
    pub fn save_as_with_report(&mut self, path: &Path) -> Result<SaveReport, ApiError> {
        let path_str = path_to_utf8(path)?;
        self.execute_typed("file.saveAs", json!({ "path": path_str }))
    }

    /// Non-destructively exports the document to `path` in `format` (or inferred from `path`)
    /// inside the sandbox (`file.export`).
    pub fn export_file(
        &mut self,
        path: &Path,
        format: Option<ConvertFormat>,
    ) -> Result<ExportReport, ApiError> {
        let path_str = path_to_utf8(path)?;
        let params = match format {
            Some(fmt) => json!({ "path": path_str, "format": fmt.as_str() }),
            None => json!({ "path": path_str }),
        };
        self.execute_typed("file.export", params)
    }
}

fn toggle_bool_param(value: Option<bool>) -> Value {
    match value {
        Some(v) => json!({ "value": v }),
        None => json!({}),
    }
}

pub(crate) fn path_to_utf8(path: &Path) -> Result<&str, ApiError> {
    path.to_str().ok_or_else(|| {
        ApiError::InvalidArgument(format!("path `{}` is not valid UTF-8", path.display()))
    })
}

#[cfg(test)]
mod tests;
