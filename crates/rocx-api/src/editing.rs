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

    /// Updates compliance monitoring toggles and disabled rule IDs (`proof.setComplianceConfig`).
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
                "disabledRules": config.disabled_rules,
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
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_commands::{CommandError, PathSandbox};
    use rocx_contracts::ResourceLimits;
    use rocx_io::FormatId;
    use rocx_store::{OoxmlPackage, validate_package_invariants};

    use crate::{
        ApiConfig, ApiError, ConvertFormat, DocxClient, ParagraphAlign, ParagraphQueryOptions,
        ProofCategory, ProofSeverity, ReplaceParams, SetSelectionParams, TextQueryOptions,
    };

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rust_docx_api_editing_{prefix}_{}_{}",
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
    fn typed_editing_formatting_styles_tables_proofing_and_save_round_trip() {
        verify_convert_format_helpers();

        let temp = TempDirGuard::new("round_trip");
        let allowed_dir = temp.path().join("allowed");
        let outside_dir = temp.path().join("outside");
        std::fs::create_dir_all(&allowed_dir).expect("create allowed");
        std::fs::create_dir_all(&outside_dir).expect("create outside");

        let config = ApiConfig {
            sandbox: PathSandbox::confined(vec![allowed_dir.clone()], vec![allowed_dir.clone()]),
            ..ApiConfig::default()
        };
        let mut client = DocxClient::open_from_template(None, config).expect("normal doc");

        verify_styles_and_formatting(&mut client);
        verify_replace_undo_redo_and_proofing(&mut client);
        verify_breaks_links_tables_and_save_sandbox(&mut client, &allowed_dir, &outside_dir);
    }

    fn verify_convert_format_helpers() {
        assert_eq!(
            ConvertFormat::from_extension("docx"),
            Some(ConvertFormat::Docx)
        );
        assert_eq!(
            ConvertFormat::from_extension(".MD"),
            Some(ConvertFormat::Markdown)
        );
        assert_eq!(
            ConvertFormat::from_path(Path::new("out.pdf")),
            Some(ConvertFormat::Pdf)
        );
        assert_eq!(ConvertFormat::from_extension("exe"), None);
        assert_eq!(
            ConvertFormat::from_extension(".ODT"),
            Some(ConvertFormat::Odt)
        );
        assert_eq!(ConvertFormat::Markdown.to_format_id(), FormatId::Markdown);
        assert_eq!(ConvertFormat::Odt.to_format_id(), FormatId::Odt);
        assert_eq!(ConvertFormat::Odt.as_str(), "odt");
        assert_eq!(ConvertFormat::Pdf.as_str(), "pdf");
    }

    fn verify_styles_and_formatting(client: &mut DocxClient) {
        let styles = client.list_styles().expect("list_styles");
        assert!(styles.iter().any(|s| s.style_id == "Normal"));
        assert!(styles.iter().any(|s| s.style_id == "Heading1"));

        client.insert_text("Report TitleX").expect("insert title");
        client.delete_backward().expect("delete trailing X");
        client.apply_style("Heading1").expect("apply Heading1");
        client
            .set_alignment(ParagraphAlign::Center)
            .expect("center align");
        client
            .set_alignment(ParagraphAlign::Justify)
            .expect("justify align");
        client.split_paragraph().expect("split paragraph");
        client.apply_style("Normal").expect("apply Normal");

        client
            .insert_text("ZBody alpha alpha hte word")
            .expect("insert body");
        client
            .set_selection(SetSelectionParams::at_paragraph(1, 0))
            .expect("caret at start");
        client.delete_forward().expect("delete leading Z");

        client
            .set_selection(SetSelectionParams::range_in_paragraph(1, 0, 4))
            .expect("select Body");
        client.set_bold(Some(true)).expect("set_bold");
        client.set_italic(Some(true)).expect("set_italic");
        client.set_underline(Some(true)).expect("set_underline");
        client.set_font_family("Calibri").expect("set_font_family");
        client.set_font_size(14.0).expect("set_font_size");
        client.set_text_color("#1A2B3C").expect("set_text_color");

        let nan_err = client
            .set_font_size(f64::NAN)
            .expect_err("NaN font size must reject");
        assert!(matches!(nan_err, ApiError::InvalidArgument(_)));

        let paras = client
            .get_paragraphs(ParagraphQueryOptions {
                include_runs: true,
                ..ParagraphQueryOptions::default()
            })
            .expect("get_paragraphs");
        assert_eq!(paras.paragraphs[0].text, "Report Title");
        assert_eq!(paras.paragraphs[0].heading_level, Some(1));
        let body_run = &paras.paragraphs[1].runs.as_ref().expect("runs")[0];
        assert!(body_run.bold);
        assert!(body_run.italic);
        assert!(body_run.underline);
        assert_eq!(body_run.font_family.as_deref(), Some("Calibri"));
        assert!((body_run.font_size_pt - 14.0).abs() < 0.01);
        assert_eq!(body_run.color.as_deref(), Some("1A2B3C"));

        let toggled_bold = client.set_bold(None).expect("toggle bold off");
        assert_eq!(toggled_bold.data["active"], false);
        let toggled_italic = client.set_italic(None).expect("toggle italic off");
        assert_eq!(toggled_italic.data["active"], false);
        let toggled_underline = client.set_underline(None).expect("toggle underline off");
        assert_eq!(toggled_underline.data["active"], false);

        let bad_style = client
            .apply_style("MissingStyleId")
            .expect_err("unknown style must fail");
        assert!(matches!(
            bad_style,
            ApiError::Command(CommandError::BadRequest(_))
        ));
        client
            .set_alignment(ParagraphAlign::Left)
            .expect("left align");
        client
            .set_alignment(ParagraphAlign::Right)
            .expect("right align");
    }

    fn verify_replace_undo_redo_and_proofing(client: &mut DocxClient) {
        let miss_rep = client
            .replace(&ReplaceParams::new("never_matches", "x"))
            .expect("replace miss");
        assert!(!miss_rep.changed);

        let rep = client
            .replace(&ReplaceParams::new("word", "term"))
            .expect("replace one");
        assert!(rep.changed);
        let rep_all = client
            .replace_all(&ReplaceParams::new("alpha", "beta"))
            .expect("replace_all");
        assert!(rep_all.changed);
        let after_replace = client
            .get_text(TextQueryOptions::default())
            .expect("text after replace");
        assert!(after_replace.text.contains("Body beta beta hte term"));

        let undone = client.undo().expect("undo replace_all");
        assert!(undone.changed);
        let after_undo = client
            .get_text(TextQueryOptions::default())
            .expect("text after undo");
        assert!(after_undo.text.contains("Body alpha alpha hte term"));

        let redone = client.redo().expect("redo replace_all");
        assert!(redone.changed);
        let after_redo = client
            .get_text(TextQueryOptions::default())
            .expect("text after redo");
        assert!(after_redo.text.contains("Body beta beta hte term"));

        let issues = client.check_spelling().expect("check_spelling");
        assert!(issues.iter().any(|i| {
            i.category == ProofCategory::Spelling
                && i.severity == ProofSeverity::Error
                && i.suggestions.iter().any(|s| s == "the")
        }));
    }

    fn verify_breaks_links_tables_and_save_sandbox(
        client: &mut DocxClient,
        allowed_dir: &Path,
        outside_dir: &Path,
    ) {
        client
            .set_selection(SetSelectionParams::at_paragraph(1, 23))
            .expect("caret at end of body");
        client.insert_page_break().expect("insert_page_break");
        client
            .insert_hyperlink("https://example.org", Some("Example"))
            .expect("insert_hyperlink");
        client
            .set_selection(SetSelectionParams::range_in_paragraph(1, 0, 4))
            .expect("select Body for range hyperlink");
        client
            .insert_hyperlink("https://example.org/body", None)
            .expect("wrap selection in hyperlink");
        let bad_link = client
            .insert_hyperlink("javascript:alert(1)", Some("Evil"))
            .expect_err("javascript url must be rejected");
        assert!(matches!(
            bad_link,
            ApiError::Command(CommandError::Rejected(_))
        ));

        client.insert_table(2, 3).expect("insert_table");
        client.select_all().expect("select_all");
        assert!(!client.get_selection().expect("sel").is_collapsed);

        let untitled_err = client
            .save()
            .expect_err("untitled save must require save_as");
        assert!(matches!(
            untitled_err,
            ApiError::Command(CommandError::Rejected(_))
        ));

        let outside_docx = outside_dir.join("escape.docx");
        let escape_save = client
            .save_as(&outside_docx)
            .expect_err("sandbox must block outside save_as");
        assert!(matches!(
            escape_save,
            ApiError::Command(CommandError::SandboxViolation(_))
        ));
        let escape_export = client
            .export_file(
                &outside_dir.join("escape.md"),
                Some(ConvertFormat::Markdown),
            )
            .expect_err("sandbox must block outside export");
        assert!(matches!(
            escape_export,
            ApiError::Command(CommandError::SandboxViolation(_))
        ));

        let saved_docx = allowed_dir.join("out.docx");
        let written_path = client.save_as(&saved_docx).expect("save_as");
        assert!(written_path.exists());
        let saved_again = client.save().expect("save after save_as");
        assert_eq!(saved_again, written_path);

        let md_report = client
            .export_file(&allowed_dir.join("out.md"), None)
            .expect("export md");
        assert!(md_report.bytes > 0);
        assert!(md_report.path.exists());

        let odt_report = client
            .export_file(&allowed_dir.join("out.odt"), Some(ConvertFormat::Odt))
            .expect("export odt");
        assert!(odt_report.bytes > 0);
        assert!(odt_report.path.exists());

        let pdf_report = client
            .export_file(&allowed_dir.join("out.pdf"), Some(ConvertFormat::Pdf))
            .expect("export pdf");
        assert!(pdf_report.bytes > 0);
        assert!(pdf_report.path.exists());

        let mut odt_sync = DocxClient::new_blank(ApiConfig {
            sandbox: PathSandbox::confined(
                vec![allowed_dir.to_path_buf()],
                vec![allowed_dir.to_path_buf()],
            ),
            ..ApiConfig::default()
        })
        .expect("odt sync client");
        odt_sync.insert_text("Equation ").expect("insert");
        odt_sync
            .execute_json(
                "insert.equation",
                serde_json::json!({ "linearText": "a+b=c" }),
            )
            .expect("insert equation");
        let lossy_odt_path = allowed_dir.join("lossy_sync.odt");
        let save_rep = odt_sync
            .save_as_with_report(&lossy_odt_path)
            .expect("save_as_with_report odt");
        assert!(save_rep.synced_from_odt);
        assert!(!save_rep.synced_from_markdown);
        assert!(
            save_rep
                .stripped_categories
                .iter()
                .any(|c| c == "mathEquations")
        );
        let clean_rep = odt_sync.save_with_report().expect("clean save_with_report");
        assert!(!clean_rep.synced_from_odt);
        assert!(clean_rep.stripped_categories.is_empty());

        let disk_bytes = std::fs::read(&written_path).expect("read saved docx");
        let (pkg, _) =
            OoxmlPackage::from_bytes(&disk_bytes, &ResourceLimits::DEFAULT).expect("parse saved");
        validate_package_invariants(&pkg).expect("valid package invariants");
    }

    #[test]
    fn m19_api_client_proofing_hyphenation_and_thesaurus_facades() {
        use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
        use rocx_contracts::{
            CommandId, ComplianceConfig, ComplianceDomain, HyphenationAcrossPageRule,
            HyphenationSettings, LanguageToolConfig, ProofRuleConfig, WordSpacingControl,
        };

        let mut client = DocxClient::new_blank(ApiConfig::default()).expect("blank client");
        let mut session =
            EditorSession::new_blank(SessionConfig::default()).expect("blank session");

        let api_dicts = client.list_dictionaries().expect("list_dictionaries");
        let cmd_dicts = session
            .execute_command(CommandRequest::new(
                CommandId::new("proof.listDictionaries").unwrap(),
                serde_json::json!({}),
            ))
            .expect("session listDictionaries");
        assert_eq!(api_dicts.len(), 26);
        assert_eq!(
            serde_json::to_value(&api_dicts).unwrap(),
            cmd_dicts.data["packs"]
        );

        let gc_api = client.get_grammar_config().expect("get_grammar_config");
        let gc_cmd = session
            .execute_command(CommandRequest::new(
                CommandId::new("proof.getGrammarConfig").unwrap(),
                serde_json::json!({}),
            ))
            .expect("session getGrammarConfig");
        assert_eq!(gc_api.rules.len(), 14);
        assert_eq!(
            serde_json::to_value(&gc_api.config).unwrap(),
            gc_cmd.data["config"]
        );
        assert_eq!(
            serde_json::to_value(&gc_api.language_tool).unwrap(),
            gc_cmd.data["languageTool"]
        );

        let mut next_rule_cfg = ProofRuleConfig {
            check_style: false,
            ..gc_api.config
        };
        next_rule_cfg
            .disabled_rules
            .insert("grammar.article_an".to_owned());
        let lt_cfg = LanguageToolConfig {
            enabled: false,
            timeout_ms: 1_500,
            ..LanguageToolConfig::default()
        };
        client
            .set_grammar_config(&next_rule_cfg, Some(&lt_cfg))
            .expect("set_grammar_config");
        let gc_after = client
            .get_grammar_config()
            .expect("get_grammar_config after");
        assert_eq!(gc_after.config, next_rule_cfg);
        assert_eq!(gc_after.language_tool, lt_cfg);

        let hyph0 = client.get_hyphenation().expect("get_hyphenation");
        assert_eq!(hyph0, HyphenationSettings::default());
        let custom_hyph = HyphenationSettings {
            auto_hyphenation: true,
            hyphenate_caps: false,
            hyphenation_zone_twips: 420,
            consecutive_hyphen_limit: 3,
            min_word_length: 6,
            min_leading_chars: 3,
            min_trailing_chars: 2,
            across_page_rule: HyphenationAcrossPageRule::MoveLine,
            word_spacing: WordSpacingControl {
                enabled: true,
                min_pct: 75,
                desired_pct: 100,
                max_pct: 145,
            },
        };
        client
            .set_hyphenation(&custom_hyph)
            .expect("set_hyphenation");
        assert_eq!(
            client.get_hyphenation().expect("get_hyphenation after"),
            custom_hyph
        );

        client.insert_text("Happy day").expect("insert_text");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                serde_json::json!({ "text": "Happy day" }),
            ))
            .expect("session insertText");
        client
            .set_selection(SetSelectionParams::at_paragraph(0, 2))
            .expect("caret on Happy");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.setSelection").unwrap(),
                serde_json::json!({ "paragraphIndex": 0, "anchorOffset": 2 }),
            ))
            .expect("session caret on Happy");

        let api_th = client
            .thesaurus_lookup(None, None)
            .expect("thesaurus_lookup")
            .expect("Happy entry present");
        let cmd_th = session
            .execute_command(CommandRequest::new(
                CommandId::new("proof.thesaurusLookup").unwrap(),
                serde_json::json!({}),
            ))
            .expect("session thesaurusLookup");
        assert_eq!(serde_json::to_value(&api_th).unwrap(), cmd_th.data["entry"]);

        let syn = api_th.senses[0].synonyms[0].clone();
        client
            .replace_with_synonym(&syn.to_lowercase(), None)
            .expect("replace_with_synonym");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("proof.replaceWithSynonym").unwrap(),
                serde_json::json!({ "synonym": syn.to_lowercase() }),
            ))
            .expect("session replaceWithSynonym");
        let text_api = client.get_text(TextQueryOptions::default()).unwrap().text;
        let text_cmd = session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.getText").unwrap(),
                serde_json::json!({}),
            ))
            .unwrap()
            .data["text"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(text_api, text_cmd);
        assert!(text_api.starts_with(&syn));

        let bad_hyph = HyphenationSettings {
            hyphenation_zone_twips: 99_999,
            ..HyphenationSettings::default()
        };
        assert!(matches!(
            client.set_hyphenation(&bad_hyph),
            Err(ApiError::InvalidArgument(_))
        ));
        assert!(
            client
                .thesaurus_lookup(Some("zzzznotaword"), Some("en-US"))
                .expect("missing word returns None")
                .is_none()
        );
        let fast = client
            .thesaurus_lookup(Some("fast"), Some("en-US"))
            .expect("explicit lookup")
            .expect("fast entry");
        assert!(!fast.senses.is_empty());
        let first_pid = client
            .get_paragraphs(ParagraphQueryOptions::default())
            .unwrap()
            .paragraphs[0]
            .node_id;
        let syn_len = syn.encode_utf16().count() as u32;
        client
            .replace_with_synonym("joyful", Some((first_pid, 0, syn_len)))
            .expect("explicit span replace_with_synonym");
        assert!(
            client
                .get_text(TextQueryOptions::default())
                .unwrap()
                .text
                .starts_with("Joyful")
        );

        let mut comp_client = DocxClient::new_blank(ApiConfig::default()).expect("blank");
        comp_client
            .insert_text("The colour--is due to the fact that it fails.")
            .expect("insert compliance text");
        let comp_report = comp_client
            .check_compliance(None, None)
            .expect("check_compliance");
        assert!(comp_report.summary.total >= 3);
        assert_eq!(
            comp_client.list_compliance_packs().expect("packs").len(),
            18
        );
        let cfg_info = comp_client
            .get_compliance_config(Some("en-US"))
            .expect("get_compliance_config");
        assert!(cfg_info.config.enabled);

        let colour = comp_report
            .issues
            .iter()
            .find(|i| i.rule_id == "compliance.en-US.orthography.colour_to_color")
            .expect("colour issue");
        comp_client
            .apply_compliance_fix(
                colour.paragraph_id,
                colour.utf16_start,
                colour.utf16_end,
                "color",
                Some("colour"),
            )
            .expect("apply_compliance_fix");
        let after_fix = comp_client.check_compliance(None, None).expect("after fix");
        assert!(!after_fix.issues.iter().any(|i| i.rule_id == colour.rule_id));

        let writing = after_fix
            .issues
            .iter()
            .find(|i| i.domain == ComplianceDomain::Writing)
            .expect("writing issue");
        comp_client
            .ignore_compliance_occurrence(
                writing.paragraph_id,
                &writing.rule_id,
                writing.occurrence_hash,
            )
            .expect("ignore occurrence");
        let after_ignore = comp_client
            .check_compliance(None, None)
            .expect("after ignore");
        assert!(
            !after_ignore
                .issues
                .iter()
                .any(|i| i.rule_id == writing.rule_id)
        );

        comp_client
            .clear_ignored_compliance_occurrences()
            .expect("clear ignored");
        let after_clear = comp_client
            .check_compliance(None, None)
            .expect("after clear");
        assert!(
            after_clear
                .issues
                .iter()
                .any(|i| i.rule_id == writing.rule_id)
        );

        let mut next_comp_cfg = cfg_info.config.clone();
        next_comp_cfg.check_writing = false;
        comp_client
            .set_compliance_config(&next_comp_cfg)
            .expect("set_compliance_config");
        let after_disable_writing = comp_client
            .check_compliance(None, None)
            .expect("after disable writing");
        assert!(
            !after_disable_writing
                .issues
                .iter()
                .any(|i| i.domain == ComplianceDomain::Writing)
        );
        comp_client
            .set_compliance_config(&ComplianceConfig::default())
            .expect("restore compliance config");
    }
}
