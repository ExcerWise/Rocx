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

fn parse_bounded_u8(raw: &str, min: u8, max: u8, cat: &Catalog) -> Result<u8, String> {
    let val =
        eval_integer_usize(raw).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    let val_u8 =
        u8::try_from(val).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    if val_u8 < min || val_u8 > max {
        return Err(fmt_key(
            cat,
            "dialogs.validation.outOfRange",
            &[("min", &min.to_string()), ("max", &max.to_string())],
        ));
    }
    Ok(val_u8)
}

fn parse_bounded_u16(raw: &str, min: u16, max: u16, cat: &Catalog) -> Result<u16, String> {
    let val =
        eval_integer_usize(raw).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    let val_u16 =
        u16::try_from(val).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    if val_u16 < min || val_u16 > max {
        return Err(fmt_key(
            cat,
            "dialogs.validation.outOfRange",
            &[("min", &min.to_string()), ("max", &max.to_string())],
        ));
    }
    Ok(val_u16)
}

fn parse_bounded_pct_u16(raw: &str, min: u16, max: u16, cat: &Catalog) -> Result<u16, String> {
    let pct = eval_percent(raw).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    if !pct.is_finite() {
        return Err(cat.translate("dialogs.validation.invalidNumber"));
    }
    let rounded = pct.round();
    if rounded < f64::from(min) || rounded > f64::from(max) {
        return Err(fmt_key(
            cat,
            "dialogs.validation.outOfRange",
            &[("min", &format!("{min}%")), ("max", &format!("{max}%"))],
        ));
    }
    Ok(rounded as u16)
}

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

/// Formats the localized linked-template switch confirmation prompt body for `pending`.
pub(crate) fn format_language_template_prompt_body(
    cat: &Catalog,
    pending: &PendingLanguageTemplateSwitch,
) -> String {
    fmt_key(
        cat,
        "proofing.switchTemplatePromptBody",
        &[("template", &pending.display_rel_path)],
    )
}

/// Applies `lang_cmd` to `session` and, when `switch_template` is `true`, imports styles, defaults,
/// page setup, and attaches `<profile>/Templates/<folder>/Normal.dotx` in one undoable step.
pub(crate) fn apply_language_template_decision(
    session: &mut EditorSession,
    switch: &PendingLanguageTemplateSwitch,
    switch_template: bool,
    lang_cmd: &CommandRequest,
) -> Result<(), String> {
    if switch_template {
        let (resolved, bytes) = read_sandboxed_regular_file(
            session.sandbox(),
            &switch.template_path,
            session.resource_limits().max_package_bytes,
        )
        .map_err(|e| e.to_string())?;
        let (tpl_pkg, _) = open_template_for_editing(&bytes, session.resource_limits())
            .map_err(|e| e.to_string())?;
        session
            .apply_template_switch_and_language(&tpl_pkg, Some(&resolved), true, lang_cmd.clone())
            .map_err(|e| e.to_string())?;
        return Ok(());
    }
    session
        .execute_command(lang_cmd.clone())
        .map_err(|e| e.to_string())?;
    Ok(())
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

// --- GPUI Builders ---

pub(super) fn build_spelling_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.spelling;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.error_message.as_deref(), cx));
    body.extend(info_banner(st.status_message.as_deref(), cx));

    if let Some(span) = st.current_span() {
        build_spelling_span_section(&mut body, st, span, host, weak.clone(), cat, cx);
    } else {
        body.push(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("proofing.noIssues"))
                .into_any_element(),
        );
        if st.languagetool_enabled {
            body.push(build_languagetool_check_button(
                "sp-lt-check-empty",
                weak.clone(),
                cat,
                cx,
            ));
        }
    }

    let footer = dialog_footer_close_only(cat, cx, move |window, app| {
        let _ = weak.update(app, |view, cx| close_active_modal(view, window, cx));
    });
    (body, footer)
}

fn spelling_category_label_and_title(span: &SpellingSpanItem, cat: &Catalog) -> (String, String) {
    let cat_label = match span.category {
        ProofCategory::Spelling => cat.translate("proofing.categorySpelling"),
        ProofCategory::Grammar => cat.translate("proofing.categoryGrammar"),
        ProofCategory::Style => cat.translate("proofing.categoryStyle"),
        ProofCategory::Compliance => cat.translate("proofing.categoryCompliance"),
    };
    let rule_title = builtin_rule_metadata()
        .iter()
        .find(|m| m.id == span.rule_code)
        .map(|m| cat.translate(m.title_key))
        .unwrap_or_else(|| span.rule_code.clone());
    (cat_label, rule_title)
}

fn build_spelling_span_section(
    body: &mut Vec<AnyElement>,
    st: &SpellingDialogState,
    span: &SpellingSpanItem,
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) {
    let (cat_label, rule_title) = spelling_category_label_and_title(span, cat);
    let badge_color = match span.category {
        ProofCategory::Spelling => cx.theme().danger,
        ProofCategory::Grammar | ProofCategory::Compliance => cx.theme().primary,
        ProofCategory::Style => cx.theme().border,
    };
    let mut header = h_flex().flex_row_dir(cx).items_center().gap_2().child(
        div()
            .px_2()
            .py_0p5()
            .rounded_md()
            .bg(badge_color.opacity(0.14))
            .text_color(cx.theme().foreground)
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .child(cat_label),
    );
    if span.category != ProofCategory::Spelling && !rule_title.is_empty() {
        header = header.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!(
                    "{}: {}",
                    cat.translate("proofing.grammarRule"),
                    rule_title
                )),
        );
    }
    body.push(header.into_any_element());

    if !span.explanation.trim().is_empty() && span.category != ProofCategory::Spelling {
        body.extend(info_banner(Some(span.explanation.as_str()), cx));
    }

    let flagged_label = if span.category == ProofCategory::Spelling {
        cat.translate("proofing.notInDictionary")
    } else {
        cat.translate("proofing.grammarRule")
    };
    body.push(form_row(
        flagged_label,
        div().text_sm().child(span.word.clone()).into_any_element(),
        cx,
    ));
    body.push(form_row(
        cat.translate("proofing.replaceWith"),
        input_control(host, "proof.replacement", 260.0),
        cx,
    ));
    body.push(section_heading(cat.translate("proofing.suggestions"), cx));
    if span.suggestions.is_empty() {
        body.push(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.spelling.noSuggestions"))
                .into_any_element(),
        );
    } else {
        let mut sug_row = h_flex().flex_row_dir(cx).flex_wrap().gap_2();
        for (idx, sug) in span.suggestions.iter().take(6).enumerate() {
            let w = weak.clone();
            let sug_owned = sug.clone();
            sug_row = sug_row.child(
                option_pill(
                    SharedString::from(format!("sp-sug-{idx}")),
                    sug.clone(),
                    st.replacement_text == *sug,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.spelling.replacement_text = sug_owned.clone();
                        view.dialog_host.set_input_text(
                            "proof.replacement",
                            &sug_owned,
                            window,
                            cx,
                        );
                        cx.notify();
                    });
                }),
            );
        }
        body.push(sug_row.into_any_element());
    }
    body.push(build_spelling_actions_row(st, span, weak, cat, cx));
}

pub(super) fn sync_spelling_replacement_input(
    view: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let next = view.dialog_host.spelling.replacement_text.clone();
    view.dialog_host
        .set_input_text("proof.replacement", &next, window, cx);
    view.invalidate_document_caches();
}

fn build_languagetool_check_button(
    id: &'static str,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    _cx: &App,
) -> AnyElement {
    Button::new(id)
        .small()
        .outline()
        .icon(lucide_15_icon(IconName::Globe))
        .label(cat.translate("proofing.grammarCheckLt"))
        .on_click(move |_, window, app| {
            let _ = weak.update(app, |view, cx| {
                if let Err(err) = view
                    .dialog_host
                    .spelling
                    .check_current_with_languagetool(&mut view.state.session)
                {
                    view.dialog_host.spelling.error_message = Some(err);
                } else {
                    sync_spelling_replacement_input(view, window, cx);
                }
                cx.notify();
            });
        })
        .into_any_element()
}

fn build_spelling_actions_row(
    st: &SpellingDialogState,
    span: &SpellingSpanItem,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_chg = weak.clone();
    let w_once = weak.clone();
    let mut row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .child(
            super::option_pill_with_icon_and_mnemonic(
                "sp-change",
                IconName::Replace,
                Some('R'),
                &cat.translate("proofing.change"),
                true,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_chg.update(app, |view, cx| {
                    if let Err(err) = view
                        .dialog_host
                        .spelling
                        .change_current(&mut view.state.session)
                    {
                        view.dialog_host.spelling.error_message = Some(err);
                    } else {
                        sync_spelling_replacement_input(view, window, cx);
                    }
                    cx.notify();
                });
            }),
        )
        .child(
            super::option_pill_with_mnemonic(
                "sp-ignore-once",
                Some('I'),
                &cat.translate("proofing.ignoreOnce"),
                false,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_once.update(app, |view, cx| {
                    view.dialog_host.spelling.ignore_once();
                    let next = view.dialog_host.spelling.replacement_text.clone();
                    view.dialog_host
                        .set_input_text("proof.replacement", &next, window, cx);
                    cx.notify();
                });
            }),
        );

    if span.category == ProofCategory::Spelling {
        let w_ign = weak.clone();
        let w_add = weak.clone();
        row = row
            .child(
                super::option_pill_with_mnemonic(
                    "sp-ignore",
                    Some('G'),
                    &cat.translate("proofing.ignoreAll"),
                    false,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w_ign.update(app, |view, cx| {
                        if let Err(err) = view
                            .dialog_host
                            .spelling
                            .ignore_current(&mut view.state.session)
                        {
                            view.dialog_host.spelling.error_message = Some(err);
                        } else {
                            sync_spelling_replacement_input(view, window, cx);
                        }
                        cx.notify();
                    });
                }),
            )
            .child(
                super::option_pill_with_icon_and_mnemonic(
                    "sp-add",
                    IconName::BookA,
                    Some('A'),
                    &cat.translate("proofing.addToDictionary"),
                    false,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w_add.update(app, |view, cx| {
                        let c = catalog(view.state.session.locale());
                        let profile = view.state.profile.clone();
                        if let Err(err) = view.dialog_host.spelling.add_current_to_dictionary(
                            &profile,
                            &mut view.state.session,
                            c,
                        ) {
                            view.dialog_host.spelling.error_message = Some(err);
                        } else {
                            sync_spelling_replacement_input(view, window, cx);
                        }
                        cx.notify();
                    });
                }),
            );
    } else {
        let w_dis = weak.clone();
        row = row.child(
            option_pill(
                "sp-disable-rule",
                cat.translate("proofing.grammarDisableRule"),
                false,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_dis.update(app, |view, cx| {
                    if let Err(err) = view
                        .dialog_host
                        .spelling
                        .disable_current_rule(&mut view.state.session)
                    {
                        view.dialog_host.spelling.error_message = Some(err);
                    } else {
                        sync_spelling_replacement_input(view, window, cx);
                    }
                    cx.notify();
                });
            }),
        );
    }

    if st.languagetool_enabled {
        row = row.child(build_languagetool_check_button(
            "sp-lt-check",
            weak,
            cat,
            cx,
        ));
    }
    row.into_any_element()
}

pub(super) fn build_thesaurus_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.thesaurus;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let w_back = weak.clone();
    let w_lookup = weak.clone();
    let search_bar = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_2()
        .child(
            Button::new("thesaurus-back")
                .outline()
                .icon(lucide_15_icon(IconName::ArrowLeft))
                .label(cat.translate("dialogs.thesaurus.back"))
                .disabled(st.history.is_empty())
                .on_click(move |_, window, app| {
                    let _ = w_back.update(app, |view, cx| {
                        let c = catalog(view.state.session.locale());
                        if let Err(err) = view
                            .dialog_host
                            .thesaurus
                            .go_back(&mut view.state.session, c)
                        {
                            view.dialog_host.thesaurus.validation_error = Some(err);
                        } else {
                            let q = view.dialog_host.thesaurus.query_text.clone();
                            view.dialog_host
                                .set_input_text("thesaurus.query", &q, window, cx);
                        }
                        cx.notify();
                    });
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(input_control_full_width(host, "thesaurus.query")),
        )
        .child(
            Button::new("thesaurus-lookup")
                .outline()
                .icon(lucide_15_icon(IconName::Search))
                .label(cat.translate("dialogs.thesaurus.lookUp"))
                .on_click(move |_, window, app| {
                    let _ = w_lookup.update(app, |view, cx| {
                        let c = catalog(view.state.session.locale());
                        let q = view.dialog_host.thesaurus.query_text.clone();
                        if let Err(err) = view.dialog_host.thesaurus.lookup_word(
                            &mut view.state.session,
                            &q,
                            true,
                            c,
                        ) {
                            view.dialog_host.thesaurus.validation_error = Some(err);
                        } else {
                            let next = view.dialog_host.thesaurus.query_text.clone();
                            view.dialog_host
                                .set_input_text("thesaurus.query", &next, window, cx);
                        }
                        cx.notify();
                    });
                }),
        )
        .child(
            div()
                .flex_shrink_0()
                .px_2()
                .py_0p5()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(st.language.clone()),
        );
    body.push(form_row(
        cat.translate("dialogs.thesaurus.wordLabel"),
        search_bar,
        cx,
    ));

    body.push(build_thesaurus_senses_list(st, weak.clone(), cat, cx));

    let can_replace = st.has_target_word
        && st
            .selected_synonym
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
    let w_cancel = weak.clone();
    let w_replace = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            Button::new("thesaurus-cancel")
                .outline()
                .label(cat.translate("common.cancel"))
                .on_click(move |_, window, app| {
                    let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
                }),
        )
        .child(
            Button::new("thesaurus-replace")
                .primary()
                .icon(lucide_15_icon(IconName::Replace))
                .disabled(!can_replace)
                .label(cat.translate("dialogs.thesaurus.replace"))
                .on_click(move |_, window, app| {
                    let _ = w_replace.update(app, |view, cx| {
                        confirm_and_close_dialog(view, ActiveDialog::Thesaurus, window, cx);
                    });
                }),
        )
        .into_any_element();
    (body, footer)
}

fn build_thesaurus_senses_list(
    st: &ThesaurusDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut list = v_flex()
        .w_full()
        .max_h(px(280.0))
        .overflow_y_scrollbar()
        .p_3()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_2p5();
    let Some(entry) = &st.entry else {
        let msg = if st.active_word.trim().is_empty() {
            cat.translate("dialogs.thesaurus.wordLabel")
        } else {
            fmt_key(
                cat,
                "dialogs.thesaurus.noResults",
                &[("word", &st.active_word)],
            )
        };
        return div()
            .w_full()
            .min_w_0()
            .max_h(px(280.0))
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .overflow_hidden()
            .child(
                list.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(msg),
                ),
            )
            .into_any_element();
    };

    for (s_idx, sense) in entry.senses.iter().enumerate() {
        let mut sense_box = v_flex().gap_1p5().pb_2().child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(format!("({}) {}", sense.part_of_speech, sense.meaning)),
        );
        if !sense.synonyms.is_empty() {
            sense_box = sense_box.child(build_thesaurus_term_pills(
                &cat.translate("dialogs.thesaurus.synonyms"),
                &sense.synonyms,
                st.selected_synonym.as_deref(),
                format!("th-syn-{s_idx}"),
                weak.clone(),
                cx,
            ));
        }
        if !sense.antonyms.is_empty() {
            sense_box = sense_box.child(build_thesaurus_term_pills(
                &cat.translate("dialogs.thesaurus.antonyms"),
                &sense.antonyms,
                st.selected_synonym.as_deref(),
                format!("th-ant-{s_idx}"),
                weak.clone(),
                cx,
            ));
        }
        list = list.child(sense_box);
    }
    list.into_any_element()
}

fn build_thesaurus_term_pills(
    heading: &str,
    terms: &[String],
    selected: Option<&str>,
    prefix: String,
    weak: WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (idx, term) in terms.iter().enumerate() {
        let is_sel = selected == Some(term.as_str());
        let term_owned = term.clone();
        let w = weak.clone();
        row = row.child(
            option_pill(
                SharedString::from(format!("{prefix}-{idx}")),
                term.clone(),
                is_sel,
                cx,
            )
            .on_click(move |ev, window, app| {
                let _ = w.update(app, |view, cx| {
                    let already_selected = view.dialog_host.thesaurus.selected_synonym.as_deref()
                        == Some(term_owned.as_str());
                    if ev.click_count() >= 2 || already_selected {
                        let c = catalog(view.state.session.locale());
                        if let Err(err) = view.dialog_host.thesaurus.drill_down(
                            &mut view.state.session,
                            &term_owned,
                            c,
                        ) {
                            view.dialog_host.thesaurus.validation_error = Some(err);
                        } else {
                            let next = view.dialog_host.thesaurus.query_text.clone();
                            view.dialog_host
                                .set_input_text("thesaurus.query", &next, window, cx);
                        }
                    } else {
                        view.dialog_host.thesaurus.select_term(&term_owned);
                    }
                    cx.notify();
                });
            }),
        );
    }
    v_flex()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(heading.to_owned()),
        )
        .child(row)
        .into_any_element()
}

pub(super) fn build_hyphenation_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.hyphenation;
    let host = &ws.dialog_host;
    let sys = ws.state.measurement_system;
    let mut body = Vec::new();
    let summary_or_err = st.live_summary_or_error(cat);
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    if let Err(err) = &summary_or_err {
        body.extend(error_banner(Some(err.as_str()), cx));
    }

    let mut form_items = Vec::new();
    let w_auto = weak.clone();
    form_items.push(render_checkbox_line(
        "hyph-auto",
        cat.translate("dialogs.hyphenation.autoHyphenate"),
        st.auto_hyphenation,
        move |checked, _, app| {
            let _ = w_auto.update(app, |view, cx| {
                view.dialog_host.hyphenation.auto_hyphenation = *checked;
                view.dialog_host.hyphenation.validation_error = None;
                cx.notify();
            });
        },
    ));
    let w_caps = weak.clone();
    form_items.push(render_checkbox_line(
        "hyph-caps",
        cat.translate("dialogs.hyphenation.hyphenateCaps"),
        st.hyphenate_caps,
        move |checked, _, app| {
            let _ = w_caps.update(app, |view, cx| {
                view.dialog_host.hyphenation.hyphenate_caps = *checked;
                view.dialog_host.hyphenation.validation_error = None;
                cx.notify();
            });
        },
    ));

    form_items.push(form_row(
        cat.translate("dialogs.hyphenation.zone"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "hyph.zone",
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 2.0,
                    min_pt: 0.0,
                    max_pt: 720.0,
                },
                system: sys,
                cat,
                width_px: 144.0,
            },
            cx,
        ),
        cx,
    ));
    form_items.push(form_row(
        cat.translate("dialogs.hyphenation.consecutiveLimit"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "hyph.consecutive",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: 0,
                    max: i32::from(HyphenationSettings::MAX_CONSECUTIVE_LIMIT),
                },
                system: sys,
                cat,
                width_px: 144.0,
            },
            cx,
        ),
        cx,
    ));
    form_items.push(form_row(
        cat.translate("dialogs.hyphenation.minWordLength"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "hyph.min_word",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: i32::from(HyphenationSettings::MIN_WORD_LENGTH),
                    max: i32::from(HyphenationSettings::MAX_WORD_LENGTH),
                },
                system: sys,
                cat,
                width_px: 144.0,
            },
            cx,
        ),
        cx,
    ));

    form_items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.hyphenation.minLeadingChars"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "hyph.min_leading",
                    kind: StepperValueKind::Integer {
                        step: 1,
                        min: i32::from(HyphenationSettings::MIN_EDGE_CHARS),
                        max: i32::from(HyphenationSettings::MAX_EDGE_CHARS),
                    },
                    system: sys,
                    cat,
                    width_px: 132.0,
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.hyphenation.minTrailingChars"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "hyph.min_trailing",
                    kind: StepperValueKind::Integer {
                        step: 1,
                        min: i32::from(HyphenationSettings::MIN_EDGE_CHARS),
                        max: i32::from(HyphenationSettings::MAX_EDGE_CHARS),
                    },
                    system: sys,
                    cat,
                    width_px: 132.0,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    form_items.push(form_row(
        cat.translate("dialogs.hyphenation.acrossPageRule"),
        build_hyphenation_across_page_pills(st, weak.clone(), cat, cx),
        cx,
    ));

    build_hyphenation_word_spacing_section(&mut form_items, st, host, weak.clone(), sys, cat, cx);

    if let Ok(summary) = &summary_or_err {
        form_items.extend(info_banner(Some(summary.as_str()), cx));
    }
    body.push(scrollable_dialog_body(
        "hyphenation-body-scroll",
        form_items,
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                confirm_and_close_dialog(view, ActiveDialog::Hyphenation, window, cx);
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn build_hyphenation_across_page_pills(
    st: &HyphenationDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let options = [
        (
            HyphenationAcrossPageRule::Allow,
            cat.translate("dialogs.hyphenation.acrossPageAllow"),
        ),
        (
            HyphenationAcrossPageRule::MoveWord,
            cat.translate("dialogs.hyphenation.acrossPageMoveWord"),
        ),
        (
            HyphenationAcrossPageRule::MoveLine,
            cat.translate("dialogs.hyphenation.acrossPageMoveLine"),
        ),
    ];
    render_radio_selector(
        "hyph-across-page-radio",
        &options,
        st.across_page_rule,
        true,
        move |rule, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.hyphenation.across_page_rule = rule;
                view.dialog_host.hyphenation.validation_error = None;
                cx.notify();
            });
        },
        cx,
    )
}

fn build_hyphenation_word_spacing_section(
    body: &mut Vec<AnyElement>,
    st: &HyphenationDialogState,
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    sys: MeasurementSystem,
    cat: &Catalog,
    cx: &App,
) {
    body.push(section_heading(
        cat.translate("dialogs.hyphenation.wordSpacingHeading"),
        cx,
    ));
    let w_ws = weak.clone();
    body.push(render_checkbox_line(
        "hyph-ws-enabled",
        cat.translate("dialogs.hyphenation.wordSpacingEnabled"),
        st.word_spacing_enabled,
        move |checked, _, app| {
            let _ = w_ws.update(app, |view, cx| {
                view.dialog_host.hyphenation.word_spacing_enabled = *checked;
                view.dialog_host.hyphenation.validation_error = None;
                cx.notify();
            });
        },
    ));
    body.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.hyphenation.wordSpacingMin"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "hyph.ws_min",
                    kind: StepperValueKind::Percent {
                        step: 5.0,
                        min: f64::from(WordSpacingControl::MIN_PCT_LOWER),
                        max: f64::from(WordSpacingControl::MIN_PCT_UPPER),
                    },
                    system: sys,
                    cat,
                    width_px: 145.0,
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.hyphenation.wordSpacingDesired"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "hyph.ws_desired",
                    kind: StepperValueKind::Percent {
                        step: 5.0,
                        min: f64::from(WordSpacingControl::MIN_PCT_LOWER),
                        max: f64::from(WordSpacingControl::DESIRED_PCT_UPPER),
                    },
                    system: sys,
                    cat,
                    width_px: 145.0,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));
    body.push(form_row(
        cat.translate("dialogs.hyphenation.wordSpacingMax"),
        render_numeric_stepper(
            host,
            weak,
            NumericStepperConfig {
                key: "hyph.ws_max",
                kind: StepperValueKind::Percent {
                    step: 5.0,
                    min: f64::from(WordSpacingControl::MAX_PCT_LOWER),
                    max: f64::from(WordSpacingControl::MAX_PCT_UPPER),
                },
                system: sys,
                cat,
                width_px: 150.0,
            },
            cx,
        ),
        cx,
    ));
}

#[cfg(test)]
#[must_use]
pub(super) fn language_preset_dropdown_options(
    current_lang: &str,
    cat: &Catalog,
) -> (Vec<(String, String)>, Vec<String>, usize) {
    language_preset_dropdown_options_with_installed(current_lang, &[], cat)
}

#[must_use]
pub(super) fn language_preset_dropdown_options_with_installed(
    current_lang: &str,
    installed_languages: &[String],
    cat: &Catalog,
) -> (Vec<(String, String)>, Vec<String>, usize) {
    let mut presets: Vec<(String, String)> = [
        ("en-US", "English (US)"),
        ("en-GB", "English (UK)"),
        ("fr-FR", "Français"),
        ("de-DE", "Deutsch"),
        ("es-ES", "Español"),
        ("ar-SA", "العربية"),
        ("he-IL", "עברית"),
        ("ja-JP", "日本語"),
        ("ko-KR", "한국어"),
        ("zh-CN", "中文"),
        ("uk-UA", "Українська"),
    ]
    .into_iter()
    .map(|(tag, label)| (tag.to_owned(), label.to_owned()))
    .collect();
    for tag in installed_languages {
        if !presets.iter().any(|(existing, _)| existing == tag) {
            let label = rocx_proof::catalog_language_display_name(tag)
                .map_or_else(|| tag.clone(), |name| format!("{name} ({tag})"));
            presets.push((tag.clone(), label));
        }
    }
    let current = current_lang.trim().to_owned();
    let (labels, selected_idx) = dropdown_presets_with_custom(
        &presets,
        &current,
        &cat.translate("dialogs.caption.labelOther"),
    );
    (presets, labels, selected_idx)
}

pub(super) fn build_language_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.language;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let scope_options = [
        (
            LanguageApplyScope::SelectedText,
            cat.translate("proofing.languageScopeSel"),
        ),
        (
            LanguageApplyScope::WholeDocument,
            cat.translate("proofing.languageScopeDoc"),
        ),
    ];
    let w_scope = weak.clone();
    let scope_radio = render_radio_selector(
        "lang-scope-radio",
        &scope_options,
        st.scope,
        true,
        move |scope, _, app| {
            let _ = w_scope.update(app, |view, cx| {
                view.dialog_host.language.scope = scope;
                view.dialog_host.language.pending_template_switch = None;
                view.dialog_host.language.validation_error = None;
                cx.notify();
            });
        },
        cx,
    );
    body.push(form_row(
        cat.translate("proofing.languageScope"),
        scope_radio,
        cx,
    ));

    let (presets, preset_labels, selected_idx) =
        language_preset_dropdown_options_with_installed(&st.lang, &st.installed_languages, cat);
    let w_preset = weak.clone();
    let preset_dd = render_dropdown_index_selector(
        "lang-preset-dd",
        &preset_labels,
        Some(selected_idx),
        180.0,
        move |idx, window, app| {
            if let Some((tag, _)) = presets.get(idx) {
                let next_tag = tag.clone();
                let _ = w_preset.update(app, |view, cx| {
                    view.dialog_host.language.lang = next_tag.clone();
                    view.dialog_host.language.pending_template_switch = None;
                    view.dialog_host.language.validation_error = None;
                    view.dialog_host
                        .set_input_text("lang.primary", &next_tag, window, cx);
                    cx.notify();
                });
            }
        },
        cx,
    );
    body.push(form_row(
        cat.translate("proofing.languagePrimary"),
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .items_center()
            .gap_2()
            .w_full()
            .min_w_0()
            .child(preset_dd)
            .child(
                div()
                    .flex_1()
                    .min_w(px(120.0))
                    .child(input_control_full_width(host, "lang.primary")),
            ),
        cx,
    ));
    body.push(form_row(
        cat.translate("proofing.eastAsiaLanguage"),
        input_control_full_width(host, "lang.east_asia"),
        cx,
    ));
    body.push(form_row(
        cat.translate("proofing.languageBidi"),
        input_control_full_width(host, "lang.bidi"),
        cx,
    ));

    let w_np = weak.clone();
    body.push(render_checkbox_line(
        "lang-no-proof",
        cat.translate("proofing.doNotCheck"),
        st.no_proof,
        move |v, _, app| {
            let _ = w_np.update(app, |view, cx| {
                view.dialog_host.language.no_proof = *v;
                cx.notify();
            });
        },
    ));

    let footer = if let Some(ref pending) = st.pending_template_switch {
        body.push(
            v_flex()
                .gap_1()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().warning)
                .bg(cx.theme().secondary)
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(gpui_kit::relative(1.4))
                        .child(cat.translate("proofing.switchTemplatePromptTitle")),
                )
                .child(
                    div()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.4))
                        .text_color(cx.theme().muted_foreground)
                        .child(format_language_template_prompt_body(cat, pending)),
                )
                .into_any_element(),
        );
        let pending_switch = pending.clone();
        let pending_keep = pending.clone();
        let w_yes = weak.clone();
        let w_no = weak.clone();
        let w_cancel = weak;
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .justify_end()
            .gap_2()
            .w_full()
            .child(
                option_pill("lang-tpl-cancel", cat.translate("common.cancel"), false, cx).on_click(
                    move |_, window, app| {
                        let _ =
                            w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
                    },
                ),
            )
            .child(
                option_pill(
                    "lang-tpl-keep",
                    cat.translate("proofing.switchTemplateNo"),
                    false,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let switch = pending_keep.clone();
                    let _ = w_no.update(app, |view, cx| {
                        if apply_language_prompt_choice(view, &switch, false, window, cx) {
                            close_active_modal(view, window, cx);
                        }
                    });
                }),
            )
            .child(
                option_pill(
                    "lang-tpl-switch",
                    cat.translate("proofing.switchTemplateYes"),
                    true,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let switch = pending_switch.clone();
                    let _ = w_yes.update(app, |view, cx| {
                        if apply_language_prompt_choice(view, &switch, true, window, cx) {
                            close_active_modal(view, window, cx);
                        }
                    });
                }),
            )
            .into_any_element()
    } else {
        let w_ok = weak.clone();
        let w_cancel = weak;
        dialog_footer_ok_cancel(
            cat,
            cx,
            move |window, app| {
                let _ = w_ok.update(app, |view, cx| {
                    confirm_and_close_dialog(view, ActiveDialog::Language, window, cx);
                });
            },
            move |window, app| {
                let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
            },
        )
    };
    (body, footer)
}

fn apply_language_prompt_choice(
    ws: &mut AppWorkspaceView,
    pending: &PendingLanguageTemplateSwitch,
    switch_template: bool,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> bool {
    let cat = catalog(ws.state.session.locale());
    let lang_cmd = match ws.dialog_host.language.to_command(cat) {
        Ok(cmd) => cmd,
        Err(err) => {
            ws.dialog_host.language.validation_error = Some(err);
            cx.notify();
            return false;
        }
    };
    match apply_language_template_decision(
        &mut ws.state.session,
        pending,
        switch_template,
        &lang_cmd,
    ) {
        Ok(()) => {
            super::notify_workspace_document_mutated(ws, window, cx);
            ws.dialog_host.language.validation_error = None;
            ws.dialog_host.language.pending_template_switch = None;
            ws.state.chrome.active_dialog = ActiveDialog::None;
            ws.dialog_host.mounted_dialog = ActiveDialog::None;
            cx.notify();
            true
        }
        Err(err) => {
            ws.dialog_host.language.validation_error = Some(err);
            cx.notify();
            false
        }
    }
}

/// Confirms the Language dialog, entering the inline linked-template switch prompt when applicable.
pub(super) fn confirm_language_dialog(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> bool {
    if let Some(pending) = ws.dialog_host.language.pending_template_switch.clone() {
        return apply_language_prompt_choice(ws, &pending, true, window, cx);
    }
    let cat = catalog(ws.state.session.locale());
    let outcome = ws.dialog_host.language.evaluate_confirm(
        &ws.state.profile,
        ws.state.session.sandbox(),
        cat,
    );
    match outcome {
        Ok(LanguageConfirmOutcome::PromptTemplateSwitch(pending)) => {
            ws.dialog_host.language.validation_error = None;
            ws.dialog_host.language.pending_template_switch = Some(pending);
            cx.notify();
            false
        }
        Ok(LanguageConfirmOutcome::ApplyCommands(cmds)) => {
            match super::apply_dialog_commands(ws, &cmds, window, cx) {
                Ok(()) => {
                    ws.dialog_host.language.validation_error = None;
                    ws.dialog_host.language.pending_template_switch = None;
                    ws.state.chrome.active_dialog = ActiveDialog::None;
                    ws.dialog_host.mounted_dialog = ActiveDialog::None;
                    cx.notify();
                    true
                }
                Err(err) => {
                    ws.dialog_host.language.validation_error = Some(err);
                    cx.notify();
                    false
                }
            }
        }
        Err(err) => {
            ws.dialog_host.language.validation_error = Some(err);
            cx.notify();
            false
        }
    }
}

pub(super) fn render_attached_template_section(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let tpl = &ws.dialog_host.templates;
    let target_label = tpl.attached.as_ref().map_or_else(
        || cat.translate("templates.noneAttached"),
        |st| st.raw_target.clone(),
    );
    let policy_note = tpl.attached.as_ref().map(|st| match st.policy {
        TemplateTargetPolicy::AllowAutoUpdate => cat.translate("templates.trustedAuto"),
        TemplateTargetPolicy::PromptUserLocal => cat.translate("templates.requiresConfirmation"),
        TemplateTargetPolicy::BlockUnc
        | TemplateTargetPolicy::BlockRemote
        | TemplateTargetPolicy::Invalid => fmt_key(
            cat,
            "templates.blockedWarning",
            &[("reason", &st.raw_target)],
        ),
    });

    let w_upd = weak.clone();
    let w_imp = weak;
    v_flex()
        .gap_2()
        .child(form_row(
            cat.translate("templates.attachedLabel"),
            div().text_xs().child(target_label).into_any_element(),
            cx,
        ))
        .when_some_note(policy_note, cx)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_wrap()
                .gap_2()
                .child(
                    option_pill_with_icon(
                        "tpl-upd",
                        IconName::RotateCw,
                        cat.translate("templates.updateConfirmLabel"),
                        false,
                        cx,
                    )
                    .on_click(move |_, window, app| {
                        let _ = w_upd.update(app, |view, cx| {
                            let c = catalog(view.state.session.locale());
                            let profile = view.state.profile.clone();
                            match view.dialog_host.templates.build_update_command(
                                &profile,
                                view.state.session.sandbox(),
                                true,
                                c,
                            ) {
                                Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                                Err(err) => {
                                    view.dialog_host.templates.validation_error = Some(err);
                                    cx.notify();
                                }
                            }
                        });
                    }),
                )
                .child(
                    option_pill_with_icon(
                        "tpl-browse",
                        IconName::FolderOpen,
                        cat.translate("templates.attachBrowse"),
                        false,
                        cx,
                    )
                    .on_click(move |_, window, app| {
                        let _ = w_imp.update(app, |view, cx| {
                            open_templates_import_picker(view, window, cx);
                        });
                    }),
                ),
        )
        .into_any_element()
}

pub(super) fn build_recovery_prompt_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let drafts = &ws.state.chrome.pending_recovery_drafts;
    let mut body = vec![
        div()
            .text_sm()
            .child(cat.translate("recovery.backupAvailable"))
            .into_any_element(),
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("recovery.chooseDraftHint"))
            .into_any_element(),
    ];
    let mut list = v_flex().max_h(px(220.0)).overflow_y_scrollbar().gap_2();
    if drafts.is_empty() {
        list = list.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("recovery.noDrafts")),
        );
    } else {
        for (idx, draft) in drafts.iter().enumerate() {
            let doc_id = draft.doc_id.clone();
            let doc_id_del = draft.doc_id.clone();
            let w_restore = weak.clone();
            let w_discard = weak.clone();
            let human_time =
                crate::recovery_bridge::format_epoch_utc_human(draft.timestamp_epoch_secs);
            let mod_txt = fmt_key(cat, "recovery.modifiedAt", &[("time", &human_time)]);
            list = list.child(
                h_flex()
                    .flex_row_dir(cx)
                    .justify_between()
                    .items_center()
                    .p_3()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded_md()
                    .child(
                        v_flex()
                            .gap_0p5()
                            .child(div().text_sm().child(draft.display_name.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(mod_txt),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_row_dir(cx)
                            .gap_2()
                            .child(
                                option_pill_with_icon(
                                    SharedString::from(format!("rec-rst-{idx}")),
                                    IconName::RotateCcw,
                                    cat.translate("recovery.restoreDraft"),
                                    true,
                                    cx,
                                )
                                .on_click(move |_, window, app| {
                                    let _ = w_restore.update(app, |view, cx| {
                                        view.restore_recovery_draft(&doc_id, window, cx);
                                        if view.state.chrome.active_dialog == ActiveDialog::None {
                                            close_active_modal(view, window, cx);
                                        }
                                    });
                                }),
                            )
                            .child(
                                option_pill_with_icon(
                                    SharedString::from(format!("rec-dsc-{idx}")),
                                    IconName::Trash,
                                    cat.translate("recovery.discardDraft"),
                                    false,
                                    cx,
                                )
                                .on_click(move |_, window, app| {
                                    let _ = w_discard.update(app, |view, cx| {
                                        view.discard_recovery_draft(&doc_id_del, cx);
                                        if view.state.chrome.active_dialog == ActiveDialog::None {
                                            close_active_modal(view, window, cx);
                                        }
                                    });
                                }),
                            ),
                    ),
            );
        }
    }
    body.push(list.into_any_element());

    let footer = dialog_footer_close_only(cat, cx, move |window, app| {
        let _ = weak.update(app, |view, cx| {
            view.dismiss_recovery_prompt(cx);
            close_active_modal(view, window, cx);
        });
    });
    (body, footer)
}

pub(super) fn build_unsaved_changes_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let doc_name = ws
        .state
        .session
        .lifecycle()
        .source_path
        .as_deref()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| cat.translate("titleBar.untitled"));
    let body_msg = fmt_key(cat, "savePrompt.body", &[("name", &doc_name)]);
    let save_lbl = cat.translate("savePrompt.save");
    let dont_save_lbl = cat.translate("savePrompt.dontSave");
    let cancel_lbl = cat.translate("common.cancel");

    let body = vec![div().text_sm().child(body_msg).into_any_element()];

    let w_save = weak.clone();
    let w_discard = weak.clone();
    let w_cancel = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            super::option_pill_with_mnemonic("unsaved-cancel", Some('C'), &cancel_lbl, false, cx)
                .on_click(move |_, window, app| {
                    let _ = w_cancel.update(app, |view, cx| {
                        view.state.cancel_pending_lifecycle_action();
                        close_active_modal(view, window, cx);
                    });
                }),
        )
        .child(
            super::option_pill_with_icon_and_mnemonic(
                "unsaved-discard",
                IconName::Trash,
                Some('D'),
                &dont_save_lbl,
                false,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_discard.update(app, |view, cx| {
                    close_active_modal(view, window, cx);
                    super::run_on_workspace_window(view, cx, |ws, ws_win, ws_cx| {
                        ws.resolve_unsaved_discard(ws_win, ws_cx);
                    });
                });
            }),
        )
        .child(
            super::option_pill_with_icon_and_mnemonic(
                "unsaved-save",
                IconName::Save,
                Some('S'),
                &save_lbl,
                true,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_save.update(app, |view, cx| {
                    close_active_modal(view, window, cx);
                    super::run_on_workspace_window(view, cx, |ws, ws_win, ws_cx| {
                        ws.resolve_unsaved_save(ws_win, ws_cx);
                    });
                });
            }),
        )
        .into_any_element();

    (body, footer)
}

pub(super) fn should_cancel_unsaved_on_close(active: ActiveDialog) -> bool {
    active == ActiveDialog::UnsavedChangesPrompt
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

fn build_markdown_save_loss_spec<'a>(pending: &'a PendingMarkdownSave) -> SaveLossDialogSpec<'a> {
    SaveLossDialogSpec {
        kind: SaveLossPromptKind::Markdown,
        target_display_name: &pending.target_display_name,
        category_keys: pending.categories.iter().map(|c| c.i18n_key()).collect(),
        allow_save_as_docx: !matches!(pending.mode, MarkdownSaveMode::Export { .. }),
        body_key: "markdownSave.body",
        continue_note_key: "markdownSave.continueNote",
        save_as_docx_key: "markdownSave.saveAsDocx",
        confirm_key: "markdownSave.saveAsMarkdown",
        cancel_id: "md-save-cancel",
        docx_id: "md-save-as-docx",
        confirm_id: "md-save-confirm",
    }
}

fn build_odt_save_loss_spec<'a>(pending: &'a PendingOdtSave) -> SaveLossDialogSpec<'a> {
    SaveLossDialogSpec {
        kind: SaveLossPromptKind::Odt,
        target_display_name: &pending.target_display_name,
        category_keys: pending.categories.iter().map(|c| c.i18n_key()).collect(),
        allow_save_as_docx: !matches!(pending.mode, OdtSaveMode::Export { .. }),
        body_key: "odtSave.body",
        continue_note_key: "odtSave.continueNote",
        save_as_docx_key: "odtSave.saveAsDocx",
        confirm_key: "odtSave.saveAsOdt",
        cancel_id: "odt-save-cancel",
        docx_id: "odt-save-as-docx",
        confirm_id: "odt-save-confirm",
    }
}

fn build_save_loss_fallback(
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let footer = dialog_footer_close_only(cat, cx, move |window, app| {
        let _ = weak.update(app, |view, cx| close_active_modal(view, window, cx));
    });
    (Vec::new(), footer)
}

fn build_save_loss_dialog(
    spec: SaveLossDialogSpec<'_>,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let intro = fmt_key(cat, spec.body_key, &[("name", spec.target_display_name)]);
    let mut cat_list = v_flex()
        .w_full()
        .gap_2()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary);
    for key in spec.category_keys {
        cat_list = cat_list.child(div().text_sm().child(format!("• {}", cat.translate(key))));
    }

    let body = vec![scrollable_dialog_body(
        "save-loss-body-scroll",
        vec![
            div().text_sm().child(intro).into_any_element(),
            cat_list.into_any_element(),
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate(spec.continue_note_key))
                .into_any_element(),
        ],
    )];

    let kind = spec.kind;
    let w_cancel = weak.clone();
    let w_docx = weak.clone();
    let w_save = weak;

    let mut footer_row = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            super::mnemonics::button_with_mnemonic(
                spec.cancel_id,
                Some('C'),
                &cat.translate("common.cancel"),
                super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .outline()
            .on_click(move |_, window, app| {
                let _ = w_cancel.update(app, |view, cx| {
                    match kind {
                        SaveLossPromptKind::Markdown => {
                            view.cancel_pending_markdown_save(window, cx);
                        }
                        SaveLossPromptKind::Odt => view.cancel_pending_odt_save(window, cx),
                    }
                    close_active_modal(view, window, cx);
                });
            }),
        );

    footer_row = footer_row.child(
        super::mnemonics::button_with_mnemonic(
            spec.confirm_id,
            Some('E'),
            &cat.translate(spec.confirm_key),
            super::mnemonics::current_dialog_show_mnemonics(),
            cx,
        )
        .outline()
        .on_click(move |_, window, app| {
            let _ = w_save.update(app, |view, cx| {
                close_active_modal(view, window, cx);
                super::run_on_workspace_window(view, cx, move |ws, ws_win, ws_cx| match kind {
                    SaveLossPromptKind::Markdown => {
                        ws.confirm_pending_markdown_save(ws_win, ws_cx);
                    }
                    SaveLossPromptKind::Odt => ws.confirm_pending_odt_save(ws_win, ws_cx),
                });
            });
        }),
    );

    if spec.allow_save_as_docx {
        footer_row = footer_row.child(
            super::mnemonics::button_with_mnemonic(
                spec.docx_id,
                Some('S'),
                &cat.translate(spec.save_as_docx_key),
                super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .primary()
            .icon(lucide_15_icon(IconName::Save))
            .on_click(move |_, window, app| {
                let _ = w_docx.update(app, |view, cx| {
                    close_active_modal(view, window, cx);
                    super::run_on_workspace_window(view, cx, move |ws, ws_win, ws_cx| match kind {
                        SaveLossPromptKind::Markdown => {
                            ws.redirect_pending_markdown_save_to_docx(ws_win, ws_cx);
                        }
                        SaveLossPromptKind::Odt => {
                            ws.redirect_pending_odt_save_to_docx(ws_win, ws_cx);
                        }
                    });
                });
            }),
        );
    }

    (body, footer_row.into_any_element())
}

pub(super) fn build_markdown_save_loss_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let Some(pending) = ws.state.pending_markdown_save.as_ref() else {
        return build_save_loss_fallback(weak, cat, cx);
    };
    build_save_loss_dialog(build_markdown_save_loss_spec(pending), weak, cat, cx)
}

pub(super) fn build_odt_save_loss_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let Some(pending) = ws.state.pending_odt_save.as_ref() else {
        return build_save_loss_fallback(weak, cat, cx);
    };
    build_save_loss_dialog(build_odt_save_loss_spec(pending), weak, cat, cx)
}

pub(super) fn build_export_loss_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let Some(pending) = ws.state.pending_export_loss.as_ref() else {
        return build_save_loss_fallback(weak, cat, cx);
    };
    let intro = fmt_key(
        cat,
        "exportLoss.body",
        &[
            ("name", &pending.target_display_name),
            ("format", &pending.format_label),
        ],
    );
    let mut cat_list = v_flex()
        .w_full()
        .gap_2()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary);
    for key in &pending.i18n_keys {
        cat_list = cat_list.child(div().text_sm().child(format!("• {}", cat.translate(key))));
    }
    let body = vec![scrollable_dialog_body(
        "export-loss-body-scroll",
        vec![
            div().text_sm().child(intro).into_any_element(),
            cat_list.into_any_element(),
        ],
    )];

    let w_cancel = weak.clone();
    let w_docx = weak.clone();
    let w_save = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            super::mnemonics::button_with_mnemonic(
                "export-loss-cancel",
                Some('C'),
                &cat.translate("common.cancel"),
                super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .outline()
            .on_click(move |_, window, app| {
                let _ = w_cancel.update(app, |view, cx| {
                    view.cancel_pending_export_loss(window, cx);
                    close_active_modal(view, window, cx);
                });
            }),
        )
        .child(
            super::mnemonics::button_with_mnemonic(
                "export-loss-continue",
                Some('E'),
                &cat.translate("exportLoss.continueExport"),
                super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .outline()
            .on_click(move |_, window, app| {
                let _ = w_save.update(app, |view, cx| {
                    close_active_modal(view, window, cx);
                    super::run_on_workspace_window(view, cx, |ws, ws_win, ws_cx| {
                        ws.confirm_pending_export_loss(ws_win, ws_cx);
                    });
                });
            }),
        )
        .child(
            super::mnemonics::button_with_mnemonic(
                "export-loss-docx",
                Some('S'),
                &cat.translate("exportLoss.saveAsDocx"),
                super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .primary()
            .icon(lucide_15_icon(IconName::Save))
            .on_click(move |_, window, app| {
                let _ = w_docx.update(app, |view, cx| {
                    close_active_modal(view, window, cx);
                    super::run_on_workspace_window(view, cx, |ws, ws_win, ws_cx| {
                        ws.redirect_pending_export_loss_to_docx(ws_win, ws_cx);
                    });
                });
            }),
        )
        .into_any_element();

    (body, footer)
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

pub(crate) fn apply_license_install_outcome(
    state: &mut AboutDialogState,
    hooks: &dyn crate::launcher::EditionHooks,
    profile: &ProfilePaths,
    outcome: Result<String, String>,
) -> bool {
    match outcome {
        Ok(msg) => {
            state.edition_lines = hooks.about_info_lines(profile);
            state.license_prompt = hooks.about_license_prompt(profile);
            state.show_license_import = false;
            state.license_paste_text.clear();
            state.error_message = None;
            state.status_message = Some(msg);
            true
        }
        Err(err) => {
            state.status_message = None;
            state.error_message = Some(err);
            false
        }
    }
}

pub(crate) fn apply_picked_edition_license_file(
    ws: &mut AppWorkspaceView,
    path: &Path,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let outcome = ws
        .state
        .edition_hooks
        .install_license_file(&ws.state.profile, path);
    if apply_license_install_outcome(
        &mut ws.dialog_host.about,
        ws.state.edition_hooks.as_ref(),
        &ws.state.profile,
        outcome,
    ) {
        ws.state.edition_hooks.configure_session(&mut ws.state.session);
        ws.dialog_host
            .set_input_text("about.license_paste", "", window, cx);
    }
    cx.notify();
}

fn apply_pasted_edition_license(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let raw = ws.dialog_host.about.license_paste_text.clone();
    let outcome = ws
        .state
        .edition_hooks
        .install_license_bytes(&ws.state.profile, raw.as_bytes());
    if apply_license_install_outcome(
        &mut ws.dialog_host.about,
        ws.state.edition_hooks.as_ref(),
        &ws.state.profile,
        outcome,
    ) {
        ws.state.edition_hooks.configure_session(&mut ws.state.session);
        ws.dialog_host
            .set_input_text("about.license_paste", "", window, cx);
    }
    cx.notify();
}

pub(crate) fn parse_windows_ver_output(output: &str, arch: &str) -> String {
    for token in output.split_whitespace() {
        let trimmed = token.trim_matches(|ch: char| !ch.is_ascii_digit() && ch != '.');
        let mut parts = trimmed.split('.');
        if let (Some(maj_s), Some(min_s), Some(bld_s)) = (parts.next(), parts.next(), parts.next())
            && let (Ok(major), Ok(minor), Ok(build)) = (
                maj_s.parse::<u32>(),
                min_s.parse::<u32>(),
                bld_s.parse::<u32>(),
            )
        {
            if major == 10 && minor == 0 {
                let edition = if build >= 22_000 {
                    "Windows 11"
                } else {
                    "Windows 10"
                };
                return format!("{edition} (build {build}, {arch})");
            }
            return format!("Windows {major}.{minor} (build {build}, {arch})");
        }
    }
    format!("Windows ({arch})")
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

#[must_use]
pub(crate) fn detect_os_info() -> String {
    static OS_INFO: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    OS_INFO.get_or_init(detect_os_info_uncached).clone()
}

#[must_use]
pub(crate) fn format_about_info_with_extras(
    version: &str,
    build_date: &str,
    os_info: &str,
    extra_lines: &[String],
    cat: &Catalog,
) -> String {
    let ver_line = fmt_key(
        cat,
        "about.versionFreeBuild",
        &[("version", version), ("date", build_date)],
    );
    let os_line = fmt_key(cat, "about.osInfo", &[("os", os_info)]);
    let mut lines = Vec::with_capacity(2 + extra_lines.len());
    lines.push(ver_line);
    for line in extra_lines {
        if !line.trim().is_empty() {
            lines.push(line.clone());
        }
    }
    lines.push(os_line);
    lines.join("\n")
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

pub(super) fn build_about_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let is_dark = should_use_dark_branding(cx);
    let version = env!("CARGO_PKG_VERSION");
    let build_date = env!("ROCX_BUILD_DATE");
    let os_info = detect_os_info();
    let ver_line = fmt_key(
        cat,
        "about.versionFreeBuild",
        &[("version", version), ("date", build_date)],
    );
    let os_line = fmt_key(cat, "about.osInfo", &[("os", &os_info)]);
    let copy_payload = format_about_info_with_extras(
        version,
        build_date,
        &os_info,
        &ws.dialog_host.about.edition_lines,
        cat,
    );

    let mut items = Vec::new();
    if let Some(logo) = render_brand_logo(is_dark, 560, 224, cx) {
        items.push(
            h_flex()
                .w_full()
                .justify_center()
                .pb_2()
                .child(
                    img(ImageSource::Render(logo))
                        .w(px(280.0))
                        .h(px(112.0))
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element(),
        );
    }
    items.push(
        div()
            .text_sm()
            .line_height(px(22.0))
            .font_weight(FontWeight::MEDIUM)
            .child(ver_line)
            .into_any_element(),
    );
    for line in &ws.dialog_host.about.edition_lines {
        if line.trim().is_empty() {
            continue;
        }
        items.push(
            div()
                .text_sm()
                .line_height(px(22.0))
                .text_color(cx.theme().foreground)
                .child(line.clone())
                .into_any_element(),
        );
    }
    items.push(
        div()
            .text_sm()
            .line_height(px(22.0))
            .text_color(cx.theme().muted_foreground)
            .child(os_line)
            .into_any_element(),
    );
    if let Some(license_el) = build_about_license_section(ws, &weak, cx) {
        items.push(license_el);
    }

    let w_copy = weak.clone();
    let w_logs = weak.clone();
    let w_close = weak;
    let logs_tip = ws.state.profile.logs_dir().display().to_string();

    items.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .items_center()
            .gap_2()
            .pt_2()
            .child(
                Button::new("about-copy-info")
                    .outline()
                    .icon(lucide_15_icon(IconName::Copy))
                    .label(cat.translate("about.copyInfo"))
                    .tooltip(cat.translate("about.copyInfo"))
                    .on_click(move |_, _, app| {
                        let payload = copy_payload.clone();
                        let _ = w_copy.update(app, |view, cx| {
                            let c = catalog(view.state.session.locale());
                            cx.write_to_clipboard(ClipboardItem::new_string(payload));
                            view.dialog_host.about.error_message = None;
                            view.dialog_host.about.status_message =
                                Some(c.translate("about.copiedInfo"));
                            cx.notify();
                        });
                    }),
            )
            .child(
                Button::new("about-report-issue")
                    .outline()
                    .icon(lucide_15_icon(IconName::Github))
                    .label(cat.translate("about.reportIssue"))
                    .tooltip(GITHUB_NEW_ISSUE_URL)
                    .on_click(move |_, _, app| {
                        app.open_url(GITHUB_NEW_ISSUE_URL);
                    }),
            )
            .child(
                Button::new("about-open-logs")
                    .outline()
                    .icon(lucide_15_icon(IconName::FolderOpen))
                    .label(cat.translate("about.openLogs"))
                    .tooltip(logs_tip)
                    .on_click(move |_, _, app| {
                        let _ = w_logs.update(app, |view, cx| {
                            let c = catalog(view.state.session.locale());
                            match view
                                .state
                                .profile
                                .ensure_logs_dir()
                                .map_err(|err| err.to_string())
                                .and_then(|dir| {
                                    open_folder_in_file_manager(&dir).map_err(|err| err.to_string())
                                }) {
                                Ok(()) => {
                                    view.dialog_host.about.error_message = None;
                                    view.dialog_host.about.status_message = None;
                                }
                                Err(detail) => {
                                    view.dialog_host.about.status_message = None;
                                    view.dialog_host.about.error_message = Some(fmt_key(
                                        c,
                                        "about.openLogsError",
                                        &[("detail", &detail)],
                                    ));
                                }
                            }
                            cx.notify();
                        });
                    }),
            )
            .into_any_element(),
    );

    items.extend(error_banner(
        ws.dialog_host.about.error_message.as_deref(),
        cx,
    ));
    items.extend(info_banner(
        ws.dialog_host.about.status_message.as_deref(),
        cx,
    ));

    let body = vec![scrollable_dialog_body("about-body-scroll", items)];

    let footer = dialog_footer_close_only(cat, cx, move |window, app| {
        let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
    });
    (body, footer)
}

fn build_about_license_section(
    ws: &AppWorkspaceView,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> Option<AnyElement> {
    let prompt = ws.dialog_host.about.license_prompt.as_ref()?;
    let mut section = v_flex().w_full().gap_2().pt_2();

    if let Some(ref hint) = prompt.status_hint {
        section = section.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(hint.clone()),
        );
    }

    if !ws.dialog_host.about.show_license_import {
        let w_open = weak.clone();
        section = section.child(
            h_flex().child(
                Button::new("about-have-license")
                    .primary()
                    .icon(lucide_15_icon(IconName::FileLock))
                    .label(prompt.button_label.clone())
                    .on_click(move |_, _, app| {
                        let _ = w_open.update(app, |view, cx| {
                            view.dialog_host.about.show_license_import = true;
                            view.dialog_host.about.error_message = None;
                            view.dialog_host.about.status_message = None;
                            cx.notify();
                        });
                    }),
            ),
        );
        return Some(section.into_any_element());
    }

    let can_save = !ws.dialog_host.about.license_paste_text.trim().is_empty();
    let w_pick = weak.clone();
    let w_paste = weak.clone();
    let w_save = weak.clone();
    let w_cancel = weak.clone();

    let card = v_flex()
        .w_full()
        .gap_2()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .child("Import License File or Paste Contents"),
        )
        .child(
            h_flex().child(
                Button::new("about-select-license-file")
                    .small()
                    .outline()
                    .icon(lucide_15_icon(IconName::FolderOpen))
                    .label("Select License File...")
                    .on_click(move |_, window, app| {
                        let _ = w_pick.update(app, |view, cx| {
                            view.open_native_file_dialog(
                                FileDialogKind::ImportEditionLicense,
                                window,
                                cx,
                            );
                        });
                    }),
            ),
        )
        .child(super::input_control_full_width(
            &ws.dialog_host,
            "about.license_paste",
        ))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    Button::new("about-paste-license-clipboard")
                        .small()
                        .outline()
                        .icon(lucide_15_icon(IconName::ClipboardPaste))
                        .label("Paste from Clipboard")
                        .on_click(move |_, window, app| {
                            let _ = w_paste.update(app, |view, cx| {
                                let text = cx
                                    .read_from_clipboard()
                                    .and_then(|item| item.text())
                                    .unwrap_or_default();
                                if text.trim().is_empty() {
                                    view.dialog_host.about.error_message =
                                        Some("Clipboard does not contain license text.".to_owned());
                                } else {
                                    view.dialog_host.about.license_paste_text = text.clone();
                                    view.dialog_host.set_input_text(
                                        "about.license_paste",
                                        &text,
                                        window,
                                        cx,
                                    );
                                    view.dialog_host.about.error_message = None;
                                }
                                cx.notify();
                            });
                        }),
                )
                .child(
                    Button::new("about-save-pasted-license")
                        .small()
                        .primary()
                        .icon(lucide_15_icon(IconName::Check))
                        .label("Save License")
                        .disabled(!can_save)
                        .on_click(move |_, window, app| {
                            let _ = w_save.update(app, |view, cx| {
                                apply_pasted_edition_license(view, window, cx);
                            });
                        }),
                )
                .child(
                    Button::new("about-cancel-license-import")
                        .small()
                        .outline()
                        .label("Cancel")
                        .on_click(move |_, window, app| {
                            let _ = w_cancel.update(app, |view, cx| {
                                view.dialog_host.about.show_license_import = false;
                                view.dialog_host.about.license_paste_text.clear();
                                view.dialog_host.about.error_message = None;
                                view.dialog_host
                                    .set_input_text("about.license_paste", "", window, cx);
                                cx.notify();
                            });
                        }),
                ),
        );

    Some(section.child(card).into_any_element())
}

fn validate_bcp47_tag(raw: &str, cat: &Catalog) -> Result<LanguageTag, String> {
    if raw.len() > 35
        || raw.starts_with('-')
        || raw.ends_with('-')
        || !raw.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(cat.translate("dialogs.validation.invalidNumber"));
    }
    Ok(LanguageTag::parse(raw))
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

fn parse_proof_span_item(session: &EditorSession, val: &Value) -> Option<SpellingSpanItem> {
    let obj = val.as_object()?;
    let paragraph_id = obj.get("paragraphId")?.as_u64()?;
    let start = usize::try_from(obj.get("utf16Start")?.as_u64()?).ok()?;
    let end = usize::try_from(obj.get("utf16End")?.as_u64()?).ok()?;
    let word = extract_paragraph_utf16_word(session, NodeId(paragraph_id), start, end)?;
    let category = obj
        .get("category")
        .cloned()
        .and_then(|v| serde_json::from_value::<ProofCategory>(v).ok())
        .unwrap_or(ProofCategory::Spelling);
    let severity = obj
        .get("severity")
        .cloned()
        .and_then(|v| serde_json::from_value::<ProofSeverity>(v).ok())
        .unwrap_or(ProofSeverity::Error);
    let rule_code = obj
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or("spelling.unknown_word")
        .to_owned();
    let explanation = obj
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let suggestions = obj
        .get("suggestions")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Some(SpellingSpanItem {
        paragraph_id,
        start,
        end,
        word,
        suggestions,
        category,
        severity,
        rule_code,
        explanation,
    })
}

fn extract_paragraph_utf16_word(
    session: &EditorSession,
    paragraph_id: NodeId,
    start: usize,
    end: usize,
) -> Option<String> {
    for part in session.package().parts().values() {
        if let Some(el) = find_element_in_part(part, paragraph_id) {
            let text = project_final_paragraph_text(el);
            let units: Vec<u16> = text.encode_utf16().collect();
            if start <= end && end <= units.len() {
                return String::from_utf16(&units[start..end]).ok();
            }
        }
    }
    None
}

#[cfg(test)]
mod tests;
