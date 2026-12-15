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
    pub scrub: PrivacyScrubOptions,
    pub last_scrub_report: Option<PrivacyScrubReport>,
    pub status_message: Option<String>,
    pub validation_error: Option<String>,
}

impl PrivacyInspectorDialogState {
    /// Builds inspector state directly from a `PrivacyAuditReport`, pre-checking categories that
    /// have detected metadata or history findings.
    #[must_use]
    pub fn from_report(report: PrivacyAuditReport) -> Self {
        let scrub = PrivacyScrubOptions {
            strip_core_properties: report.has_core_metadata
                || report.author.is_some()
                || report.last_saved_by.is_some(),
            strip_app_properties: report.company.is_some(),
            strip_custom_properties: report.custom_property_count > 0,
            strip_comments: report.comment_count > 0,
            accept_and_strip_revisions: report.revision_count > 0,
            strip_rsids: report.rsid_count > 0,
            strip_printer_and_author_settings: report.has_printer_settings
                || report.people_count > 0,
            strip_image_metadata: report.images_with_metadata > 0,
        };
        Self {
            report,
            scrub,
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

pub(super) fn execute_privacy_strip_dialog(
    ws: &mut AppWorkspaceView,
    cat: &Catalog,
    cx: &mut Context<AppWorkspaceView>,
) {
    let cmd = match ws.dialog_host.privacy.build_strip_command() {
        Ok(c) => c,
        Err(err) => {
            ws.dialog_host.privacy.validation_error = Some(err);
            cx.notify();
            return;
        }
    };
    let outcome = match ws.state.session.execute_command(cmd) {
        Ok(out) => out,
        Err(err) => {
            ws.dialog_host.privacy.validation_error = Some(err.to_string());
            ws.dialog_host.privacy.status_message = None;
            cx.notify();
            return;
        }
    };
    let scrub_report = parse_scrub_report(&outcome.data);
    let fresh = ws.state.session.audit_privacy_metadata();
    ws.dialog_host.privacy = PrivacyInspectorDialogState::from_report(fresh);
    ws.dialog_host.privacy.last_scrub_report = Some(scrub_report);
    let total_removed = total_scrub_items(&scrub_report);
    ws.dialog_host.privacy.status_message = Some(format!(
        "{} ({total_removed})",
        cat.translate("dialogs.privacy.scrubComplete")
    ));
    ws.state.chrome.last_status_banner = ws.dialog_host.privacy.status_message.clone();
    ws.state.sync_chrome_from_session();
    cx.notify();
}

fn parse_scrub_report(data: &Value) -> PrivacyScrubReport {
    let count = |key: &str| {
        data.get(key)
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(0)
    };
    PrivacyScrubReport {
        cleared_core_fields: count("clearedCoreFields"),
        cleared_app_fields: count("clearedAppFields"),
        removed_custom_properties: count("removedCustomProperties"),
        removed_comments: count("removedComments"),
        resolved_revisions: count("resolvedRevisions"),
        stripped_rsids: count("strippedRsids"),
        removed_printer_settings: count("removedPrinterSettings"),
        scrubbed_images: count("scrubbedImages"),
        removed_people: count("removedPeople"),
    }
}

const fn total_scrub_items(r: &PrivacyScrubReport) -> usize {
    r.cleared_core_fields
        + r.cleared_app_fields
        + r.removed_custom_properties
        + r.removed_comments
        + r.resolved_revisions
        + r.stripped_rsids
        + r.removed_printer_settings
        + r.scrubbed_images
        + r.removed_people
}

struct PrivacyFindingRowSpec {
    id: &'static str,
    label: String,
    badge: String,
    has_finding: bool,
    checked: bool,
}

fn privacy_finding_row<F>(
    spec: PrivacyFindingRowSpec,
    weak: WeakEntity<AppWorkspaceView>,
    update: F,
    cx: &App,
) -> AnyElement
where
    F: Fn(&mut PrivacyScrubOptions, bool) + 'static,
{
    let icon = if spec.has_finding {
        IconName::ShieldAlert
    } else {
        IconName::ShieldCheck
    };
    let badge = if spec.has_finding {
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .gap_1p5()
            .px_2()
            .py_0p5()
            .rounded_sm()
            .border_1()
            .border_color(cx.theme().warning.opacity(0.45))
            .bg(cx.theme().warning.opacity(0.16))
            .child(
                lucide_15_icon(icon)
                    .size(px(13.0))
                    .text_color(cx.theme().warning),
            )
            .child(div_badge_text(spec.badge, cx.theme().foreground))
    } else {
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .gap_1p5()
            .child(
                lucide_15_icon(icon)
                    .size(px(13.0))
                    .text_color(cx.theme().muted_foreground),
            )
            .child(div_badge_text(spec.badge, cx.theme().muted_foreground))
    };
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_3()
        .w_full()
        .px_2p5()
        .py_1p5()
        .rounded_md()
        .bg(cx.theme().secondary.opacity(0.35))
        .child(render_checkbox_line(
            spec.id,
            spec.label,
            spec.checked,
            move |next, _, app| {
                let _ = weak.update(app, |view, cx| {
                    update(&mut view.dialog_host.privacy.scrub, *next);
                    view.dialog_host.privacy.validation_error = None;
                    cx.notify();
                });
            },
        ))
        .child(badge)
        .into_any_element()
}

fn privacy_custom_props_label(cat: &Catalog, count: usize) -> String {
    let count_str = count.to_string();
    fmt_key(cat, "dialogs.privacy.customProps", &[("count", &count_str)])
}

fn div_badge_text(text: String, fg: gpui_kit::Hsla) -> AnyElement {
    gpui_kit::div()
        .text_xs()
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .text_color(fg)
        .child(text)
        .into_any_element()
}

fn privacy_core_badge(report: &PrivacyAuditReport) -> String {
    let parts: Vec<&str> = [report.author.as_deref(), report.last_saved_by.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    if !parts.is_empty() {
        parts.join(", ")
    } else if report.has_core_metadata {
        "Present".to_owned()
    } else {
        "0".to_owned()
    }
}

pub(super) fn build_privacy_inspector_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.privacy;
    let r = &st.report;
    let mut items = Vec::new();
    if !r.has_findings()
        && let Some(clean) = info_banner(Some(&cat.translate("dialogs.privacy.cleanNotice")), cx)
    {
        items.push(clean);
    }

    let core_found = r.has_core_metadata || r.author.is_some() || r.last_saved_by.is_some();
    let app_found = r.company.is_some();
    let comment_str = r.comment_count.to_string();
    let rev_str = r.revision_count.to_string();
    let rsid_str = r.rsid_count.to_string();
    let img_str = r.images_with_metadata.to_string();

    items.push(
        v_flex()
            .gap_1p5()
            .child(privacy_finding_row(
                PrivacyFindingRowSpec {
                    id: "dlg-priv-core",
                    label: cat.translate("dialogs.privacy.coreProps"),
                    badge: privacy_core_badge(r),
                    has_finding: core_found,
                    checked: st.scrub.strip_core_properties,
                },
                weak.clone(),
                |o, v| o.strip_core_properties = v,
                cx,
            ))
            .child(privacy_finding_row(
                PrivacyFindingRowSpec {
                    id: "dlg-priv-app",
                    label: cat.translate("dialogs.privacy.appProps"),
                    badge: r.company.clone().unwrap_or_else(|| "0".to_owned()),
                    has_finding: app_found,
                    checked: st.scrub.strip_app_properties,
                },
                weak.clone(),
                |o, v| o.strip_app_properties = v,
                cx,
            ))
            .child(privacy_finding_row(
                PrivacyFindingRowSpec {
                    id: "dlg-priv-custom",
                    label: privacy_custom_props_label(cat, r.custom_property_count),
                    badge: r.custom_property_count.to_string(),
                    has_finding: r.custom_property_count > 0,
                    checked: st.scrub.strip_custom_properties,
                },
                weak.clone(),
                |o, v| o.strip_custom_properties = v,
                cx,
            ))
            .child(privacy_finding_row(
                PrivacyFindingRowSpec {
                    id: "dlg-priv-comments",
                    label: fmt_key(cat, "dialogs.privacy.comments", &[("count", &comment_str)]),
                    badge: comment_str.clone(),
                    has_finding: r.comment_count > 0,
                    checked: st.scrub.strip_comments,
                },
                weak.clone(),
                |o, v| o.strip_comments = v,
                cx,
            ))
            .child(privacy_finding_row(
                PrivacyFindingRowSpec {
                    id: "dlg-priv-revs",
                    label: fmt_key(
                        cat,
                        "dialogs.privacy.acceptRevisions",
                        &[("count", &rev_str)],
                    ),
                    badge: rev_str.clone(),
                    has_finding: r.revision_count > 0,
                    checked: st.scrub.accept_and_strip_revisions,
                },
                weak.clone(),
                |o, v| o.accept_and_strip_revisions = v,
                cx,
            ))
            .child(privacy_finding_row(
                PrivacyFindingRowSpec {
                    id: "dlg-priv-rsids",
                    label: fmt_key(cat, "dialogs.privacy.rsids", &[("count", &rsid_str)]),
                    badge: rsid_str.clone(),
                    has_finding: r.rsid_count > 0,
                    checked: st.scrub.strip_rsids,
                },
                weak.clone(),
                |o, v| o.strip_rsids = v,
                cx,
            ))
            .child({
                let author_or_printer = usize::from(r.has_printer_settings) + r.people_count;
                privacy_finding_row(
                    PrivacyFindingRowSpec {
                        id: "dlg-priv-printer",
                        label: cat.translate("dialogs.privacy.printerSettings"),
                        badge: author_or_printer.to_string(),
                        has_finding: author_or_printer > 0,
                        checked: st.scrub.strip_printer_and_author_settings,
                    },
                    weak.clone(),
                    |o, v| o.strip_printer_and_author_settings = v,
                    cx,
                )
            })
            .child(privacy_finding_row(
                PrivacyFindingRowSpec {
                    id: "dlg-priv-images",
                    label: fmt_key(cat, "dialogs.privacy.imageMeta", &[("count", &img_str)]),
                    badge: img_str.clone(),
                    has_finding: r.images_with_metadata > 0,
                    checked: st.scrub.strip_image_metadata,
                },
                weak.clone(),
                |o, v| o.strip_image_metadata = v,
                cx,
            ))
            .into_any_element(),
    );

    if let Some(info) = info_banner(st.status_message.as_deref(), cx) {
        items.push(info);
    }
    if let Some(err) = error_banner(st.validation_error.as_deref(), cx) {
        items.push(err);
    }

    let w_scrub = weak.clone();
    let w_close = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            super::mnemonics::button_with_mnemonic(
                "dlg-priv-close",
                Some('C'),
                &cat.translate("common.close"),
                super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .outline()
            .on_click(move |_, window, app| {
                let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
            }),
        )
        .child(
            super::mnemonics::button_with_mnemonic(
                "dlg-priv-scrub",
                Some('R'),
                &cat.translate("dialogs.privacy.scrubAction"),
                super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .primary()
            .icon(lucide_15_icon(IconName::ShieldCheck))
            .on_click(move |_, _, app| {
                let _ = w_scrub.update(app, |view, cx| {
                    let cat = rocx_i18n::catalog(view.state.session.locale());
                    execute_privacy_strip_dialog(view, cat, cx);
                });
            }),
        )
        .into_any_element();

    (items, footer)
}

pub(super) fn execute_redact_command(
    ws: &mut AppWorkspaceView,
    cmd_result: Result<CommandRequest, String>,
    success_msg: Option<String>,
    cx: &mut Context<AppWorkspaceView>,
) {
    let cmd = match cmd_result {
        Ok(c) => c,
        Err(err) => {
            ws.dialog_host.redaction.validation_error = Some(err);
            ws.dialog_host.redaction.status_message = None;
            cx.notify();
            return;
        }
    };
    match ws.state.session.execute_command(cmd) {
        Ok(_) => {
            ws.dialog_host
                .redaction
                .sync_marks_from_session(&ws.state.session);
            ws.dialog_host.redaction.validation_error = None;
            if let Some(msg) = success_msg {
                ws.dialog_host.redaction.status_message = Some(msg);
            }
        }
        Err(err) => {
            ws.dialog_host.redaction.validation_error = Some(err.to_string());
            ws.dialog_host.redaction.status_message = None;
        }
    }
    cx.notify();
}

fn execute_apply_redactions_command(
    ws: &mut AppWorkspaceView,
    cat: &Catalog,
    cx: &mut Context<AppWorkspaceView>,
) {
    let cmd = match ws.dialog_host.redaction.build_apply_to_document_command() {
        Ok(c) => c,
        Err(err) => {
            ws.dialog_host.redaction.validation_error = Some(err);
            ws.dialog_host.redaction.status_message = None;
            cx.notify();
            return;
        }
    };
    match ws.state.session.execute_command(cmd) {
        Ok(outcome) => {
            ws.dialog_host
                .redaction
                .sync_marks_from_session(&ws.state.session);
            let count = outcome
                .data
                .get("appliedCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let skipped_rects = outcome
                .data
                .get("skippedRects")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let skipped_nodes = outcome
                .data
                .get("skippedNodes")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let skipped = skipped_rects.saturating_add(skipped_nodes);
            let count_str = count.to_string();
            let skipped_str = skipped.to_string();
            ws.dialog_host.redaction.validation_error = None;
            ws.dialog_host.redaction.status_message = Some(if skipped == 0 {
                fmt_key(
                    cat,
                    "dialogs.redaction.appliedToDocument",
                    &[("count", &count_str)],
                )
            } else {
                fmt_key(
                    cat,
                    "dialogs.redaction.appliedToDocumentWithSkipped",
                    &[("count", &count_str), ("skipped", &skipped_str)],
                )
            });
            ws.state.sync_chrome_from_session();
        }
        Err(err) => {
            ws.dialog_host.redaction.validation_error = Some(err.to_string());
            ws.dialog_host.redaction.status_message = None;
        }
    }
    cx.notify();
}

pub(crate) fn apply_picked_redacted_pdf_path(
    ws: &mut AppWorkspaceView,
    path: &Path,
    cx: &mut Context<AppWorkspaceView>,
) {
    let cat = rocx_i18n::catalog(ws.state.session.locale());
    let resolved = match ws.state.session.sandbox().resolve_write_path(path) {
        Ok(p) => p,
        Err(err) => {
            ws.dialog_host.redaction.validation_error = Some(err.to_string());
            ws.dialog_host.redaction.status_message = None;
            cx.notify();
            return;
        }
    };
    let cmd = ws
        .dialog_host
        .redaction
        .build_export_flattened_pdf_command(&resolved, cat);
    let path_str = resolved.display().to_string();
    let done_msg = fmt_key(
        cat,
        "dialogs.redaction.exportedSanitizedPdf",
        &[("path", &path_str)],
    );
    execute_redact_command(ws, cmd, Some(done_msg.clone()), cx);
    if ws.dialog_host.redaction.validation_error.is_none() {
        ws.state.chrome.last_status_banner = Some(done_msg);
    }
}

fn format_redaction_mark_label(mark: &RedactionMark, cat: &Catalog) -> String {
    let target_desc = match &mark.target {
        RedactionTarget::ParagraphRange {
            utf16_start,
            utf16_end,
            ..
        } => {
            let start_str = utf16_start.to_string();
            let end_str = utf16_end.to_string();
            fmt_key(
                cat,
                "dialogs.redaction.markTextSpan",
                &[("start", &start_str), ("end", &end_str)],
            )
        }
        RedactionTarget::BlockNode { node_id, .. } => {
            let id_str = node_id.0.to_string();
            fmt_key(cat, "dialogs.redaction.markBlock", &[("id", &id_str)])
        }
        RedactionTarget::PageRect {
            page_index,
            width_pt,
            height_pt,
            ..
        } => format!(
            "{} {} ({width_pt:.0}×{height_pt:.0} pt)",
            cat.translate("dialogs.redaction.areaPage"),
            page_index + 1
        ),
    };
    match mark.label.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(tag) => format!("#{}: {tag} — {target_desc}", mark.id),
        None => format!("#{}: {target_desc}", mark.id),
    }
}

fn build_redaction_search_section(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let st = &ws.dialog_host.redaction;
    let w_find = weak.clone();
    let w_sel = weak.clone();
    let w_case = weak.clone();
    let w_word = weak.clone();
    let w_preview = weak;

    v_flex()
        .gap_2()
        .child(form_row(
            cat.translate("findReplace.findWhat"),
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .child(input_control(&ws.dialog_host, "redact.search", 230.0))
                .child(
                    super::mnemonics::button_with_mnemonic(
                        "dlg-redact-find-mark",
                        Some('F'),
                        &cat.translate("findReplace.findTab"),
                        super::mnemonics::current_dialog_show_mnemonics(),
                        cx,
                    )
                    .outline()
                    .icon(lucide_15_icon(IconName::Search))
                    .on_click(move |_, _, app| {
                        let _ = w_find.update(app, |view, cx| {
                            let cat = rocx_i18n::catalog(view.state.session.locale());
                            let cmd = view.dialog_host.redaction.build_find_and_mark_command(cat);
                            execute_redact_command(view, cmd, None, cx);
                        });
                    }),
                )
                .into_any_element(),
            cx,
        ))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .flex_wrap()
                .gap_3()
                .child(render_checkbox_line(
                    "dlg-redact-case",
                    cat.translate("navigation.find.matchCase"),
                    st.match_case,
                    move |next, _, app| {
                        let _ = w_case.update(app, |view, cx| {
                            view.dialog_host.redaction.match_case = *next;
                            cx.notify();
                        });
                    },
                ))
                .child(render_checkbox_line(
                    "dlg-redact-word",
                    cat.translate("navigation.find.wholeWord"),
                    st.whole_word,
                    move |next, _, app| {
                        let _ = w_word.update(app, |view, cx| {
                            view.dialog_host.redaction.whole_word = *next;
                            cx.notify();
                        });
                    },
                ))
                .child(render_checkbox_line(
                    "dlg-redact-preview",
                    cat.translate("dialogs.preview"),
                    st.show_preview,
                    move |next, _, app| {
                        let _ = w_preview.update(app, |view, cx| {
                            view.dialog_host.redaction.show_preview = *next;
                            view.state.chrome.show_redaction_preview = *next;
                            cx.notify();
                        });
                    },
                ))
                .child(
                    super::mnemonics::button_with_mnemonic(
                        "dlg-redact-mark-sel",
                        Some('M'),
                        &cat.translate("dialogs.redaction.markSelection"),
                        super::mnemonics::current_dialog_show_mnemonics(),
                        cx,
                    )
                    .outline()
                    .icon(lucide_15_icon(IconName::EyeOff))
                    .on_click(move |_, _, app| {
                        let _ = w_sel.update(app, |view, cx| {
                            let cmd = view.dialog_host.redaction.build_mark_selection_command();
                            execute_redact_command(view, cmd, None, cx);
                        });
                    }),
                ),
        )
        .into_any_element()
}

fn build_redaction_options_section(
    st: &RedactionDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_style = weak.clone();
    let w_dpi = weak.clone();
    let w_strip = weak;

    let style_options = [
        (
            RedactionStyle::Black,
            cat.translate("dialogs.redaction.styleBlack"),
        ),
        (
            RedactionStyle::White,
            cat.translate("dialogs.redaction.styleWhite"),
        ),
    ];
    let dpi_options = [
        (72u16, "72 DPI".to_owned()),
        (150u16, "150 DPI".to_owned()),
        (300u16, "300 DPI".to_owned()),
    ];

    v_flex()
        .gap_2()
        .child(form_row(
            cat.translate("dialogs.redaction.style"),
            render_radio_selector(
                "dlg-redact-style-radio",
                &style_options,
                st.style,
                true,
                move |style, _, app| {
                    let _ = w_style.update(app, |view, cx| {
                        view.dialog_host.redaction.style = style;
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ))
        .child(form_row(
            cat.translate("dialogs.redaction.dpi"),
            render_radio_selector(
                "dlg-redact-dpi-radio",
                &dpi_options,
                st.dpi,
                true,
                move |dpi_val, _, app| {
                    let _ = w_dpi.update(app, |view, cx| {
                        view.dialog_host.redaction.dpi = dpi_val;
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ))
        .child(render_checkbox_line(
            "dlg-redact-strip-meta",
            cat.translate("dialogs.redaction.stripMetadata"),
            st.strip_all_metadata,
            move |next, _, app| {
                let _ = w_strip.update(app, |view, cx| {
                    view.dialog_host.redaction.strip_all_metadata = *next;
                    cx.notify();
                });
            },
        ))
        .into_any_element()
}

fn build_redaction_marks_list(
    st: &RedactionDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let count_str = st.marks.len().to_string();
    let heading = fmt_key(
        cat,
        "dialogs.redaction.marksCount",
        &[("count", &count_str)],
    );
    let mut col = v_flex().gap_1p5();
    let w_clear = weak.clone();
    col = col.child(
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .justify_between()
            .child(section_heading(heading, cx))
            .child(
                Button::new("dlg-redact-clear")
                    .outline()
                    .small()
                    .disabled(st.marks.is_empty())
                    .label(cat.translate("dialogs.redaction.clearAll"))
                    .on_click(move |_, _, app| {
                        let _ = w_clear.update(app, |view, cx| {
                            let cmd = view.dialog_host.redaction.build_clear_marks_command();
                            execute_redact_command(view, cmd, None, cx);
                        });
                    }),
            ),
    );

    if st.marks.is_empty() {
        return col
            .child(
                gpui_kit::div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("dialogs.redaction.empty")),
            )
            .into_any_element();
    }

    for mark in st.marks.iter().take(12) {
        let mark_id = mark.id;
        let w_rm = weak.clone();
        let rm_btn_id: SharedString = format!("dlg-redact-rm-{mark_id}").into();
        col = col.child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .gap_2()
                .px_2p5()
                .py_1()
                .rounded_sm()
                .bg(cx.theme().secondary.opacity(0.35))
                .child(
                    gpui_kit::div()
                        .text_xs()
                        .text_color(cx.theme().foreground)
                        .child(format_redaction_mark_label(mark, cat)),
                )
                .child(
                    Button::new(rm_btn_id)
                        .ghost()
                        .xsmall()
                        .icon(lucide_15_icon(IconName::Trash))
                        .tooltip(cat.translate("dialogs.redaction.removeMark"))
                        .on_click(move |_, _, app| {
                            let _ = w_rm.update(app, |view, cx| {
                                let cmd = view
                                    .dialog_host
                                    .redaction
                                    .build_remove_mark_command(mark_id);
                                execute_redact_command(view, cmd, None, cx);
                            });
                        }),
                ),
        );
    }
    if let Some(overflow) = redaction_marks_overflow_label(st.marks.len(), cat) {
        col = col.child(
            gpui_kit::div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .px_2p5()
                .child(overflow),
        );
    }
    col.into_any_element()
}

fn redaction_marks_overflow_label(total_marks: usize, cat: &Catalog) -> Option<String> {
    (total_marks > 12).then(|| {
        let count_str = (total_marks - 12).to_string();
        fmt_key(cat, "dialogs.redaction.moreMarks", &[("count", &count_str)])
    })
}

fn redaction_compact_field(
    weak: WeakEntity<AppWorkspaceView>,
    label: String,
    host: &super::DialogHost,
    key: &'static str,
    width_px: f32,
    kind: super::steppers_previews::StepperValueKind,
    cx: &App,
) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_1()
        .child(
            gpui_kit::div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(super::steppers_previews::wrap_numeric_input_with_scroll(
            weak,
            host,
            key,
            Some(width_px),
            kind,
            crate::measurement::MeasurementSystem::Metric,
        ))
        .into_any_element()
}

fn build_redaction_area_section(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_rect = weak.clone();
    let page_kind = super::steppers_previews::StepperValueKind::Integer {
        step: 1,
        min: 1,
        max: 100_000,
    };
    let pos_kind = super::steppers_previews::StepperValueKind::Scalar {
        step: 1.0,
        min: 0.0,
        max: 5000.0,
    };
    let size_kind = super::steppers_previews::StepperValueKind::Scalar {
        step: 1.0,
        min: 1.0,
        max: 5000.0,
    };
    form_row(
        cat.translate("dialogs.redaction.markPageArea"),
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(redaction_compact_field(
                weak.clone(),
                cat.translate("dialogs.redaction.areaPage"),
                &ws.dialog_host,
                "redact.rect_page",
                44.0,
                page_kind,
                cx,
            ))
            .child(redaction_compact_field(
                weak.clone(),
                cat.translate("dialogs.redaction.areaX"),
                &ws.dialog_host,
                "redact.rect_x",
                52.0,
                pos_kind,
                cx,
            ))
            .child(redaction_compact_field(
                weak.clone(),
                cat.translate("dialogs.redaction.areaY"),
                &ws.dialog_host,
                "redact.rect_y",
                52.0,
                pos_kind,
                cx,
            ))
            .child(redaction_compact_field(
                weak.clone(),
                cat.translate("dialogs.redaction.areaWidth"),
                &ws.dialog_host,
                "redact.rect_w",
                52.0,
                size_kind,
                cx,
            ))
            .child(redaction_compact_field(
                weak,
                cat.translate("dialogs.redaction.areaHeight"),
                &ws.dialog_host,
                "redact.rect_h",
                52.0,
                size_kind,
                cx,
            ))
            .child(
                Button::new("dlg-redact-add-rect")
                    .outline()
                    .icon(lucide_15_icon(IconName::SquarePlus))
                    .label(cat.translate("dialogs.redaction.markPageAreaAction"))
                    .on_click(move |_, _, app| {
                        let _ = w_rect.update(app, |view, cx| {
                            let cat = rocx_i18n::catalog(view.state.session.locale());
                            let cmd = view.dialog_host.redaction.build_add_rect_command(cat);
                            execute_redact_command(view, cmd, None, cx);
                        });
                    }),
            ),
        cx,
    )
    .into_any_element()
}

pub(super) fn build_redaction_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.redaction;
    let mut items = Vec::new();
    if let Some(warn) = info_banner(
        Some(&cat.translate("dialogs.redaction.warningIrreversible")),
        cx,
    ) {
        items.push(warn);
    }
    items.push(build_redaction_search_section(ws, weak.clone(), cat, cx));
    items.push(build_redaction_area_section(ws, weak.clone(), cat, cx));
    items.push(build_redaction_options_section(st, weak.clone(), cat, cx));
    items.push(build_redaction_marks_list(st, weak.clone(), cat, cx));

    if let Some(info) = info_banner(st.status_message.as_deref(), cx) {
        items.push(info);
    }
    if let Some(err) = error_banner(st.validation_error.as_deref(), cx) {
        items.push(err);
    }

    let w_apply = weak.clone();
    let w_export = weak.clone();
    let w_close = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            super::mnemonics::button_with_mnemonic(
                "dlg-redact-close",
                Some('C'),
                &cat.translate("common.close"),
                super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .outline()
            .on_click(move |_, window, app| {
                let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
            }),
        )
        .child(
            Button::new("dlg-redact-apply-doc")
                .outline()
                .disabled(st.marks.is_empty())
                .icon(lucide_15_icon(IconName::ShieldAlert))
                .label(cat.translate("dialogs.redaction.applyToDocument"))
                .on_click(move |_, _, app| {
                    let _ = w_apply.update(app, |view, cx| {
                        let cat = rocx_i18n::catalog(view.state.session.locale());
                        execute_apply_redactions_command(view, cat, cx);
                    });
                }),
        )
        .child(
            super::mnemonics::button_with_mnemonic(
                "dlg-redact-export-pdf",
                Some('E'),
                &cat.translate("dialogs.redaction.applyAndExport"),
                super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .primary()
            .icon(lucide_15_icon(IconName::ShieldCheck))
            .on_click(move |_, window, app| {
                let _ = w_export.update(app, |view, cx| {
                    view.open_native_redacted_pdf_dialog(window, cx);
                });
            }),
        )
        .into_any_element();

    (items, footer)
}

#[cfg(test)]
mod tests {
    use rocx_commands::{CommandRequest, EditorSession, PathSandbox, SessionConfig};
    use rocx_contracts::{
        CommandId, MergeConflictPolicy, PrivacyAuditReport, RedactionMark, RedactionStyle,
        RedactionTarget,
    };

    use super::super::compare_dialog::MergeDialogState;
    use super::{PrivacyInspectorDialogState, RedactionDialogState};

    #[test]
    fn merge_privacy_and_redaction_dialogs_build_valid_commands() {
        let cat = rocx_i18n::catalog(rocx_i18n::Locale::default());
        verify_merge_dialog_commands(cat);
        verify_privacy_dialog_commands();
        let redact = verify_redaction_dialog_commands(cat);
        verify_live_privacy_and_redaction_session(cat, redact);
    }

    fn verify_merge_dialog_commands(cat: &rocx_i18n::Catalog) {
        let mut merge = MergeDialogState::default();
        assert!(merge.build_command(cat).is_err());

        merge.base_path = "base.docx".to_string();
        merge.ours_path = "ours.docx".to_string();
        merge.theirs_path = "theirs.docx".to_string();
        merge.ours_author = "Alice".to_string();
        merge.theirs_author = "Bob".to_string();
        merge.conflict_policy = MergeConflictPolicy::PreferOurs;
        let merge_req = merge.build_command(cat).expect("valid merge request");
        assert_eq!(merge_req.command.as_str(), "compare.merge3Way");
        assert_eq!(merge_req.params["basePath"], "base.docx");
        assert_eq!(merge_req.params["oursPath"], "ours.docx");
        assert_eq!(merge_req.params["theirsPath"], "theirs.docx");
        assert_eq!(
            merge_req.params["conflictPolicy"],
            MergeConflictPolicy::PreferOurs.as_id_str()
        );
        assert_eq!(merge_req.params["oursAuthor"], "Alice");
        assert_eq!(merge_req.params["theirsAuthor"], "Bob");
    }

    fn verify_privacy_dialog_commands() {
        let report = PrivacyAuditReport {
            has_core_metadata: true,
            author: Some("Alice".to_string()),
            last_saved_by: Some("Bob".to_string()),
            company: Some("Acme".to_string()),
            custom_property_count: 1,
            comment_count: 2,
            revision_count: 3,
            rsid_count: 4,
            has_printer_settings: true,
            images_with_metadata: 1,
            people_count: 0,
        };
        let mut privacy = PrivacyInspectorDialogState::from_report(report);
        assert!(privacy.has_any_findings());
        privacy.scrub.strip_comments = false;
        let scrub_req = privacy
            .build_strip_command()
            .expect("valid strip metadata command");
        assert_eq!(scrub_req.command.as_str(), "privacy.stripMetadata");
        assert_eq!(scrub_req.params["stripCoreProperties"], true);
        assert_eq!(scrub_req.params["stripComments"], false);
        assert_eq!(scrub_req.params["stripRsids"], true);

        for locale in rocx_i18n::Locale::ALL {
            let cat = rocx_i18n::catalog(locale);
            let label = super::privacy_custom_props_label(cat, 3);
            assert!(label.contains('3'), "missing count in {locale:?}: {label}");
            assert!(
                !label.contains("{count}"),
                "unformatted placeholder in {locale:?}: {label}"
            );
        }
    }

    fn verify_redaction_dialog_commands(cat: &rocx_i18n::Catalog) -> RedactionDialogState {
        let mut redact = RedactionDialogState::default();
        assert!(redact.build_find_and_mark_command(cat).is_err());
        redact.search_term = "Confidential".to_string();
        redact.match_case = true;
        redact.style = RedactionStyle::White;
        redact.dpi = 300;
        let find_req = redact
            .build_find_and_mark_command(cat)
            .expect("find and mark request");
        assert_eq!(find_req.command.as_str(), "redact.findAndMark");
        assert_eq!(find_req.params["query"], "Confidential");
        assert_eq!(find_req.params["matchCase"], true);

        let sel_req = redact
            .build_mark_selection_command()
            .expect("addSelection request");
        assert_eq!(sel_req.command.as_str(), "redact.addSelection");

        redact.marks.push(RedactionMark {
            id: 7,
            target: RedactionTarget::PageRect {
                page_index: 0,
                x_pt: 72.0,
                y_pt: 72.0,
                width_pt: 120.0,
                height_pt: 16.0,
            },
            label: Some("Test".to_string()),
            style: RedactionStyle::White,
        });
        let rm_req = redact
            .build_remove_mark_command(7)
            .expect("removeMark request");
        assert_eq!(rm_req.command.as_str(), "redact.removeMark");
        assert_eq!(rm_req.params["id"], 7);

        let clear_req = redact.build_clear_marks_command().expect("clearMarks");
        assert_eq!(clear_req.command.as_str(), "redact.clearMarks");

        let rect_req = redact
            .build_add_rect_command(cat)
            .expect("valid default addRect request");
        assert_eq!(rect_req.command.as_str(), "redact.addRect");
        assert_eq!(rect_req.params["pageIndex"], 0);
        assert_eq!(rect_req.params["xPt"], 72.0);
        assert_eq!(rect_req.params["yPt"], 72.0);
        assert_eq!(rect_req.params["widthPt"], 144.0);
        assert_eq!(rect_req.params["heightPt"], 24.0);

        redact.rect_page = "0".to_string();
        assert!(redact.build_add_rect_command(cat).is_err());
        redact.rect_page = "2".to_string();
        redact.rect_width_pt = "0".to_string();
        assert!(redact.build_add_rect_command(cat).is_err());
        redact.rect_width_pt = "144".to_string();

        let apply_req = redact
            .build_apply_to_document_command()
            .expect("applyToDocument request");
        assert_eq!(apply_req.command.as_str(), "redact.applyToDocument");

        let export_req = redact
            .build_export_flattened_pdf_command(std::path::Path::new("out-redacted.pdf"), cat)
            .expect("export flattened pdf request");
        assert_eq!(export_req.command.as_str(), "redact.exportFlattenedPdf");
        assert_eq!(export_req.params["outputPath"], "out-redacted.pdf");
        assert_eq!(export_req.params["dpi"], 300);
        assert_eq!(export_req.params["stripAllMetadata"], true);
        assert_eq!(super::redaction_marks_overflow_label(12, cat), None);
        assert_eq!(
            super::redaction_marks_overflow_label(15, cat),
            Some("+3 more".to_string())
        );
        redact.marks.clear();
        redact
    }

    fn verify_live_privacy_and_redaction_session(
        cat: &rocx_i18n::Catalog,
        mut redact: RedactionDialogState,
    ) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rocx-priv-redact-e2e-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let mut session = EditorSession::new_blank(SessionConfig {
            sandbox: PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]),
            ..SessionConfig::default()
        })
        .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                serde_json::json!({ "text": "Project Confidential Plan" }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("comment.create").unwrap(),
                serde_json::json!({ "text": "Internal note" }),
            ))
            .unwrap();

        let live_priv = PrivacyInspectorDialogState::from_session(&session);
        assert!(live_priv.has_any_findings());
        assert!(live_priv.scrub.strip_comments);
        session
            .execute_command(live_priv.build_strip_command().unwrap())
            .expect("strip comments");
        assert_eq!(session.audit_privacy_metadata().comment_count, 0);

        session
            .execute_command(redact.build_add_rect_command(cat).unwrap())
            .expect("add page area mark");
        session
            .execute_command(redact.build_find_and_mark_command(cat).unwrap())
            .expect("find and mark Confidential");
        redact.sync_marks_from_session(&session);
        assert_eq!(redact.marks.len(), 2);
        let pdf_out = dir.join("sanitized.pdf");
        session
            .execute_command(
                redact
                    .build_export_flattened_pdf_command(&pdf_out, cat)
                    .unwrap(),
            )
            .expect("export flattened pdf");
        assert!(pdf_out.exists());
        let apply_out = session
            .execute_command(redact.build_apply_to_document_command().unwrap())
            .expect("apply redactions to document");
        assert_eq!(apply_out.data["appliedCount"], serde_json::json!(1));
        assert_eq!(apply_out.data["skippedRects"], serde_json::json!(1));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
