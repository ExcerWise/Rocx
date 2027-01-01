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
    ComplianceConfig, ComplianceDomain, ComplianceFixAction, CompliancePackInfo,
    ComplianceRuleSummary, DictionaryPackSource,
};
use rocx_i18n::Catalog;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::native_io::{FileDialogKind, open_folder_in_file_manager};
use crate::profile::{
    ProfilePaths, export_compliance_pack_to_file, install_and_persist_user_compliance_pack,
    remove_and_delete_user_compliance_pack_by_id,
};
use crate::state::ActiveDialog;
use crate::ui::AppWorkspaceView;
use crate::ui::canvas_interaction::ContextMenuComplianceDiagnostic;

use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, close_active_modal, cmd_req, error_banner, fmt_key, form_row,
    info_banner, input_control_full_width, option_pill, render_checkbox_line,
    render_checkbox_line_disabled, render_dropdown_index_selector, render_radio_selector,
    section_heading,
};

/// Default window width (in logical pixels) for [`ActiveDialog::Compliance`].
pub(super) const COMPLIANCE_DIALOG_WIDTH_PX: f32 = 760.0;
/// Default window height (in logical pixels) for [`ActiveDialog::Compliance`].
pub(super) const COMPLIANCE_DIALOG_HEIGHT_PX: f32 = 680.0;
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
    #[serde(default)]
    pub pack_id: String,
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
    /// Optional structured auto-fix action for non-text or composite fixes.
    #[serde(default)]
    pub fix_action: Option<ComplianceFixAction>,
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
    pub pack_id: String,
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
    pub fix_action: Option<ComplianceFixAction>,
    pub return_to_overview: bool,
    pub error_message: Option<String>,
}

impl Default for ComplianceCorrectDialogState {
    fn default() -> Self {
        Self {
            paragraph_id: 0,
            utf16_start: 0,
            utf16_end: 0,
            pack_id: String::new(),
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
            fix_action: None,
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
            pack_id: issue.pack_id.clone(),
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
            fix_action: issue.fix_action.clone(),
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
            pack_id: issue.pack_id.clone(),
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
            fix_action: issue.fix_action.clone(),
            return_to_overview: true,
            error_message: None,
        }
    }

    /// Executes `proof.applyComplianceFix` on `session`.
    pub fn apply_fix(&mut self, session: &mut EditorSession) -> Result<(), String> {
        let mut params = match self.fix_action.as_ref() {
            Some(action) if !matches!(action, ComplianceFixAction::ReplaceText { .. }) => json!({
                "paragraphId": self.paragraph_id,
                "start": self.utf16_start,
                "end": self.utf16_end,
                "fixAction": action,
            }),
            _ => json!({
                "paragraphId": self.paragraph_id,
                "start": self.utf16_start,
                "end": self.utf16_end,
                "replacement": self.replacement_text,
            }),
        };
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
    pub summary_layout: usize,
    pub summary_structure: usize,
    pub ignored_count: usize,
    pub config: ComplianceConfig,
    pub packs: Vec<CompliancePackInfo>,
    pub selected_pack_id: Option<String>,
    pub rules: Vec<ComplianceRuleSummary>,
    pub managed_locked: bool,
    pub user_packs_blocked: bool,
    pub status_message: Option<String>,
    pub error_message: Option<String>,
}

mod compliance;
pub use self::compliance::select_safe_batch_fixes;
pub(crate) use self::compliance::{
    apply_exported_compliance_pack_file, apply_picked_compliance_pack_file,
};
pub(super) use self::compliance::{
    build_compliance_correct_dialog, finish_compliance_correct_dialog,
};
use self::compliance::{build_overview_tab, build_settings_tab};

mod compliance_dialog_operations;
pub(super) use self::compliance_dialog_operations::{
    build_compliance_dialog, compliance_domain_filter_options,
    compliance_rule_pack_dropdown_options,
};
use self::compliance_dialog_operations::{
    populate_issue_page_numbers, reveal_selection_in_workspace,
};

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
            self.summary_layout = report.data["summary"]["layout"].as_u64().unwrap_or(0) as usize;
            self.summary_structure =
                report.data["summary"]["structure"].as_u64().unwrap_or(0) as usize;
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
        self.managed_locked = session.proof().is_managed_compliance_locked();
        self.user_packs_blocked = session.policy().block_user_compliance_packs;
        self.ensure_selected_pack();
    }

    fn ensure_selected_pack(&mut self) {
        let valid = self
            .selected_pack_id
            .as_deref()
            .is_some_and(|sel| self.packs.iter().any(|p| p.id == sel));
        if valid {
            return;
        }
        self.selected_pack_id = self
            .detected_languages
            .keys()
            .find_map(|lang| {
                self.packs
                    .iter()
                    .find(|p| p.language == lang.as_str())
                    .map(|p| p.id.clone())
            })
            .or_else(|| self.packs.first().map(|p| p.id.clone()));
    }

    /// Returns issues matching the current domain filter.
    #[must_use]
    pub fn filtered_issues(&self) -> Vec<&ComplianceIssueItem> {
        self.issues
            .iter()
            .filter(|issue| self.domain_filter.is_none_or(|d| issue.domain == d))
            .collect()
    }

    /// Applies all non-overlapping safe fixes visible under the active filter in offset-safe phase order.
    pub fn apply_all_safe(&mut self, session: &mut EditorSession) -> Result<usize, String> {
        let visible: Vec<ComplianceIssueItem> =
            self.filtered_issues().into_iter().cloned().collect();
        let batch = select_safe_batch_fixes(&visible);
        let mut applied = 0usize;
        for issue in batch {
            let mut params = match issue.fix_action.as_ref() {
                Some(action) if !matches!(action, ComplianceFixAction::ReplaceText { .. }) => {
                    json!({
                        "paragraphId": issue.paragraph_id,
                        "start": issue.utf16_start,
                        "end": issue.utf16_end,
                        "fixAction": action,
                    })
                }
                _ => {
                    let Some(rep) = issue.suggestions.first() else {
                        continue;
                    };
                    json!({
                        "paragraphId": issue.paragraph_id,
                        "start": issue.utf16_start,
                        "end": issue.utf16_end,
                        "replacement": rep,
                    })
                }
            };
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

    /// Returns whether `rule` is currently checked under `self.config` (honoring opt-in defaults).
    #[must_use]
    pub fn effective_rule_checked(&self, rule: &ComplianceRuleSummary) -> bool {
        if rule.locked {
            return true;
        }
        if self.config.enabled_rules.contains(&rule.id) {
            true
        } else if self.config.disabled_rules.contains(&rule.id) {
            false
        } else {
            rule.enabled_by_default
        }
    }

    /// Toggles a rule relative to its `enabled_by_default` value so opt-in rules persist in `enabled_rules`.
    pub fn toggle_rule_with_default(
        &mut self,
        rule_id: &str,
        enabled_by_default: bool,
        checked: bool,
    ) {
        let trimmed = rule_id.trim();
        if trimmed.is_empty() {
            return;
        }
        self.config.enabled_rules.remove(trimmed);
        self.config.disabled_rules.remove(trimmed);
        if checked != enabled_by_default {
            if checked {
                self.config.enabled_rules.insert(trimmed.to_owned());
            } else {
                self.config.disabled_rules.insert(trimmed.to_owned());
            }
        }
        self.error_message = None;
    }

    /// Enables or disables a single default-on rule in `self.config`.
    pub fn toggle_rule(&mut self, rule_id: &str, enabled: bool) {
        self.toggle_rule_with_default(rule_id, true, enabled);
    }

    /// Returns whether `pack` is currently checked under `self.config` (honoring opt-in defaults and policy locks).
    #[must_use]
    pub fn effective_pack_checked(&self, pack: &CompliancePackInfo) -> bool {
        if pack.locked {
            return true;
        }
        if self.config.enabled_packs.contains(&pack.id) {
            true
        } else if self.config.disabled_packs.contains(&pack.id) {
            false
        } else {
            pack.enabled_by_default
        }
    }

    /// Toggles a pack relative to its `enabled_by_default` value, ignoring policy-locked packs.
    pub fn toggle_pack(&mut self, pack: &CompliancePackInfo, checked: bool) {
        if pack.locked {
            return;
        }
        self.config.enabled_packs.remove(&pack.id);
        self.config.disabled_packs.remove(&pack.id);
        if checked != pack.enabled_by_default {
            if checked {
                self.config.enabled_packs.insert(pack.id.clone());
            } else {
                self.config.disabled_packs.insert(pack.id.clone());
            }
        }
        self.error_message = None;
    }

    /// Persists `self.config` into `session` and refreshes Overview/Settings lists.
    pub fn apply_settings(&mut self, session: &mut EditorSession) -> Result<(), String> {
        let disabled_rules: Vec<String> = self.config.disabled_rules.iter().cloned().collect();
        let enabled_rules: Vec<String> = self.config.enabled_rules.iter().cloned().collect();
        let disabled_packs: Vec<String> = self.config.disabled_packs.iter().cloned().collect();
        let enabled_packs: Vec<String> = self.config.enabled_packs.iter().cloned().collect();
        session
            .execute_command(cmd_req(
                "proof.setComplianceConfig",
                json!({
                    "enabled": self.config.enabled,
                    "checkWriting": self.config.check_writing,
                    "checkOrthography": self.config.check_orthography,
                    "checkTypography": self.config.check_typography,
                    "checkLayout": self.config.check_layout,
                    "checkStructure": self.config.check_structure,
                    "disabledRules": disabled_rules,
                    "enabledRules": enabled_rules,
                    "disabledPacks": disabled_packs,
                    "enabledPacks": enabled_packs,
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
        self.selected_pack_id = Some(info.id.clone());
        self.error_message = None;
        self.refresh_from_session(session);
        Ok(info)
    }

    /// Removes a user-installed compliance pack by its selected pack ID.
    pub fn remove_selected_user_pack(
        &mut self,
        profile: &ProfilePaths,
        session: &mut EditorSession,
    ) -> Result<bool, String> {
        let Some(pack_id) = self.selected_pack_id.clone() else {
            return Ok(false);
        };
        let removed = remove_and_delete_user_compliance_pack_by_id(profile, &pack_id, session)
            .map_err(|e| e.to_string())?;
        self.error_message = None;
        self.refresh_from_session(session);
        Ok(removed)
    }

    /// Exports the specified compliance pack JSON to `dest_path`.
    pub fn export_pack_to_file(
        &mut self,
        profile: &ProfilePaths,
        pack_id: &str,
        dest_path: &Path,
        session: &EditorSession,
    ) -> Result<std::path::PathBuf, String> {
        let written = export_compliance_pack_to_file(profile, pack_id, dest_path, session)
            .map_err(|e| e.to_string())?;
        self.error_message = None;
        Ok(written)
    }
}

#[cfg(test)]
mod tests;
