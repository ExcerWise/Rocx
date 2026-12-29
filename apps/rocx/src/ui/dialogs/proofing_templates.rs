//! Spelling & Grammar walkthrough, Thesaurus, Hyphenation, Proofing Language, Templates, Dirty-Close, Recovery, and About dialogs.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, FontWeight, ImageSource, IntoElement as _, ObjectFit,
    ParentElement as _, SharedString, Styled as _, StyledImage as _, WeakEntity, Window, div, img,
    px,
};
use rocx_commands::sandbox::read_sandboxed_regular_file;
use rocx_commands::{CommandRequest, EditorSession, PathSandbox};
use rocx_contracts::{
    CommandId, HyphenationAcrossPageRule, HyphenationSettings, NodeId, TemplateTargetPolicy,
    ThesaurusEntry, WordSpacingControl,
};
use rocx_i18n::{Catalog, catalog};
use rocx_proof::{LanguageTag, ProofCategory, ProofSeverity, builtin_rule_metadata};
use rocx_store::ops::find_element_in_part;
use rocx_store::{
    AttachedTemplateStatus, inspect_attached_template, open_template_for_editing,
    project_final_paragraph_text, read_hyphenation_settings,
};
use serde_json::{Value, json};

use crate::branding::{render_brand_logo, should_use_dark_branding};
use crate::measurement::{
    LengthUnit, MeasurementSystem, eval_integer_usize, eval_length_pt, eval_percent, format_length,
    format_percent,
};
use crate::native_io::{FileDialogKind, confined_templates_dir, open_folder_in_file_manager};
use crate::profile::{
    ProfilePaths, add_and_save_custom_word, resolve_template_language_folder_exact,
};
use crate::state::{
    ActiveDialog, MarkdownSaveMode, OdtSaveMode, PendingMarkdownSave, PendingOdtSave,
};
use crate::ui::AppWorkspaceView;
use crate::ui::ribbon::backstage_update_template_payload;
use crate::ui::slot_widgets::lucide_15_icon;
use crate::ui::status_bar::resolve_caret_formatting;

use super::steppers_previews::{NumericStepperConfig, StepperValueKind, render_numeric_stepper};
use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, apply_and_close_dialog, close_active_modal, cmd_req,
    confirm_and_close_dialog, dialog_footer_close_only, dialog_footer_ok_cancel,
    dropdown_presets_with_custom, error_banner, fmt_key, form_grid_pair, form_row, info_banner,
    input_control, input_control_full_width, open_templates_import_picker, option_pill,
    option_pill_with_icon, render_checkbox_line, render_dropdown_index_selector,
    render_radio_selector, scrollable_dialog_body, section_heading,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpellingSpanItem {
    pub paragraph_id: u64,
    pub start: usize,
    pub end: usize,
    pub word: String,
    pub suggestions: Vec<String>,
    pub category: ProofCategory,
    pub severity: ProofSeverity,
    pub rule_code: String,
    pub explanation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SpellingDialogState {
    pub spans: Vec<SpellingSpanItem>,
    pub current_index: usize,
    pub replacement_text: String,
    pub status_message: Option<String>,
    pub error_message: Option<String>,
    pub ignored_once_keys: BTreeSet<(u64, usize, usize, String)>,
    pub languagetool_enabled: bool,
}

impl SpellingDialogState {
    #[must_use]
    pub fn from_session(session: &mut EditorSession) -> Self {
        let mut out = Self::default();
        out.refresh_spans(session);
        out
    }

    pub fn refresh_spans(&mut self, session: &mut EditorSession) {
        self.languagetool_enabled = session.proof().languagetool_config().enabled;
        let Ok(cmd_id) = CommandId::new("proof.checkDocument") else {
            return;
        };
        let Ok(out) = session.execute_command(CommandRequest::new(cmd_id, json!({}))) else {
            return;
        };
        self.spans = out
            .data
            .get("spans")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| parse_proof_span_item(session, v))
                    .filter(|sp| {
                        !self.ignored_once_keys.contains(&(
                            sp.paragraph_id,
                            sp.start,
                            sp.end,
                            sp.rule_code.clone(),
                        ))
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if self.current_index >= self.spans.len() {
            self.current_index = 0;
        }
        self.sync_replacement_from_current();
    }

    #[must_use]
    pub fn current_span(&self) -> Option<&SpellingSpanItem> {
        self.spans.get(self.current_index)
    }

    pub fn sync_replacement_from_current(&mut self) {
        self.replacement_text = self
            .current_span()
            .and_then(|s| {
                s.suggestions
                    .first()
                    .cloned()
                    .or_else(|| Some(s.word.clone()))
            })
            .unwrap_or_default();
    }

    pub fn change_current(&mut self, session: &mut EditorSession) -> Result<(), String> {
        let Some(span) = self.current_span().cloned() else {
            return Ok(());
        };
        let req = cmd_req(
            "proof.replaceMisspelling",
            json!({
                "paragraphId": span.paragraph_id,
                "start": span.start,
                "end": span.end,
                "replacement": self.replacement_text,
            }),
        );
        session.execute_command(req).map_err(|e| e.to_string())?;
        self.ignored_once_keys
            .retain(|(pid, _, _, _)| *pid != span.paragraph_id);
        self.error_message = None;
        self.refresh_spans(session);
        Ok(())
    }

    /// Skips only the active diagnostic occurrence during this walkthrough session.
    pub fn ignore_once(&mut self) {
        let Some(span) = self.current_span().cloned() else {
            return;
        };
        self.ignored_once_keys
            .insert((span.paragraph_id, span.start, span.end, span.rule_code));
        self.spans.remove(self.current_index);
        if self.current_index >= self.spans.len() {
            self.current_index = 0;
        }
        self.error_message = None;
        self.sync_replacement_from_current();
    }

    pub fn ignore_current(&mut self, session: &mut EditorSession) -> Result<(), String> {
        let Some(span) = self.current_span().cloned() else {
            return Ok(());
        };
        if span.category != ProofCategory::Spelling {
            self.ignore_once();
            return Ok(());
        }
        session
            .execute_command(cmd_req("proof.ignoreWord", json!({ "word": span.word })))
            .map_err(|e| e.to_string())?;
        self.error_message = None;
        self.refresh_spans(session);
        Ok(())
    }

    /// Disables the active grammar or style rule for the session via `proof.ignoreRule`.
    pub fn disable_current_rule(&mut self, session: &mut EditorSession) -> Result<(), String> {
        let Some(span) = self.current_span().cloned() else {
            return Ok(());
        };
        if span.rule_code.trim().is_empty() {
            return Ok(());
        }
        session
            .execute_command(cmd_req(
                "proof.ignoreRule",
                json!({ "ruleId": span.rule_code }),
            ))
            .map_err(|e| e.to_string())?;
        self.error_message = None;
        self.refresh_spans(session);
        Ok(())
    }

    /// Invokes optional LanguageTool checking on the active diagnostic's paragraph (or caret paragraph).
    pub fn check_current_with_languagetool(
        &mut self,
        session: &mut EditorSession,
    ) -> Result<(), String> {
        let params = match self.current_span() {
            Some(span) => json!({ "paragraphId": span.paragraph_id }),
            None => json!({}),
        };
        let out = session
            .execute_command(cmd_req("proof.checkLanguageTool", params))
            .map_err(|e| e.to_string())?;
        self.error_message = None;
        if let Some(reason) = out.data["degradedReason"].as_str()
            && !reason.trim().is_empty()
        {
            self.status_message = Some(reason.to_owned());
        } else {
            self.status_message = None;
        }
        self.refresh_spans(session);
        Ok(())
    }

    pub fn add_current_to_dictionary(
        &mut self,
        profile: &ProfilePaths,
        session: &mut EditorSession,
        cat: &Catalog,
    ) -> Result<(), String> {
        let Some(span) = self.current_span().cloned() else {
            return Ok(());
        };
        let saved =
            add_and_save_custom_word(profile, &span.word, session).map_err(|e| e.to_string())?;
        self.error_message = None;
        self.status_message = Some(fmt_key(
            cat,
            "proofing.customWordSaved",
            &[("word", &saved)],
        ));
        self.refresh_spans(session);
        Ok(())
    }
}

/// Modal state backing [`ActiveDialog::Thesaurus`] (`Ctrl+F7`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ThesaurusDialogState {
    pub query_text: String,
    pub active_word: String,
    pub language: String,
    pub entry: Option<ThesaurusEntry>,
    pub selected_synonym: Option<String>,
    pub history: Vec<String>,
    pub target_paragraph_id: Option<u64>,
    pub target_start: Option<usize>,
    pub target_end: Option<usize>,
    pub has_target_word: bool,
    pub validation_error: Option<String>,
}

impl ThesaurusDialogState {
    /// Initializes thesaurus state from the active caret word/selection in `session`.
    #[must_use]
    pub fn from_session(session: &mut EditorSession) -> Self {
        let mut st = Self::default();
        if let Ok(cmd) = CommandId::new("proof.thesaurusLookup")
            && let Ok(out) = session.execute_command(CommandRequest::new(cmd, json!({})))
        {
            st.has_target_word = true;
            st.apply_lookup_response(&out.data);
        } else {
            let caret = resolve_caret_formatting(session);
            st.language = caret.proofing_lang.unwrap_or_else(|| "en-US".to_owned());
        }
        st
    }

    fn apply_lookup_response(&mut self, data: &Value) {
        let query = data["query"].as_str().unwrap_or("").to_owned();
        let lang = data["language"].as_str().unwrap_or("en-US").to_owned();
        let entry: Option<ThesaurusEntry> =
            serde_json::from_value(data["entry"].clone()).ok().flatten();
        self.query_text = query.clone();
        self.active_word = query;
        self.language = lang;
        self.entry = entry;
        self.selected_synonym = None;
        self.validation_error = None;
    }

    /// Looks up `word` in the offline thesaurus, optionally pushing the prior term onto `history`.
    pub fn lookup_word(
        &mut self,
        session: &mut EditorSession,
        word: &str,
        push_history: bool,
        cat: &Catalog,
    ) -> Result<(), String> {
        let trimmed = word.trim();
        if trimmed.is_empty() {
            let err = cat.translate("dialogs.thesaurus.enterWord");
            self.validation_error = Some(err.clone());
            return Err(err);
        }
        if push_history
            && !self.active_word.trim().is_empty()
            && !self.active_word.eq_ignore_ascii_case(trimmed)
        {
            if self.history.len() >= 32 {
                self.history.remove(0);
            }
            self.history.push(self.active_word.clone());
        }
        let out = session
            .execute_command(cmd_req("proof.thesaurusLookup", json!({ "word": trimmed })))
            .map_err(|e| e.to_string())?;
        self.apply_lookup_response(&out.data);
        Ok(())
    }

    /// Drills down into `word`, recording the previous term in `history` and selecting `word`.
    pub fn drill_down(
        &mut self,
        session: &mut EditorSession,
        word: &str,
        cat: &Catalog,
    ) -> Result<(), String> {
        self.lookup_word(session, word, true, cat)?;
        self.selected_synonym = Some(word.trim().to_owned());
        Ok(())
    }

    /// Steps back to the previous headword in `history`.
    pub fn go_back(&mut self, session: &mut EditorSession, cat: &Catalog) -> Result<(), String> {
        let Some(prev) = self.history.pop() else {
            return Ok(());
        };
        self.lookup_word(session, &prev, false, cat)
    }

    /// Selects `term` as the replacement synonym candidate.
    pub fn select_term(&mut self, term: &str) {
        self.selected_synonym = Some(term.to_owned());
        self.validation_error = None;
    }

    /// Builds `proof.replaceWithSynonym` replacing the target document word with the selected synonym.
    pub fn to_replace_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        if !self.has_target_word {
            return Err(cat.translate("proofing.selectTextForLanguage"));
        }
        let Some(syn) = self
            .selected_synonym
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Err(cat.translate("dialogs.thesaurus.selectSynonym"));
        };
        let mut params = serde_json::Map::new();
        params.insert("synonym".to_owned(), json!(syn));
        if let (Some(pid), Some(start), Some(end)) =
            (self.target_paragraph_id, self.target_start, self.target_end)
        {
            params.insert("paragraphId".to_owned(), json!(pid));
            params.insert("start".to_owned(), json!(start));
            params.insert("end".to_owned(), json!(end));
        }
        Ok(cmd_req("proof.replaceWithSynonym", Value::Object(params)))
    }
}

/// Modal state backing [`ActiveDialog::Hyphenation`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HyphenationDialogState {
    pub auto_hyphenation: bool,
    pub hyphenate_caps: bool,
    pub zone_pt_text: String,
    pub consecutive_limit_text: String,
    pub min_word_length_text: String,
    pub min_leading_chars_text: String,
    pub min_trailing_chars_text: String,
    pub across_page_rule: HyphenationAcrossPageRule,
    pub word_spacing_enabled: bool,
    pub word_spacing_min_text: String,
    pub word_spacing_desired_text: String,
    pub word_spacing_max_text: String,
    pub validation_error: Option<String>,
}

impl Default for HyphenationDialogState {
    fn default() -> Self {
        Self::from_settings(HyphenationSettings::default())
    }
}

impl HyphenationDialogState {
    /// Constructs dialog state from canonical [`HyphenationSettings`].
    #[must_use]
    pub fn from_settings(s: HyphenationSettings) -> Self {
        Self {
            auto_hyphenation: s.auto_hyphenation,
            hyphenate_caps: s.hyphenate_caps,
            zone_pt_text: format_length(f64::from(s.hyphenation_zone_twips) / 20.0, LengthUnit::Pt),
            consecutive_limit_text: s.consecutive_hyphen_limit.to_string(),
            min_word_length_text: s.min_word_length.to_string(),
            min_leading_chars_text: s.min_leading_chars.to_string(),
            min_trailing_chars_text: s.min_trailing_chars.to_string(),
            across_page_rule: s.across_page_rule,
            word_spacing_enabled: s.word_spacing.enabled,
            word_spacing_min_text: format_percent(f64::from(s.word_spacing.min_pct)),
            word_spacing_desired_text: format_percent(f64::from(s.word_spacing.desired_pct)),
            word_spacing_max_text: format_percent(f64::from(s.word_spacing.max_pct)),
            validation_error: None,
        }
    }

    /// Loads document-level hyphenation & word-spacing settings from `session`.
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        Self::from_settings(read_hyphenation_settings(session.package()))
    }

    /// Parses and validates all fields into canonical [`HyphenationSettings`].
    pub fn validate_and_settings(&self, cat: &Catalog) -> Result<HyphenationSettings, String> {
        let zone_pt = eval_length_pt(&self.zone_pt_text, LengthUnit::Pt)
            .map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
        if !zone_pt.is_finite() || zone_pt < 0.0 || zone_pt > 720.0 {
            return Err(fmt_key(
                cat,
                "dialogs.validation.outOfRange",
                &[("min", "0 pt"), ("max", "720 pt")],
            ));
        }
        let zone_twips = (zone_pt * 20.0).round() as u32;
        let consecutive_hyphen_limit = parse_bounded_u16(
            &self.consecutive_limit_text,
            0,
            HyphenationSettings::MAX_CONSECUTIVE_LIMIT,
            cat,
        )?;
        let min_word_length = parse_bounded_u8(
            &self.min_word_length_text,
            HyphenationSettings::MIN_WORD_LENGTH,
            HyphenationSettings::MAX_WORD_LENGTH,
            cat,
        )?;
        let min_leading_chars = parse_bounded_u8(
            &self.min_leading_chars_text,
            HyphenationSettings::MIN_EDGE_CHARS,
            HyphenationSettings::MAX_EDGE_CHARS,
            cat,
        )?;
        let min_trailing_chars = parse_bounded_u8(
            &self.min_trailing_chars_text,
            HyphenationSettings::MIN_EDGE_CHARS,
            HyphenationSettings::MAX_EDGE_CHARS,
            cat,
        )?;
        let min_pct = parse_bounded_pct_u16(
            &self.word_spacing_min_text,
            WordSpacingControl::MIN_PCT_LOWER,
            WordSpacingControl::MIN_PCT_UPPER,
            cat,
        )?;
        let desired_pct = parse_bounded_pct_u16(
            &self.word_spacing_desired_text,
            WordSpacingControl::MIN_PCT_LOWER,
            WordSpacingControl::DESIRED_PCT_UPPER,
            cat,
        )?;
        let max_pct = parse_bounded_pct_u16(
            &self.word_spacing_max_text,
            WordSpacingControl::MAX_PCT_LOWER,
            WordSpacingControl::MAX_PCT_UPPER,
            cat,
        )?;
        let settings = HyphenationSettings {
            auto_hyphenation: self.auto_hyphenation,
            hyphenate_caps: self.hyphenate_caps,
            hyphenation_zone_twips: zone_twips,
            consecutive_hyphen_limit,
            min_word_length,
            min_leading_chars,
            min_trailing_chars,
            across_page_rule: self.across_page_rule,
            word_spacing: WordSpacingControl {
                enabled: self.word_spacing_enabled,
                min_pct,
                desired_pct,
                max_pct,
            },
        };
        settings.validate().map_err(|e| e.to_string())?;
        Ok(settings)
    }

    /// Validates all hyphenation fields and emits `proof.setHyphenation`.
    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let s = self.validate_and_settings(cat)?;
        Ok(cmd_req(
            "proof.setHyphenation",
            json!({
                "autoHyphenation": s.auto_hyphenation,
                "hyphenateCaps": s.hyphenate_caps,
                "hyphenationZoneTwips": s.hyphenation_zone_twips,
                "consecutiveHyphenLimit": s.consecutive_hyphen_limit,
                "minWordLength": s.min_word_length,
                "minLeadingChars": s.min_leading_chars,
                "minTrailingChars": s.min_trailing_chars,
                "acrossPageRule": s.across_page_rule.as_id_str(),
                "wordSpacing": {
                    "enabled": s.word_spacing.enabled,
                    "minPct": s.word_spacing.min_pct,
                    "desiredPct": s.word_spacing.desired_pct,
                    "maxPct": s.word_spacing.max_pct,
                },
            }),
        ))
    }

    /// Produces a live preview summary string or inline validation message.
    pub fn live_summary_or_error(&self, cat: &Catalog) -> Result<String, String> {
        let s = self.validate_and_settings(cat)?;
        let zone_pt = format_length(f64::from(s.hyphenation_zone_twips) / 20.0, LengthUnit::Pt);
        let auto_lbl = if s.auto_hyphenation {
            cat.translate("dialogs.hyphenation.autoHyphenate")
        } else {
            cat.translate("dialogs.hyphenation.suppressParagraph")
        };
        let ws_lbl = if s.word_spacing.enabled {
            format!(
                "{}% / {}% / {}%",
                s.word_spacing.min_pct, s.word_spacing.desired_pct, s.word_spacing.max_pct
            )
        } else {
            "100%".to_owned()
        };
        Ok(format!(
            "{auto_lbl} · {zone_pt} · {}-{}/{} · {ws_lbl}",
            s.min_leading_chars, s.min_trailing_chars, s.min_word_length
        ))
    }
}

mod spelling_actions_row;
pub(crate) use self::spelling_actions_row::{
    apply_language_template_decision, format_language_template_prompt_body,
};
pub(super) use self::spelling_actions_row::{
    build_spelling_dialog, build_thesaurus_dialog, sync_spelling_replacement_input,
};
use self::spelling_actions_row::{parse_bounded_pct_u16, parse_bounded_u8, parse_bounded_u16};

mod language;

pub(super) use self::language::{
    build_hyphenation_dialog, build_language_dialog, confirm_language_dialog,
    language_preset_dropdown_options_with_installed, render_attached_template_section,
};

#[cfg(test)]
pub(super) mod loss;
#[cfg(not(test))]
mod loss;
#[cfg(test)]
pub(crate) use self::loss::apply_license_install_outcome;
use self::loss::apply_pasted_edition_license;
#[cfg(test)]
use self::loss::build_odt_save_loss_spec;
pub(crate) use self::loss::{apply_picked_edition_license_file, parse_windows_ver_output};
pub(super) use self::loss::{
    build_export_loss_dialog, build_markdown_save_loss_dialog, build_odt_save_loss_dialog,
    build_recovery_prompt_dialog, build_unsaved_changes_dialog, should_cancel_unsaved_on_close,
};

mod about;
pub(super) use self::about::build_about_dialog;
#[cfg(test)]
pub(crate) use self::about::{detect_os_info, format_about_info_with_extras};
use self::about::{parse_proof_span_item, validate_bcp47_tag};

/// Target application scope for [`LanguageDialogState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LanguageApplyScope {
    #[default]
    SelectedText,
    WholeDocument,
}

/// Pending confirmation when a whole-document language change resolves to a different language's `Normal.dotx`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingLanguageTemplateSwitch {
    pub target_lang: String,
    pub folder: String,
    pub template_path: PathBuf,
    pub display_rel_path: String,
}

/// Result of confirming [`LanguageDialogState`].
#[derive(Debug, Clone, PartialEq)]
pub enum LanguageConfirmOutcome {
    ApplyCommands(Vec<CommandRequest>),
    PromptTemplateSwitch(PendingLanguageTemplateSwitch),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageDialogState {
    pub initial_lang: String,
    pub lang: String,
    pub east_asia: String,
    pub bidi: String,
    pub no_proof: bool,
    pub scope: LanguageApplyScope,
    pub has_single_para_selection: bool,
    pub installed_languages: Vec<String>,
    pub pending_template_switch: Option<PendingLanguageTemplateSwitch>,
    pub validation_error: Option<String>,
}

impl Default for LanguageDialogState {
    fn default() -> Self {
        Self {
            initial_lang: "en-US".to_owned(),
            lang: "en-US".to_owned(),
            east_asia: String::new(),
            bidi: String::new(),
            no_proof: false,
            scope: LanguageApplyScope::SelectedText,
            has_single_para_selection: false,
            installed_languages: Vec::new(),
            pending_template_switch: None,
            validation_error: None,
        }
    }
}

impl LanguageDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let caret = resolve_caret_formatting(session);
        let ordered = session.ordered_selection();
        let has_single = !session.selection().is_collapsed()
            && ordered.start.paragraph_id == ordered.end.paragraph_id;
        let initial = caret.proofing_lang.unwrap_or_else(|| "en-US".to_owned());
        let installed_languages = session
            .proof()
            .list_dictionary_packs()
            .into_iter()
            .map(|p| p.language)
            .collect();
        Self {
            initial_lang: initial.clone(),
            lang: initial,
            east_asia: String::new(),
            bidi: String::new(),
            no_proof: false,
            scope: if has_single {
                LanguageApplyScope::SelectedText
            } else {
                LanguageApplyScope::WholeDocument
            },
            has_single_para_selection: has_single,
            installed_languages,
            pending_template_switch: None,
            validation_error: None,
        }
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        if self.scope == LanguageApplyScope::SelectedText && !self.has_single_para_selection {
            return Err(cat.translate("proofing.selectTextForLanguage"));
        }
        let mut params = serde_json::Map::new();
        params.insert(
            "scope".to_owned(),
            json!(match self.scope {
                LanguageApplyScope::SelectedText => "selection",
                LanguageApplyScope::WholeDocument => "document",
            }),
        );
        let l = self.lang.trim();
        if !l.is_empty() {
            validate_bcp47_tag(l, cat)?;
            params.insert("lang".to_owned(), json!(l));
        }
        let ea = self.east_asia.trim();
        if !ea.is_empty() {
            validate_bcp47_tag(ea, cat)?;
            params.insert("eastAsia".to_owned(), json!(ea));
        }
        let bi = self.bidi.trim();
        if !bi.is_empty() {
            validate_bcp47_tag(bi, cat)?;
            params.insert("bidi".to_owned(), json!(bi));
        }
        if self.no_proof || params.len() == 1 {
            params.insert("noProof".to_owned(), json!(self.no_proof));
        }
        Ok(cmd_req("proof.setRunLanguage", Value::Object(params)))
    }

    /// Evaluates Language dialog confirmation, returning a linked-template switch prompt when
    /// switching the whole document to another supported language whose `<folder>/Normal.dotx` exists.
    pub fn evaluate_confirm(
        &self,
        profile: &ProfilePaths,
        sandbox: &PathSandbox,
        cat: &Catalog,
    ) -> Result<LanguageConfirmOutcome, String> {
        let cmd = self.to_command(cat)?;
        let target_tag = self.lang.trim();
        if self.scope != LanguageApplyScope::WholeDocument || target_tag.is_empty() {
            return Ok(LanguageConfirmOutcome::ApplyCommands(vec![cmd]));
        }
        let Some(folder) = resolve_template_language_folder_exact(target_tag) else {
            return Ok(LanguageConfirmOutcome::ApplyCommands(vec![cmd]));
        };
        let initial_folder = resolve_template_language_folder_exact(self.initial_lang.trim());
        if initial_folder == Some(folder) {
            return Ok(LanguageConfirmOutcome::ApplyCommands(vec![cmd]));
        }
        let template_path = profile.locale_normal_template_path(target_tag);
        let Ok(resolved) = sandbox.resolve_read_path(&template_path) else {
            return Ok(LanguageConfirmOutcome::ApplyCommands(vec![cmd]));
        };
        if !std::fs::symlink_metadata(&resolved).is_ok_and(|m| m.is_file()) {
            return Ok(LanguageConfirmOutcome::ApplyCommands(vec![cmd]));
        }
        Ok(LanguageConfirmOutcome::PromptTemplateSwitch(
            PendingLanguageTemplateSwitch {
                target_lang: target_tag.to_owned(),
                folder: folder.to_owned(),
                template_path,
                display_rel_path: format!("{folder}/Normal.dotx"),
            },
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TemplatesDialogState {
    pub attached: Option<AttachedTemplateStatus>,
    pub trusted_dir_label: Option<String>,
    pub status_message: Option<String>,
    pub validation_error: Option<String>,
}

impl TemplatesDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession, profile: &ProfilePaths) -> Self {
        let trusted_dir = confined_templates_dir(profile, session.sandbox());
        let dir_ref = trusted_dir.as_deref().unwrap_or_else(|| Path::new(""));
        let attached = inspect_attached_template(session.package(), dir_ref);
        let trusted_dir_label = trusted_dir.map(|d| d.to_string_lossy().into_owned());
        Self {
            attached,
            trusted_dir_label,
            status_message: None,
            validation_error: None,
        }
    }

    pub fn build_update_command(
        &self,
        profile: &ProfilePaths,
        sandbox: &PathSandbox,
        confirm: bool,
        cat: &Catalog,
    ) -> Result<CommandRequest, String> {
        let Some(ref st) = self.attached else {
            return Ok(cmd_req(
                "file.updateAttachedTemplate",
                backstage_update_template_payload(profile, sandbox),
            ));
        };
        match st.policy {
            TemplateTargetPolicy::BlockUnc
            | TemplateTargetPolicy::BlockRemote
            | TemplateTargetPolicy::Invalid => Err(fmt_key(
                cat,
                "templates.blockedWarning",
                &[("reason", &st.raw_target)],
            )),
            TemplateTargetPolicy::PromptUserLocal if !confirm => {
                Err(cat.translate("templates.requiresConfirmation"))
            }
            TemplateTargetPolicy::AllowAutoUpdate | TemplateTargetPolicy::PromptUserLocal => {
                if let Some(ref p) = st.local_path {
                    sandbox.resolve_read_path(p).map_err(|e| e.to_string())?;
                }
                Ok(cmd_req(
                    "file.updateAttachedTemplate",
                    backstage_update_template_payload(profile, sandbox),
                ))
            }
        }
    }
}

#[cfg(test)]
#[must_use]
pub(super) fn language_preset_dropdown_options(
    current_lang: &str,
    cat: &Catalog,
) -> (Vec<(String, String)>, Vec<String>, usize) {
    language_preset_dropdown_options_with_installed(current_lang, &[], cat)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SaveLossPromptKind {
    Markdown,
    Odt,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SaveLossDialogSpec<'a> {
    kind: SaveLossPromptKind,
    target_display_name: &'a str,
    category_keys: Vec<&'static str>,
    allow_save_as_docx: bool,
    body_key: &'static str,
    continue_note_key: &'static str,
    save_as_docx_key: &'static str,
    confirm_key: &'static str,
    cancel_id: &'static str,
    docx_id: &'static str,
    confirm_id: &'static str,
}

pub(crate) const GITHUB_NEW_ISSUE_URL: &str = "https://github.com/ExcerWise/Rocx/issues/new";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct AboutDialogState {
    pub(crate) edition_lines: Vec<String>,
    pub(crate) license_prompt: Option<crate::launcher::EditionLicensePrompt>,
    pub(crate) show_license_import: bool,
    pub(crate) license_paste_text: String,
    pub(crate) status_message: Option<String>,
    pub(crate) error_message: Option<String>,
}

#[cfg(target_os = "windows")]
fn detect_os_info_uncached() -> String {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let arch = std::env::consts::ARCH;
    let Ok(out) = std::process::Command::new("cmd")
        .args(["/C", "ver"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return format!("Windows ({arch})");
    };
    let text = String::from_utf8_lossy(&out.stdout);
    parse_windows_ver_output(&text, arch)
}

#[cfg(target_os = "macos")]
fn detect_os_info_uncached() -> String {
    let arch = std::env::consts::ARCH;
    if let Ok(out) = std::process::Command::new("sw_vers")
        .arg("-productVersion")
        .output()
    {
        let ver = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if !ver.is_empty() {
            return format!("macOS {ver} ({arch})");
        }
    }
    format!("macOS ({arch})")
}

#[cfg(target_os = "linux")]
fn detect_os_info_uncached() -> String {
    let arch = std::env::consts::ARCH;
    if let Ok(raw) = std::fs::read_to_string("/etc/os-release") {
        for line in raw.lines() {
            if let Some(rest) = line.strip_prefix("PRETTY_NAME=") {
                let cleaned = rest.trim().trim_matches('"').trim();
                if !cleaned.is_empty() {
                    return format!("{cleaned} ({arch})");
                }
            }
        }
    }
    format!("Linux ({arch})")
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn detect_os_info_uncached() -> String {
    format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH)
}

#[cfg(test)]
#[must_use]
pub(crate) fn format_about_info(
    version: &str,
    build_date: &str,
    os_info: &str,
    cat: &Catalog,
) -> String {
    format_about_info_with_extras(version, build_date, os_info, &[], cat)
}

#[cfg(test)]
#[must_use]
pub(crate) fn format_about_info_en(version: &str, build_date: &str, os_info: &str) -> String {
    format_about_info(version, build_date, os_info, catalog(rocx_i18n::Locale::En))
}

trait OptionalNoteExt {
    fn when_some_note(self, note: Option<String>, cx: &App) -> Self;
}

impl OptionalNoteExt for gpui_kit::Div {
    fn when_some_note(self, note: Option<String>, cx: &App) -> Self {
        match note {
            Some(msg) => self.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(msg),
            ),
            None => self,
        }
    }
}

#[cfg(test)]
mod tests;
