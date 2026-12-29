//! Privacy Metadata Inspector and Redaction & Sanitized PDF Export modal dialogs (`Task 10`).

use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, IntoElement, ParentElement as _, SharedString, Styled as _,
    WeakEntity, px,
};
use rocx_commands::{CommandRequest, EditorSession};
use rocx_contracts::{
    CommandId, PrivacyAuditReport, PrivacyScrubOptions, PrivacyScrubReport, RedactionMark,
    RedactionPdfOptions, RedactionStyle, RedactionTarget,
};
use rocx_i18n::Catalog;
use serde_json::{Value, json};

use crate::ui::AppWorkspaceView;
use crate::ui::dialogs::{
    close_active_modal, error_banner, fmt_key, form_row, info_banner, input_control,
    render_checkbox_line, render_radio_selector, section_heading,
};
use crate::ui::slot_widgets::lucide_15_icon;

/// Modal state for inspecting and scrubbing document privacy metadata (`ActiveDialog::PrivacyInspector`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PrivacyInspectorDialogState {
    pub report: PrivacyAuditReport,
    pub review_confirmation: Option<bool>,
    pub scrub: PrivacyScrubOptions,
    pub last_scrub_report: Option<PrivacyScrubReport>,
    pub status_message: Option<String>,
    pub validation_error: Option<String>,
}

impl PrivacyInspectorDialogState {
    #[must_use]
    pub fn has_selection(&self) -> bool {
        let o = &self.scrub;
        o.strip_core_properties
            || o.strip_app_properties
            || o.strip_custom_properties
            || o.strip_comments
            || o.accept_and_strip_revisions
            || o.strip_rsids
            || o.strip_printer_and_author_settings
            || o.strip_image_metadata
    }

    #[must_use]
    pub fn from_report(report: PrivacyAuditReport) -> Self {
        let scrub = PrivacyScrubOptions {
            strip_core_properties: report.has_core_metadata
                || report.author.is_some()
                || report.last_saved_by.is_some(),
            strip_app_properties: report.company.is_some(),
            strip_custom_properties: report.custom_property_count > 0,
            strip_comments: false,
            accept_and_strip_revisions: false,
            strip_rsids: report.rsid_count > 0,
            strip_printer_and_author_settings: report.has_printer_settings
                || report.people_count > 0,
            strip_image_metadata: report.images_with_metadata > 0,
            preserve_accessibility_properties: false,
            preserve_zotero_prefs: false,
        };
        Self {
            report,
            scrub,
            review_confirmation: None,
            last_scrub_report: None,
            status_message: None,
            validation_error: None,
        }
    }

    /// Audits the open package in `session` to initialize the Privacy Inspector modal.
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        Self::from_report(session.audit_privacy_metadata())
    }

    /// Returns `true` when any metadata or revision history item is present in the latest audit.
    #[must_use]
    pub fn has_any_findings(&self) -> bool {
        self.report.has_findings()
    }

    /// Builds the `privacy.stripMetadata` command payload matching the user's selected categories.
    pub fn build_strip_command(&self) -> Result<CommandRequest, String> {
        let id = CommandId::new("privacy.stripMetadata").map_err(|e| e.to_string())?;
        Ok(CommandRequest::new(
            id,
            json!({
                "stripCoreProperties": self.scrub.strip_core_properties,
                "stripAppProperties": self.scrub.strip_app_properties,
                "stripCustomProperties": self.scrub.strip_custom_properties,
                "stripComments": self.scrub.strip_comments,
                "acceptAndStripRevisions": self.scrub.accept_and_strip_revisions,
                "stripRsids": self.scrub.strip_rsids,
                "stripPrinterAndAuthorSettings": self.scrub.strip_printer_and_author_settings,
                "stripImageMetadata": self.scrub.strip_image_metadata,
                "preserveZoteroPrefs": self.scrub.preserve_zotero_prefs,
            }),
        ))
    }
}

/// Modal state for Redaction marking, preview toggling, and sanitized PDF export (`ActiveDialog::Redaction`).
#[derive(Debug, Clone, PartialEq)]
pub struct RedactionDialogState {
    pub search_term: String,
    pub match_case: bool,
    pub whole_word: bool,
    pub rect_page: String,
    pub rect_x_pt: String,
    pub rect_y_pt: String,
    pub rect_width_pt: String,
    pub rect_height_pt: String,
    pub style: RedactionStyle,
    pub dpi: u16,
    pub strip_all_metadata: bool,
    pub marks: Vec<RedactionMark>,
    pub show_preview: bool,
    pub status_message: Option<String>,
    pub validation_error: Option<String>,
}

impl Default for RedactionDialogState {
    fn default() -> Self {
        Self {
            search_term: String::new(),
            match_case: false,
            whole_word: false,
            rect_page: "1".to_owned(),
            rect_x_pt: "72".to_owned(),
            rect_y_pt: "72".to_owned(),
            rect_width_pt: "144".to_owned(),
            rect_height_pt: "24".to_owned(),
            style: RedactionStyle::Black,
            dpi: RedactionPdfOptions::DEFAULT_DPI,
            strip_all_metadata: true,
            marks: Vec::new(),
            show_preview: true,
            status_message: None,
            validation_error: None,
        }
    }
}

impl RedactionDialogState {
    /// Initializes Redaction modal state from the active session's queued marks and preview flag.
    #[must_use]
    pub fn from_session(session: &EditorSession, show_preview: bool) -> Self {
        Self {
            marks: session.redaction_marks().to_vec(),
            show_preview,
            ..Self::default()
        }
    }

    /// Synchronizes queued marks with `session.redaction_marks()`.
    pub fn sync_marks_from_session(&mut self, session: &EditorSession) {
        self.marks = session.redaction_marks().to_vec();
    }

    /// Validates non-empty search text and returns `redact.findAndMark`.
    pub fn build_find_and_mark_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let query = self.search_term.trim();
        if query.is_empty() {
            return Err(cat.translate("dialogs.validation.required"));
        }
        let id = CommandId::new("redact.findAndMark").map_err(|e| e.to_string())?;
        Ok(CommandRequest::new(
            id,
            json!({
                "query": query,
                "matchCase": self.match_case,
                "wholeWord": self.whole_word,
                "style": self.style.as_id_str(),
            }),
        ))
    }

    /// Returns `redact.addSelection` using the active bar fill style.
    pub fn build_mark_selection_command(&self) -> Result<CommandRequest, String> {
        let id = CommandId::new("redact.addSelection").map_err(|e| e.to_string())?;
        Ok(CommandRequest::new(
            id,
            json!({
                "style": self.style.as_id_str(),
            }),
        ))
    }

    /// Returns `redact.removeMark` for mark `mark_id`.
    pub fn build_remove_mark_command(&self, mark_id: u64) -> Result<CommandRequest, String> {
        let id = CommandId::new("redact.removeMark").map_err(|e| e.to_string())?;
        Ok(CommandRequest::new(id, json!({ "id": mark_id })))
    }

    /// Returns `redact.clearMarks`.
    pub fn build_clear_marks_command(&self) -> Result<CommandRequest, String> {
        let id = CommandId::new("redact.clearMarks").map_err(|e| e.to_string())?;
        Ok(CommandRequest::new(id, json!({})))
    }

    /// Validates page-coordinate rectangle inputs (1-based page number, finite bounds) and
    /// returns `redact.addRect`.
    pub fn build_add_rect_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let invalid = || cat.translate("dialogs.invalidNumber");
        let page_one_based: usize = self.rect_page.trim().parse().map_err(|_| invalid())?;
        let page_index = page_one_based.checked_sub(1).ok_or_else(invalid)?;
        let x_pt: f64 = self.rect_x_pt.trim().parse().map_err(|_| invalid())?;
        let y_pt: f64 = self.rect_y_pt.trim().parse().map_err(|_| invalid())?;
        let width_pt: f64 = self.rect_width_pt.trim().parse().map_err(|_| invalid())?;
        let height_pt: f64 = self.rect_height_pt.trim().parse().map_err(|_| invalid())?;
        if !x_pt.is_finite()
            || !y_pt.is_finite()
            || !width_pt.is_finite()
            || !height_pt.is_finite()
            || x_pt < 0.0
            || y_pt < 0.0
            || width_pt <= 0.0
            || height_pt <= 0.0
        {
            return Err(invalid());
        }
        let id = CommandId::new("redact.addRect").map_err(|e| e.to_string())?;
        Ok(CommandRequest::new(
            id,
            json!({
                "pageIndex": page_index,
                "xPt": x_pt,
                "yPt": y_pt,
                "widthPt": width_pt,
                "heightPt": height_pt,
                "style": self.style.as_id_str(),
            }),
        ))
    }

    /// Builds `redact.applyToDocument` to permanently redact queued text/node marks in place.
    pub fn build_apply_to_document_command(&self) -> Result<CommandRequest, String> {
        let id = CommandId::new("redact.applyToDocument").map_err(|e| e.to_string())?;
        Ok(CommandRequest::new(id, json!({})))
    }

    /// Validates DPI options and output path before emitting `redact.exportFlattenedPdf`.
    pub fn build_export_flattened_pdf_command(
        &self,
        output_path: &Path,
        cat: &Catalog,
    ) -> Result<CommandRequest, String> {
        let raw_path = output_path.to_string_lossy().into_owned();
        if raw_path.trim().is_empty() {
            return Err(cat.translate("dialogs.validation.required"));
        }
        let pdf_opts = RedactionPdfOptions {
            dpi: self.dpi,
            style: self.style,
            strip_all_metadata: self.strip_all_metadata,
        };
        pdf_opts.validate().map_err(|e| e.to_string())?;
        let id = CommandId::new("redact.exportFlattenedPdf").map_err(|e| e.to_string())?;
        Ok(CommandRequest::new(
            id,
            json!({
                "outputPath": raw_path,
                "dpi": pdf_opts.dpi,
                "style": pdf_opts.style.as_id_str(),
                "stripAllMetadata": pdf_opts.strip_all_metadata,
            }),
        ))
    }
}

#[cfg(test)]
pub(super) mod privacy;
#[cfg(not(test))]
mod privacy;
pub(crate) use self::privacy::apply_picked_redacted_pdf_path;
use self::privacy::execute_apply_redactions_command;
#[cfg(test)]
use self::privacy::privacy_custom_props_label;
pub(super) use self::privacy::{
    build_privacy_inspector_dialog, execute_privacy_strip_dialog, execute_redact_command,
};

mod redaction;
pub(super) use self::redaction::build_redaction_dialog;

struct PrivacyFindingRowSpec {
    id: &'static str,
    label: String,
    badge: String,
    has_finding: bool,
    checked: bool,
}

#[cfg(test)]
mod tests;
