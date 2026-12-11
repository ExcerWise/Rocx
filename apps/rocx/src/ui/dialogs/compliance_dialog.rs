#![forbid(unsafe_code)]

//! Compliance Overview, Settings, and Confirmation dialogs.

use std::collections::BTreeMap;
use std::path::Path;

use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, FontWeight, IntoElement as _, ParentElement as _, Styled as _,
    WeakEntity, Window, div, px,
};
use rocx_commands::EditorSession;
use rocx_contracts::{
    ComplianceConfig, ComplianceDomain, CompliancePackInfo, ComplianceRuleSummary,
    DictionaryPackSource,
};
use rocx_i18n::Catalog;
use rocx_proof::LanguageTag;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::native_io::FileDialogKind;
use crate::profile::{
    ProfilePaths, install_and_persist_user_compliance_pack, remove_and_delete_user_compliance_pack,
};
use crate::state::ActiveDialog;
use crate::ui::AppWorkspaceView;
use crate::ui::canvas_interaction::ContextMenuComplianceDiagnostic;

use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, close_active_modal, cmd_req, error_banner, fmt_key, form_row,
    info_banner, input_control_full_width, option_pill, render_checkbox_line,
    render_dropdown_index_selector, render_radio_selector, section_heading,
};

/// Default window width (in logical pixels) for [`ActiveDialog::Compliance`].
pub(super) const COMPLIANCE_DIALOG_WIDTH_PX: f32 = 760.0;
/// Default window height (in logical pixels) for [`ActiveDialog::Compliance`].
pub(super) const COMPLIANCE_DIALOG_HEIGHT_PX: f32 = 620.0;
/// Default window width (in logical pixels) for [`ActiveDialog::ComplianceCorrect`].
pub(super) const COMPLIANCE_CORRECT_DIALOG_WIDTH_PX: f32 = 540.0;
/// Default window height (in logical pixels) for [`ActiveDialog::ComplianceCorrect`].
pub(super) const COMPLIANCE_CORRECT_DIALOG_HEIGHT_PX: f32 = 400.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ComplianceDialogTab {
    #[default]
    Overview,
    Settings,
}

/// Single diagnostic row displayed in [`ComplianceDialogState`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceIssueItem {
    pub paragraph_id: u64,
    pub utf16_start: u32,
    pub utf16_end: u32,
    pub rule_id: String,
    pub rule_title: String,
    pub domain: ComplianceDomain,
    pub language: String,
    pub message: String,
    pub source_ref: String,
    pub occurrence_hash: u64,
    pub auto_fix_safe: bool,
    pub current_text: String,
    pub context_before: String,
    pub context_after: String,
    pub suggestions: Vec<String>,
    /// Resolved 1-based page number where the finding is laid out.
    #[serde(default)]
    pub page_number: Option<usize>,
}

/// State backing [`ActiveDialog::ComplianceCorrect`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComplianceCorrectDialogState {
    pub paragraph_id: u64,
    pub utf16_start: u32,
    pub utf16_end: u32,
    pub rule_id: String,
    pub rule_title: String,
    pub domain: ComplianceDomain,
    pub language: String,
    pub message: String,
    pub source_ref: String,
    pub occurrence_hash: u64,
    pub current_text: String,
    pub context_before: String,
    pub context_after: String,
    pub suggestions: Vec<String>,
    pub replacement_text: String,
    pub return_to_overview: bool,
    pub error_message: Option<String>,
}

impl Default for ComplianceCorrectDialogState {
    fn default() -> Self {
        Self {
            paragraph_id: 0,
            utf16_start: 0,
            utf16_end: 0,
            rule_id: String::new(),
            rule_title: String::new(),
            domain: ComplianceDomain::Writing,
            language: String::new(),
            message: String::new(),
            source_ref: String::new(),
            occurrence_hash: 0,
            current_text: String::new(),
            context_before: String::new(),
            context_after: String::new(),
            suggestions: Vec::new(),
            replacement_text: String::new(),
            return_to_overview: false,
            error_message: None,
        }
    }
}

impl ComplianceCorrectDialogState {
    /// Builds confirmation dialog state from a canvas right-click diagnostic.
    #[must_use]
    pub fn from_context_issue(issue: &ContextMenuComplianceDiagnostic) -> Self {
        Self {
            paragraph_id: issue.paragraph_id,
            utf16_start: issue.utf16_start,
            utf16_end: issue.utf16_end,
            rule_id: issue.rule_id.clone(),
            rule_title: issue.rule_title.clone(),
            domain: issue.domain,
            language: issue.language.clone(),
            message: issue.message.clone(),
            source_ref: issue.source_ref.clone(),
            occurrence_hash: issue.occurrence_hash,
            current_text: issue.current_text.clone(),
            context_before: issue.context_before.clone(),
            context_after: issue.context_after.clone(),
            suggestions: issue.suggestions.clone(),
            replacement_text: issue.suggestions.first().cloned().unwrap_or_default(),
            return_to_overview: false,
            error_message: None,
        }
    }

    /// Builds confirmation dialog state from a Compliance Overview issue row.
    #[must_use]
    pub fn from_overview_issue(issue: &ComplianceIssueItem) -> Self {
        Self {
            paragraph_id: issue.paragraph_id,
            utf16_start: issue.utf16_start,
            utf16_end: issue.utf16_end,
            rule_id: issue.rule_id.clone(),
            rule_title: issue.rule_title.clone(),
            domain: issue.domain,
            language: issue.language.clone(),
            message: issue.message.clone(),
            source_ref: issue.source_ref.clone(),
            occurrence_hash: issue.occurrence_hash,
            current_text: issue.current_text.clone(),
            context_before: issue.context_before.clone(),
            context_after: issue.context_after.clone(),
            suggestions: issue.suggestions.clone(),
            replacement_text: issue.suggestions.first().cloned().unwrap_or_default(),
            return_to_overview: true,
            error_message: None,
        }
    }

    /// Executes `proof.applyComplianceFix` on `session`.
    pub fn apply_fix(&mut self, session: &mut EditorSession) -> Result<(), String> {
        let mut params = json!({
            "paragraphId": self.paragraph_id,
            "start": self.utf16_start,
            "end": self.utf16_end,
            "replacement": self.replacement_text,
        });
        if !self.current_text.is_empty() {
            params["expectedText"] = Value::String(self.current_text.clone());
        }
        session
            .execute_command(cmd_req("proof.applyComplianceFix", params))
            .map_err(|e| e.to_string())?;
        self.error_message = None;
        Ok(())
    }

    /// Executes `proof.ignoreComplianceOccurrence` (`"Don't check this"`) on `session`.
    pub fn ignore_occurrence(&mut self, session: &mut EditorSession) -> Result<(), String> {
        session
            .execute_command(cmd_req(
                "proof.ignoreComplianceOccurrence",
                json!({
                    "paragraphId": self.paragraph_id,
                    "ruleId": self.rule_id,
                    "occurrenceHash": self.occurrence_hash,
                }),
            ))
            .map_err(|e| e.to_string())?;
        self.error_message = None;
        Ok(())
    }
}

/// State backing [`ActiveDialog::Compliance`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ComplianceDialogState {
    pub active_tab: ComplianceDialogTab,
    pub domain_filter: Option<ComplianceDomain>,
    pub issues: Vec<ComplianceIssueItem>,
    pub detected_languages: BTreeMap<String, usize>,
    pub summary_total: usize,
    pub summary_writing: usize,
    pub summary_orthography: usize,
    pub summary_typography: usize,
    pub ignored_count: usize,
    pub config: ComplianceConfig,
    pub packs: Vec<CompliancePackInfo>,
    pub selected_pack_language: Option<String>,
    pub rules: Vec<ComplianceRuleSummary>,
    pub status_message: Option<String>,
    pub error_message: Option<String>,
}

/// Selects safe auto-fixable issues ordered per paragraph in descending `utf16_start`
/// order while skipping overlapping ranges.
#[must_use]
pub fn select_safe_batch_fixes(issues: &[ComplianceIssueItem]) -> Vec<ComplianceIssueItem> {
    let mut candidates: Vec<ComplianceIssueItem> = issues
        .iter()
        .filter(|issue| {
            issue.auto_fix_safe
                && issue.utf16_start < issue.utf16_end
                && issue.suggestions.first().is_some_and(|s| !s.is_empty())
        })
        .cloned()
        .collect();
    candidates.sort_by(|a, b| {
        a.paragraph_id
            .cmp(&b.paragraph_id)
            .then_with(|| b.utf16_start.cmp(&a.utf16_start))
            .then_with(|| b.utf16_end.cmp(&a.utf16_end))
    });

    let mut out = Vec::with_capacity(candidates.len());
    let mut current_para: Option<(u64, u32)> = None;
    for issue in candidates {
        match current_para {
            Some((pid, accepted_start)) if pid == issue.paragraph_id => {
                if issue.utf16_end <= accepted_start {
                    current_para = Some((pid, issue.utf16_start));
                    out.push(issue);
                }
            }
            _ => {
                current_para = Some((issue.paragraph_id, issue.utf16_start));
                out.push(issue);
            }
        }
    }
    out
}

impl ComplianceDialogState {
    /// Initializes Compliance dialog state by inspecting `session`.
    #[must_use]
    pub fn from_session(session: &mut EditorSession) -> Self {
        let mut st = Self::default();
        st.refresh_from_session(session);
        st
    }

    /// Re-runs `proof.checkCompliance` and `proof.getComplianceConfig`.
    pub fn refresh_from_session(&mut self, session: &mut EditorSession) {
        if let Ok(report) = session.execute_command(cmd_req("proof.checkCompliance", json!({}))) {
            let mut issues: Vec<ComplianceIssueItem> =
                serde_json::from_value(report.data["issues"].clone()).unwrap_or_default();
            populate_issue_page_numbers(session, &mut issues);
            self.issues = issues;
            self.detected_languages =
                serde_json::from_value(report.data["detectedLanguages"].clone())
                    .unwrap_or_default();
            self.summary_total = report.data["summary"]["total"].as_u64().unwrap_or(0) as usize;
            self.summary_writing = report.data["summary"]["writing"].as_u64().unwrap_or(0) as usize;
            self.summary_orthography =
                report.data["summary"]["orthography"].as_u64().unwrap_or(0) as usize;
            self.summary_typography =
                report.data["summary"]["typography"].as_u64().unwrap_or(0) as usize;
            self.ignored_count =
                report.data["summary"]["ignoredCount"].as_u64().unwrap_or(0) as usize;
        }
        if let Ok(cfg_out) =
            session.execute_command(cmd_req("proof.getComplianceConfig", json!({})))
        {
            if let Ok(cfg) = serde_json::from_value(cfg_out.data["config"].clone()) {
                self.config = cfg;
            }
            self.packs = serde_json::from_value(cfg_out.data["packs"].clone()).unwrap_or_default();
            self.rules = serde_json::from_value(cfg_out.data["rules"].clone()).unwrap_or_default();
            self.ignored_count = cfg_out.data["ignoredOccurrenceCount"]
                .as_u64()
                .map_or(self.ignored_count, |v| v as usize);
        }
        self.ensure_selected_pack();
    }

    fn ensure_selected_pack(&mut self) {
        let valid = self
            .selected_pack_language
            .as_deref()
            .is_some_and(|sel| self.packs.iter().any(|p| p.language == sel));
        if valid {
            return;
        }
        self.selected_pack_language = self
            .detected_languages
            .keys()
            .find(|lang| self.packs.iter().any(|p| p.language == lang.as_str()))
            .cloned()
            .or_else(|| self.packs.first().map(|p| p.language.clone()));
    }

    /// Returns issues matching the current domain filter.
    #[must_use]
    pub fn filtered_issues(&self) -> Vec<&ComplianceIssueItem> {
        self.issues
            .iter()
            .filter(|issue| self.domain_filter.is_none_or(|d| issue.domain == d))
            .collect()
    }

    /// Applies all non-overlapping safe suggestions visible under the active filter.
    pub fn apply_all_safe(&mut self, session: &mut EditorSession) -> Result<usize, String> {
        let visible: Vec<ComplianceIssueItem> =
            self.filtered_issues().into_iter().cloned().collect();
        let batch = select_safe_batch_fixes(&visible);
        let mut applied = 0usize;
        for issue in batch {
            let Some(rep) = issue.suggestions.first() else {
                continue;
            };
            let mut params = json!({
                "paragraphId": issue.paragraph_id,
                "start": issue.utf16_start,
                "end": issue.utf16_end,
                "replacement": rep,
            });
            if !issue.current_text.is_empty() {
                params["expectedText"] = Value::String(issue.current_text.clone());
            }
            if session
                .execute_command(cmd_req("proof.applyComplianceFix", params))
                .is_ok()
            {
                applied += 1;
            }
        }
        self.error_message = None;
        self.refresh_from_session(session);
        Ok(applied)
    }

    /// Ignores a single compliance occurrence from the Overview list and refreshes.
    pub fn ignore_issue(
        &mut self,
        session: &mut EditorSession,
        issue: &ComplianceIssueItem,
    ) -> Result<(), String> {
        session
            .execute_command(cmd_req(
                "proof.ignoreComplianceOccurrence",
                json!({
                    "paragraphId": issue.paragraph_id,
                    "ruleId": issue.rule_id,
                    "occurrenceHash": issue.occurrence_hash,
                }),
            ))
            .map_err(|e| e.to_string())?;
        self.error_message = None;
        self.refresh_from_session(session);
        Ok(())
    }

    /// Clears all session-ignored occurrences and refreshes.
    pub fn reset_ignored(&mut self, session: &mut EditorSession) -> Result<(), String> {
        session
            .execute_command(cmd_req(
                "proof.clearIgnoredComplianceOccurrences",
                json!({}),
            ))
            .map_err(|e| e.to_string())?;
        self.error_message = None;
        self.refresh_from_session(session);
        Ok(())
    }

    /// Moves editor selection onto the flagged range.
    pub fn jump_to_issue(
        &self,
        session: &mut EditorSession,
        issue: &ComplianceIssueItem,
    ) -> Result<(), String> {
        session
            .execute_command(cmd_req(
                "doc.setSelection",
                json!({
                    "nodeId": issue.paragraph_id,
                    "anchorOffset": issue.utf16_start,
                    "focusNodeId": issue.paragraph_id,
                    "focusOffset": issue.utf16_end,
                }),
            ))
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Enables or disables a single rule in `self.config.disabled_rules`.
    pub fn toggle_rule(&mut self, rule_id: &str, enabled: bool) {
        let trimmed = rule_id.trim();
        if trimmed.is_empty() {
            return;
        }
        if enabled {
            self.config.disabled_rules.remove(trimmed);
        } else {
            self.config.disabled_rules.insert(trimmed.to_owned());
        }
        self.error_message = None;
    }

    /// Persists `self.config` into `session` and refreshes Overview/Settings lists.
    pub fn apply_settings(&mut self, session: &mut EditorSession) -> Result<(), String> {
        let disabled: Vec<String> = self.config.disabled_rules.iter().cloned().collect();
        session
            .execute_command(cmd_req(
                "proof.setComplianceConfig",
                json!({
                    "enabled": self.config.enabled,
                    "checkWriting": self.config.check_writing,
                    "checkOrthography": self.config.check_orthography,
                    "checkTypography": self.config.check_typography,
                    "disabledRules": disabled,
                }),
            ))
            .map_err(|e| e.to_string())?;
        self.error_message = None;
        self.refresh_from_session(session);
        Ok(())
    }

    /// Installs and persists a custom JSON rule package from `path`.
    pub fn install_pack_from_file(
        &mut self,
        profile: &ProfilePaths,
        path: &Path,
        session: &mut EditorSession,
    ) -> Result<CompliancePackInfo, String> {
        let info = install_and_persist_user_compliance_pack(profile, path, session)
            .map_err(|e| e.to_string())?;
        self.selected_pack_language = Some(info.language.clone());
        self.error_message = None;
        self.refresh_from_session(session);
        Ok(info)
    }

    /// Removes a user-installed override package for the selected language.
    pub fn remove_selected_user_pack(
        &mut self,
        profile: &ProfilePaths,
        session: &mut EditorSession,
    ) -> Result<bool, String> {
        let Some(lang_str) = self.selected_pack_language.as_deref() else {
            return Ok(false);
        };
        let tag = LanguageTag::parse(lang_str);
        let removed = remove_and_delete_user_compliance_pack(profile, &tag, session)
            .map_err(|e| e.to_string())?;
        self.error_message = None;
        self.refresh_from_session(session);
        Ok(removed)
    }
}

/// Applies a picked `.json` compliance rule package from the native OS file picker.
pub(crate) fn apply_picked_compliance_pack_file(
    ws: &mut AppWorkspaceView,
    path: &Path,
    _window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let profile = ws.state.profile.clone();
    match ws
        .dialog_host
        .compliance
        .install_pack_from_file(&profile, path, &mut ws.state.session)
    {
        Ok(info) => {
            ws.dialog_host.compliance.status_message = Some(format!(
                "{} (v{}, {} rules)",
                info.language, info.version, info.rule_count
            ));
            ws.invalidate_document_caches();
        }
        Err(err) => {
            ws.dialog_host.compliance.error_message = Some(err);
        }
    }
    cx.notify();
}

fn domain_label(domain: ComplianceDomain, cat: &Catalog) -> String {
    match domain {
        ComplianceDomain::Writing => cat.translate("compliance.domainWriting"),
        ComplianceDomain::Orthography => cat.translate("compliance.domainOrthography"),
        ComplianceDomain::Typography => cat.translate("compliance.domainTypography"),
    }
}

fn domain_badge(domain: ComplianceDomain, cat: &Catalog, cx: &App) -> AnyElement {
    div()
        .px_2()
        .py_0p5()
        .rounded_md()
        .bg(cx.theme().primary.opacity(0.14))
        .text_color(cx.theme().foreground)
        .text_xs()
        .line_height(gpui_kit::relative(1.4))
        .font_weight(FontWeight::SEMIBOLD)
        .child(domain_label(domain, cat))
        .into_any_element()
}

pub(super) fn finish_compliance_correct_dialog(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    if ws.dialog_host.compliance_correct.return_to_overview {
        ws.dialog_host.compliance_correct.return_to_overview = false;
        ws.dialog_host
            .compliance
            .refresh_from_session(&mut ws.state.session);
        ws.dialog_host.pending_preserve_dialog = Some(ActiveDialog::Compliance);
        ws.open_dialog_for_kind(ActiveDialog::Compliance, window, cx);
    } else {
        close_active_modal(ws, window, cx);
    }
}

/// Executes **Confirm** on [`ActiveDialog::ComplianceCorrect`].
pub(super) fn confirm_compliance_correct_action(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    match ws
        .dialog_host
        .compliance_correct
        .apply_fix(&mut ws.state.session)
    {
        Ok(()) => {
            ws.invalidate_document_caches();
            finish_compliance_correct_dialog(ws, window, cx);
        }
        Err(err) => {
            ws.dialog_host.compliance_correct.error_message = Some(err);
            cx.notify();
        }
    }
}

/// Builds body + footer for [`ActiveDialog::ComplianceCorrect`].
pub(super) fn build_compliance_correct_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.compliance_correct;
    let mut body = Vec::new();

    if let Some(banner) = error_banner(st.error_message.as_deref(), cx) {
        body.push(banner);
    }

    let header = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .flex_wrap()
        .gap_2()
        .child(domain_badge(st.domain, cat, cx))
        .child(
            div()
                .text_sm()
                .line_height(gpui_kit::relative(1.4))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(st.rule_title.clone()),
        )
        .child(
            div()
                .px_1p5()
                .py_0p5()
                .rounded_sm()
                .bg(cx.theme().secondary)
                .text_xs()
                .line_height(gpui_kit::relative(1.35))
                .text_color(cx.theme().muted_foreground)
                .child(st.language.clone()),
        );
    body.push(header.into_any_element());

    if !st.message.trim().is_empty() {
        body.extend(info_banner(Some(st.message.as_str()), cx));
    }

    if !st.source_ref.trim().is_empty() {
        body.push(form_row(
            cat.translate("compliance.correctDialog.source"),
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(st.source_ref.clone()),
            cx,
        ));
    }

    let current_preview = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .flex_wrap()
        .gap_1()
        .w_full()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .text_sm()
        .line_height(gpui_kit::relative(1.45))
        .child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(st.context_before.clone()),
        )
        .child(
            div()
                .px_1()
                .rounded_sm()
                .bg(cx.theme().primary.opacity(0.18))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(st.current_text.clone()),
        )
        .child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(st.context_after.clone()),
        );

    body.push(form_row(
        cat.translate("compliance.correctDialog.currentText"),
        current_preview,
        cx,
    ));

    body.push(form_row(
        cat.translate("compliance.correctDialog.correctedText"),
        input_control_full_width(&ws.dialog_host, "compliance.replacement"),
        cx,
    ));

    if st.suggestions.len() > 1 {
        let mut chips = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
        for (idx, sug) in st.suggestions.iter().enumerate() {
            let selected = sug == &st.replacement_text;
            let next_val = sug.clone();
            let w_chip = weak.clone();
            chips = chips.child(
                option_pill(
                    gpui_kit::SharedString::from(format!("compliance-sug-{idx}")),
                    sug.clone(),
                    selected,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w_chip.update(app, |view, cx| {
                        view.dialog_host.compliance_correct.replacement_text = next_val.clone();
                        view.dialog_host.set_input_text(
                            "compliance.replacement",
                            &next_val,
                            window,
                            cx,
                        );
                        cx.notify();
                    });
                }),
            );
        }
        body.push(form_row("", chips, cx));
    }

    let w_cancel = weak.clone();
    let w_ignore = weak.clone();
    let w_confirm = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .w_full()
        .gap_2()
        .child(
            Button::new("compliance-correct-ignore")
                .outline()
                .label(cat.translate("compliance.contextMenu.dontCheckThis"))
                .on_click(move |_, window, app| {
                    let _ = w_ignore.update(app, |view, cx| {
                        match view
                            .dialog_host
                            .compliance_correct
                            .ignore_occurrence(&mut view.state.session)
                        {
                            Ok(()) => {
                                view.invalidate_document_caches();
                                finish_compliance_correct_dialog(view, window, cx);
                            }
                            Err(err) => {
                                view.dialog_host.compliance_correct.error_message = Some(err);
                                cx.notify();
                            }
                        }
                    });
                }),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_2()
                .child(
                    Button::new("compliance-correct-cancel")
                        .outline()
                        .label(cat.translate("compliance.correctDialog.cancel"))
                        .on_click(move |_, window, app| {
                            let _ = w_cancel.update(app, |view, cx| {
                                finish_compliance_correct_dialog(view, window, cx);
                            });
                        }),
                )
                .child(
                    Button::new("compliance-correct-confirm")
                        .primary()
                        .label(cat.translate("compliance.correctDialog.confirm"))
                        .on_click(move |_, window, app| {
                            let _ = w_confirm.update(app, |view, cx| {
                                confirm_compliance_correct_action(view, window, cx);
                            });
                        }),
                ),
        )
        .into_any_element();

    (body, footer)
}

fn build_overview_tab(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let st = &ws.dialog_host.compliance;
    let mut items = Vec::new();

    let langs_summary = if st.detected_languages.is_empty() {
        "-".to_owned()
    } else {
        st.detected_languages
            .iter()
            .map(|(lang, count)| format!("{lang} ({count})"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    items.push(form_row(
        cat.translate("compliance.detectedLanguages"),
        div()
            .text_xs()
            .line_height(gpui_kit::relative(1.4))
            .text_color(cx.theme().foreground)
            .child(langs_summary),
        cx,
    ));

    let visible_issues = st.filtered_issues();
    let visible_owned: Vec<ComplianceIssueItem> = visible_issues.iter().copied().cloned().collect();
    let safe_fix_count = select_safe_batch_fixes(&visible_owned).len();

    let domain_options = compliance_domain_filter_options(st, cat);
    let w_domain = weak.clone();
    let filters_and_actions = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .flex_wrap()
        .justify_between()
        .items_center()
        .gap_2()
        .child(div().flex_1().min_w_0().child(render_radio_selector(
            "comp-domain-radio",
            &domain_options,
            st.domain_filter,
            true,
            move |domain, _, app| {
                let _ = w_domain.update(app, |view, cx| {
                    view.dialog_host.compliance.domain_filter = domain;
                    cx.notify();
                });
            },
            cx,
        )));
    items.push(filters_and_actions.into_any_element());

    let w_verify = weak.clone();
    let w_safe = weak.clone();
    let w_reset = weak.clone();
    let safe_label = if safe_fix_count > 0 {
        format!(
            "{} ({safe_fix_count})",
            cat.translate("compliance.correctAllSafe")
        )
    } else {
        cat.translate("compliance.correctAllSafe")
    };
    let reset_label = fmt_key(
        cat,
        "compliance.resetIgnored",
        &[("count", &st.ignored_count.to_string())],
    );
    let action_bar = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .flex_wrap()
        .gap_2()
        .child(
            Button::new("comp-verify-btn")
                .small()
                .outline()
                .label(cat.translate("compliance.verifyDocument"))
                .on_click(move |_, _, app| {
                    let _ = w_verify.update(app, |view, cx| {
                        view.dialog_host
                            .compliance
                            .refresh_from_session(&mut view.state.session);
                        view.invalidate_document_caches();
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("comp-correct-safe-btn")
                .small()
                .primary()
                .label(safe_label)
                .disabled(safe_fix_count == 0)
                .on_click(move |_, _, app| {
                    let _ = w_safe.update(app, |view, cx| {
                        match view
                            .dialog_host
                            .compliance
                            .apply_all_safe(&mut view.state.session)
                        {
                            Ok(_) => view.invalidate_document_caches(),
                            Err(err) => view.dialog_host.compliance.error_message = Some(err),
                        }
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("comp-reset-ignored-btn")
                .small()
                .outline()
                .label(reset_label)
                .disabled(st.ignored_count == 0)
                .on_click(move |_, _, app| {
                    let _ = w_reset.update(app, |view, cx| {
                        match view
                            .dialog_host
                            .compliance
                            .reset_ignored(&mut view.state.session)
                        {
                            Ok(()) => view.invalidate_document_caches(),
                            Err(err) => view.dialog_host.compliance.error_message = Some(err),
                        }
                        cx.notify();
                    });
                }),
        );
    items.push(action_bar.into_any_element());

    // Bordered outer container prevents the border from scrolling with its inner viewport.
    let list_body: AnyElement = if visible_issues.is_empty() {
        div()
            .w_full()
            .h(px(280.0))
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .line_height(gpui_kit::relative(1.4))
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("compliance.noViolations"))
            .into_any_element()
    } else {
        let mut list = v_flex()
            .w_full()
            .min_w_0()
            .max_h(px(300.0))
            .overflow_y_scrollbar()
            .p_2()
            .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
            .pb_2()
            .gap_2();
        for (idx, issue) in visible_issues.into_iter().enumerate() {
            let sug_preview = issue
                .suggestions
                .first()
                .map(|s| format!(" -> {s}"))
                .unwrap_or_default();
            let issue_correct = issue.clone();
            let issue_jump = issue.clone();
            let issue_ignore = issue.clone();
            let w_corr = weak.clone();
            let w_jump = weak.clone();
            let w_ign = weak.clone();

            let mut header_row = h_flex()
                .flex_row_dir(cx)
                .items_center()
                .flex_wrap()
                .gap_1p5()
                .child(domain_badge(issue.domain, cat, cx))
                .child(
                    div()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.4))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().foreground)
                        .child(issue.rule_title.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.35))
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("[{}] {}", issue.language, issue.source_ref)),
                );
            if let Some(page) = issue.page_number {
                let page_label = fmt_key(
                    cat,
                    "dialogs.convertMaster.pageBadge",
                    &[("page", &page.to_string())],
                );
                header_row = header_row.child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .bg(cx.theme().muted)
                        .text_xs()
                        .line_height(gpui_kit::relative(1.35))
                        .text_color(cx.theme().muted_foreground)
                        .child(page_label),
                );
            }

            let row = v_flex()
                .w_full()
                .min_w_0()
                .p_2()
                .gap_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border.opacity(0.6))
                .bg(cx.theme().secondary.opacity(0.35))
                .child(header_row)
                .child(
                    div()
                        .w_full()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.4))
                        .text_color(cx.theme().foreground)
                        .child(format!(
                            "\"{}\"{} — {}",
                            issue.current_text, sug_preview, issue.message
                        )),
                )
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .justify_flex_end()
                        .gap_1p5()
                        .child(
                            Button::new(gpui_kit::SharedString::from(format!(
                                "comp-row-jump-{idx}"
                            )))
                            .small()
                            .outline()
                            .label(cat.translate("compliance.correctDialog.jumpTo"))
                            .on_click(move |_, window, app| {
                                let _ = w_jump.update(app, |view, cx| {
                                    match view
                                        .dialog_host
                                        .compliance
                                        .jump_to_issue(&mut view.state.session, &issue_jump)
                                    {
                                        Ok(()) => {
                                            view.dialog_host.compliance.error_message = None;
                                            view.state.sync_chrome_from_session();
                                            reveal_selection_in_workspace(view, window, cx);
                                        }
                                        Err(err) => {
                                            view.dialog_host.compliance.error_message = Some(err);
                                        }
                                    }
                                    cx.notify();
                                });
                            }),
                        )
                        .child(
                            Button::new(gpui_kit::SharedString::from(format!(
                                "comp-row-ign-{idx}"
                            )))
                            .small()
                            .outline()
                            .label(cat.translate("compliance.contextMenu.dontCheckThis"))
                            .on_click(move |_, _, app| {
                                let _ = w_ign.update(app, |view, cx| {
                                    match view
                                        .dialog_host
                                        .compliance
                                        .ignore_issue(&mut view.state.session, &issue_ignore)
                                    {
                                        Ok(()) => view.invalidate_document_caches(),
                                        Err(err) => {
                                            view.dialog_host.compliance.error_message = Some(err);
                                        }
                                    }
                                    cx.notify();
                                });
                            }),
                        )
                        .child(
                            Button::new(gpui_kit::SharedString::from(format!(
                                "comp-row-corr-{idx}"
                            )))
                            .small()
                            .primary()
                            .label(cat.translate("compliance.correctDialog.correct"))
                            .on_click(move |_, window, app| {
                                let _ = w_corr.update(app, |view, cx| {
                                    view.dialog_host.compliance_correct =
                                        ComplianceCorrectDialogState::from_overview_issue(
                                            &issue_correct,
                                        );
                                    view.dialog_host.pending_preserve_dialog =
                                        Some(ActiveDialog::ComplianceCorrect);
                                    view.open_dialog_for_kind(
                                        ActiveDialog::ComplianceCorrect,
                                        window,
                                        cx,
                                    );
                                });
                            }),
                        ),
                );
            list = list.child(row);
        }
        list.into_any_element()
    };

    items.push(
        div()
            .w_full()
            .min_w_0()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .overflow_hidden()
            .child(list_body)
            .into_any_element(),
    );

    items
}

fn build_settings_tab(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let st = &ws.dialog_host.compliance;
    let mut items = Vec::new();

    let w_en = weak.clone();
    items.push(render_checkbox_line(
        "comp-set-enabled",
        cat.translate("compliance.enableMonitoring"),
        st.config.enabled,
        move |checked, _, app| {
            let _ = w_en.update(app, |view, cx| {
                view.dialog_host.compliance.config.enabled = *checked;
                cx.notify();
            });
        },
    ));

    let w_wr = weak.clone();
    let w_or = weak.clone();
    let w_ty = weak.clone();
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_4()
            .child(render_checkbox_line(
                "comp-set-writing",
                cat.translate("compliance.domainWriting"),
                st.config.check_writing,
                move |checked, _, app| {
                    let _ = w_wr.update(app, |view, cx| {
                        view.dialog_host.compliance.config.check_writing = *checked;
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "comp-set-orthography",
                cat.translate("compliance.domainOrthography"),
                st.config.check_orthography,
                move |checked, _, app| {
                    let _ = w_or.update(app, |view, cx| {
                        view.dialog_host.compliance.config.check_orthography = *checked;
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "comp-set-typography",
                cat.translate("compliance.domainTypography"),
                st.config.check_typography,
                move |checked, _, app| {
                    let _ = w_ty.update(app, |view, cx| {
                        view.dialog_host.compliance.config.check_typography = *checked;
                        cx.notify();
                    });
                },
            ))
            .into_any_element(),
    );

    items.push(section_heading(cat.translate("compliance.rulePacks"), cx));

    let (pack_labels, pack_selected_idx) =
        compliance_rule_pack_dropdown_options(&st.packs, st.selected_pack_language.as_deref());
    let pack_langs: Vec<String> = st.packs.iter().map(|p| p.language.clone()).collect();
    let w_pk = weak.clone();
    items.push(render_dropdown_index_selector(
        "comp-pack-dd",
        &pack_labels,
        pack_selected_idx,
        220.0,
        move |idx, _, app| {
            if let Some(lang) = pack_langs.get(idx).cloned() {
                let _ = w_pk.update(app, |view, cx| {
                    view.dialog_host.compliance.selected_pack_language = Some(lang);
                    cx.notify();
                });
            }
        },
        cx,
    ));

    let selected_pack = st
        .selected_pack_language
        .as_deref()
        .and_then(|lang| st.packs.iter().find(|p| p.language == lang));
    if let Some(pack) = selected_pack {
        let meta_line = format!(
            "{} (v{}, {} rules) — {}",
            pack.language,
            pack.version,
            pack.rule_count,
            pack.sources.join("; ")
        );
        items.extend(info_banner(Some(meta_line.as_str()), cx));
    }

    let sel_lang = st.selected_pack_language.as_deref();
    let mut rules_list = v_flex()
        .w_full()
        .min_w_0()
        .max_h(px(176.0))
        .overflow_y_scrollbar()
        .p_2()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .pb_2()
        .gap_1p5();
    let mut shown_rules = 0usize;
    for rule in &st.rules {
        if sel_lang.is_some_and(|l| rule.language != l) {
            continue;
        }
        shown_rules += 1;
        let enabled = !st.config.disabled_rules.contains(&rule.id);
        let rule_id = rule.id.clone();
        let w_r = weak.clone();
        let label = format!(
            "[{}] {} ({})",
            domain_label(rule.domain, cat),
            rule.title,
            rule.source_ref
        );
        rules_list = rules_list.child(render_checkbox_line(
            gpui_kit::SharedString::from(format!("comp-rule-{shown_rules}")),
            label,
            enabled,
            move |checked, _, app| {
                let _ = w_r.update(app, |view, cx| {
                    view.dialog_host.compliance.toggle_rule(&rule_id, *checked);
                    cx.notify();
                });
            },
        ));
    }
    items.push(
        div()
            .w_full()
            .min_w_0()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .overflow_hidden()
            .child(rules_list)
            .into_any_element(),
    );

    let is_user_pack = selected_pack.is_some_and(|p| p.source == DictionaryPackSource::User);
    let w_imp = weak.clone();
    let w_rem = weak;
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .justify_between()
            .items_center()
            .gap_2()
            .child(
                Button::new("comp-import-pack")
                    .small()
                    .outline()
                    .label(cat.translate("compliance.importPack"))
                    .on_click(move |_, window, app| {
                        let _ = w_imp.update(app, |view, cx| {
                            view.open_native_file_dialog(
                                FileDialogKind::InstallCompliancePack,
                                window,
                                cx,
                            );
                        });
                    }),
            )
            .child(
                Button::new("comp-remove-pack")
                    .small()
                    .outline()
                    .label(cat.translate("compliance.removePack"))
                    .disabled(!is_user_pack)
                    .on_click(move |_, _, app| {
                        let _ = w_rem.update(app, |view, cx| {
                            let profile = view.state.profile.clone();
                            match view
                                .dialog_host
                                .compliance
                                .remove_selected_user_pack(&profile, &mut view.state.session)
                            {
                                Ok(_) => view.invalidate_document_caches(),
                                Err(err) => view.dialog_host.compliance.error_message = Some(err),
                            }
                            cx.notify();
                        });
                    }),
            )
            .into_any_element(),
    );

    items
}

/// Builds body + footer for [`ActiveDialog::Compliance`].
fn populate_issue_page_numbers(session: &mut EditorSession, issues: &mut [ComplianceIssueItem]) {
    let _ = session.ensure_layout();
    let Some(layout) = session.cached_layout().cloned() else {
        return;
    };
    let main_part = session.package().main_part_id().clone();
    for issue in issues {
        let node_id = rocx_contracts::NodeId(issue.paragraph_id);
        let page_idx = rocx_layout::caret_at(
            &layout,
            &rocx_layout::CaretPosition {
                part_id: main_part.clone(),
                paragraph_id: node_id,
                utf16_offset: issue.utf16_start,
            },
        )
        .map(|caret| caret.page_index)
        .or_else(|| layout.page_indices_for_paragraph(node_id).first().copied());
        issue.page_number = page_idx.map(|idx| idx + 1);
    }
}

fn reveal_selection_in_workspace(
    view: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let _ = view.scroll_to_selection_after_navigation();
    if let Some(ws_handle) = view.dialog_host.workspace_window_handle
        && ws_handle != window.window_handle()
    {
        super::run_on_workspace_window(view, cx, |ws, ws_win, ws_cx| {
            let _ = ws.scroll_to_selection_after_navigation();
            ws.canvas_view
                .update(ws_cx, |cv, cv_cx| cv.notify_ime_and_selection(ws_win, cv_cx));
            ws_win.refresh();
            ws_cx.notify();
        });
    } else {
        view.canvas_view
            .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
        window.refresh();
    }
}

#[must_use]
pub(super) fn compliance_domain_filter_options(
    st: &ComplianceDialogState,
    cat: &Catalog,
) -> [(Option<ComplianceDomain>, String); 4] {
    [
        (
            None,
            format!(
                "{} ({})",
                cat.translate("compliance.filterAll"),
                st.summary_total
            ),
        ),
        (
            Some(ComplianceDomain::Writing),
            format!(
                "{} ({})",
                cat.translate("compliance.domainWriting"),
                st.summary_writing
            ),
        ),
        (
            Some(ComplianceDomain::Orthography),
            format!(
                "{} ({})",
                cat.translate("compliance.domainOrthography"),
                st.summary_orthography
            ),
        ),
        (
            Some(ComplianceDomain::Typography),
            format!(
                "{} ({})",
                cat.translate("compliance.domainTypography"),
                st.summary_typography
            ),
        ),
    ]
}

#[must_use]
pub(super) fn compliance_rule_pack_dropdown_options(
    packs: &[CompliancePackInfo],
    selected_language: Option<&str>,
) -> (Vec<String>, Option<usize>) {
    let labels: Vec<String> = packs
        .iter()
        .map(|pack| {
            if pack.source == DictionaryPackSource::Bundled {
                pack.language.clone()
            } else {
                format!("{} *", pack.language)
            }
        })
        .collect();
    let selected_idx =
        selected_language.and_then(|lang| packs.iter().position(|p| p.language == lang));
    (labels, selected_idx)
}

pub(super) fn build_compliance_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.compliance;
    let mut body = Vec::new();

    if let Some(banner) = error_banner(st.error_message.as_deref(), cx) {
        body.push(banner);
    } else if let Some(info) = info_banner(st.status_message.as_deref(), cx) {
        body.push(info);
    }

    let w_ov = weak.clone();
    let w_set = weak.clone();
    let tabs = h_flex()
        .flex_row_dir(cx)
        .gap_2()
        .child(
            option_pill(
                "comp-tab-overview",
                cat.translate("compliance.tabOverview"),
                st.active_tab == ComplianceDialogTab::Overview,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_ov.update(app, |view, cx| {
                    view.dialog_host.compliance.active_tab = ComplianceDialogTab::Overview;
                    view.dialog_host
                        .compliance
                        .refresh_from_session(&mut view.state.session);
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill(
                "comp-tab-settings",
                cat.translate("compliance.tabSettings"),
                st.active_tab == ComplianceDialogTab::Settings,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_set.update(app, |view, cx| {
                    view.dialog_host.compliance.active_tab = ComplianceDialogTab::Settings;
                    cx.notify();
                });
            }),
        );
    body.push(tabs.into_any_element());

    match st.active_tab {
        ComplianceDialogTab::Overview => {
            body.extend(build_overview_tab(ws, weak.clone(), cat, cx));
        }
        ComplianceDialogTab::Settings => {
            body.extend(build_settings_tab(ws, weak.clone(), cat, cx));
        }
    }

    let w_close = weak.clone();
    let w_apply = weak;
    let footer = if st.active_tab == ComplianceDialogTab::Settings {
        super::dialog_footer_ok_cancel(
            cat,
            cx,
            move |window, app| {
                let _ = w_apply.update(app, |view, cx| {
                    match view
                        .dialog_host
                        .compliance
                        .apply_settings(&mut view.state.session)
                    {
                        Ok(()) => {
                            view.state.sync_chrome_from_session();
                            let _ = view
                                .state
                                .settings
                                .save(&view.state.profile.settings_path());
                            view.invalidate_document_caches();
                            close_active_modal(view, window, cx);
                        }
                        Err(err) => {
                            view.dialog_host.compliance.error_message = Some(err);
                            cx.notify();
                        }
                    }
                });
            },
            move |window, app| {
                let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
            },
        )
    } else {
        super::dialog_footer_close_only(cat, cx, move |window, app| {
            let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
        })
    };

    (body, footer)
}

#[cfg(test)]
mod tests {
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::{CommandId, ComplianceDomain};
    use serde_json::json;

    use super::{
        ComplianceCorrectDialogState, ComplianceDialogState, ComplianceIssueItem,
        select_safe_batch_fixes,
    };
    use crate::ui::canvas_interaction::ContextMenuComplianceDiagnostic;

    #[test]
    fn correct_dialog_state_applies_fix_and_ignores_cleanly() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "The colour--in order to draft." }),
            ))
            .unwrap();

        let state = ComplianceDialogState::from_session(&mut session);
        assert!(state.issues.len() >= 2);
        let first = state.issues[0].clone();

        let mut st = ComplianceCorrectDialogState::from_overview_issue(&first);
        assert!(st.return_to_overview);
        assert!(!st.replacement_text.is_empty());
        st.apply_fix(&mut session).expect("apply fix");

        let refreshed = ComplianceDialogState::from_session(&mut session);
        assert!(!refreshed.issues.iter().any(|i| i.rule_id == first.rule_id));

        let remaining = refreshed.issues[0].clone();
        let mut ctx_st =
            ComplianceCorrectDialogState::from_context_issue(&ContextMenuComplianceDiagnostic {
                paragraph_id: remaining.paragraph_id,
                utf16_start: remaining.utf16_start,
                utf16_end: remaining.utf16_end,
                rule_id: remaining.rule_id.clone(),
                rule_title: remaining.rule_title.clone(),
                domain: remaining.domain,
                language: remaining.language.clone(),
                message: remaining.message.clone(),
                source_ref: remaining.source_ref.clone(),
                occurrence_hash: remaining.occurrence_hash,
                current_text: remaining.current_text.clone(),
                context_before: remaining.context_before.clone(),
                context_after: remaining.context_after.clone(),
                suggestions: remaining.suggestions.clone(),
            });
        assert!(!ctx_st.return_to_overview);
        ctx_st
            .ignore_occurrence(&mut session)
            .expect("ignore occurrence");

        let mut after_ignore = ComplianceDialogState::from_session(&mut session);
        assert_eq!(after_ignore.ignored_count, 1);
        after_ignore
            .reset_ignored(&mut session)
            .expect("reset ignored");
        assert_eq!(after_ignore.ignored_count, 0);
    }

    #[test]
    fn select_safe_batch_fixes_sorts_descending_and_skips_overlaps() {
        let mk = |pid: u64, s: u32, e: u32, safe: bool| ComplianceIssueItem {
            paragraph_id: pid,
            utf16_start: s,
            utf16_end: e,
            rule_id: format!("r.{s}.{e}"),
            rule_title: "Rule".to_owned(),
            domain: ComplianceDomain::Typography,
            language: "en-US".to_owned(),
            message: "Msg".to_owned(),
            source_ref: "Ref".to_owned(),
            occurrence_hash: u64::from(s) + 1,
            auto_fix_safe: safe,
            current_text: "x".to_owned(),
            context_before: String::new(),
            context_after: String::new(),
            suggestions: vec!["y".to_owned()],
            page_number: None,
        };
        let picked = select_safe_batch_fixes(&[
            mk(1, 2, 6, true),
            mk(1, 4, 9, true), // overlaps [2,6) -> [4,9) kept first, [2,6) skipped
            mk(1, 12, 15, true), // safe after
            mk(1, 20, 24, false), // unsafe -> skipped
            mk(2, 0, 3, true),
        ]);
        let coords: Vec<(u64, u32, u32)> = picked
            .iter()
            .map(|i| (i.paragraph_id, i.utf16_start, i.utf16_end))
            .collect();
        assert_eq!(coords, vec![(1, 12, 15), (1, 4, 9), (2, 0, 3)]);
    }

    #[test]
    fn overview_and_settings_batch_fix_filter_and_toggle_work() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "The colour and centre--in order to work." }),
            ))
            .unwrap();

        let mut st = ComplianceDialogState::from_session(&mut session);
        assert_eq!(st.packs.len(), 18);
        assert!(!st.rules.is_empty());

        st.domain_filter = Some(ComplianceDomain::Writing);
        assert!(
            st.filtered_issues()
                .iter()
                .all(|i| i.domain == ComplianceDomain::Writing)
        );
        st.domain_filter = None;

        let applied = st.apply_all_safe(&mut session).expect("apply all safe");
        assert!(applied >= 2);

        let target_rule = st.rules[0].id.clone();
        st.toggle_rule(&target_rule, false);
        st.config.check_writing = false;
        st.apply_settings(&mut session).expect("apply settings");
        assert!(!session.proof().compliance_config().check_writing);
        assert!(
            session
                .proof()
                .compliance_config()
                .disabled_rules
                .contains(&target_rule)
        );
    }

    #[test]
    fn compliance_domain_filter_radio_and_rule_pack_dropdown_helpers_work() {
        use rocx_contracts::{CompliancePackInfo, DictionaryPackSource};

        let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
        let st = ComplianceDialogState {
            summary_total: 12,
            summary_writing: 5,
            summary_orthography: 4,
            summary_typography: 3,
            ..Default::default()
        };
        let opts = super::compliance_domain_filter_options(&st, cat);
        assert_eq!(opts.len(), 4);
        assert_eq!(opts[0].0, None);
        assert!(opts[0].1.contains("(12)"));
        assert_eq!(opts[1].0, Some(ComplianceDomain::Writing));
        assert!(opts[1].1.contains("(5)"));
        assert_eq!(opts[2].0, Some(ComplianceDomain::Orthography));
        assert!(opts[2].1.contains("(4)"));
        assert_eq!(opts[3].0, Some(ComplianceDomain::Typography));
        assert!(opts[3].1.contains("(3)"));

        let packs = vec![
            CompliancePackInfo {
                language: "en-US".to_owned(),
                version: "1.0".to_owned(),
                rule_count: 10,
                writing_count: 4,
                orthography_count: 3,
                typography_count: 3,
                sources: Vec::new(),
                source: DictionaryPackSource::Bundled,
            },
            CompliancePackInfo {
                language: "fr-FR".to_owned(),
                version: "1.0".to_owned(),
                rule_count: 8,
                writing_count: 3,
                orthography_count: 3,
                typography_count: 2,
                sources: Vec::new(),
                source: DictionaryPackSource::User,
            },
        ];
        let (labels, sel) = super::compliance_rule_pack_dropdown_options(&packs, Some("fr-FR"));
        assert_eq!(labels, vec!["en-US".to_owned(), "fr-FR *".to_owned()]);
        assert_eq!(sel, Some(1));

        let (empty_labels, empty_sel) = super::compliance_rule_pack_dropdown_options(&[], None);
        assert!(empty_labels.is_empty());
        assert_eq!(empty_sel, None);
    }

    #[test]
    fn jump_to_issue_resolves_page_number_and_scroll_target_across_pages() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "The colour on page one." }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertPageBreak").unwrap(),
                json!({}),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Another centre on page two." }),
            ))
            .unwrap();

        let state = ComplianceDialogState::from_session(&mut session);
        let p1_issue = state
            .issues
            .iter()
            .find(|i| i.current_text.eq_ignore_ascii_case("colour"))
            .expect("page 1 compliance issue")
            .clone();
        let p2_issue = state
            .issues
            .iter()
            .find(|i| i.current_text.eq_ignore_ascii_case("centre"))
            .expect("page 2 compliance issue")
            .clone();
        assert_eq!(p1_issue.page_number, Some(1));
        assert_eq!(p2_issue.page_number, Some(2));

        state
            .jump_to_issue(&mut session, &p2_issue)
            .expect("jump to page 2 issue");
        let (_, page2_idx, y2) =
            crate::ui::AppWorkspaceView::resolve_selection_scroll_target(&mut session)
                .expect("scroll target page 2");
        assert_eq!(page2_idx, 1);
        assert!(y2.is_finite() && y2 >= 0.0);

        state
            .jump_to_issue(&mut session, &p1_issue)
            .expect("jump to page 1 issue");
        let (_, page1_idx, y1) =
            crate::ui::AppWorkspaceView::resolve_selection_scroll_target(&mut session)
                .expect("scroll target page 1");
        assert_eq!(page1_idx, 0);
        assert!(y1.is_finite() && y1 >= 0.0);
    }
}
