//! Typed tracked-changes review, markup display/filtering, threaded comments, document
//! comparison, and Keep-Standard local version history facades for [`crate::DocxClient`].

use std::path::Path;
use std::sync::Arc;

use rocx_commands::{CommandError, CommandOutcome};
use rocx_contracts::{
    MarkupFilter, MarkupViewMode, NodeId, PartId, PrivacyAuditReport, PrivacyScrubOptions,
    PrivacyScrubReport, RedactionMark, RedactionPdfOptions, RedactionStyle, RedactionTarget,
    RevisionChangeId,
};
use rocx_io::{ExportLossReport, FormatId};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::client::DocxClient;
use crate::editing::path_to_utf8;
use crate::error::ApiError;
use crate::types::{
    ApplyRedactionsResult, ChangeInventoryResult, ChangeResolutionResult, CommentThreadInfo,
    CommentThreadListEnvelope, CompareDocumentsParams, CompareOptions, CompareResult,
    ConvertFormat, CreateCommentEnvelope, MergeDocumentsParams, MergeResult, PrintJobPlanParams,
    PrintJobPlanResult, PrinterInfo, RedactionPageRect, RestoreAsCopyResult, SaveVersionEnvelope,
    VersionEntryInfo, VersionListResult, VersionRestoreResult, markup_mode_str,
};

impl DocxClient {
    /// Enables or disables Track Changes (`<w:trackRevisions/>`) on the active document
    /// (`review.toggleTrackChanges`).
    pub fn set_track_changes(&mut self, enabled: bool) -> Result<CommandOutcome, ApiError> {
        self.execute_json("review.toggleTrackChanges", json!({ "enabled": enabled }))
    }

    /// Sets the active layout and text-projection [`MarkupViewMode`] (`review.setMarkupMode`).
    pub fn set_markup_mode(&mut self, mode: MarkupViewMode) -> Result<CommandOutcome, ApiError> {
        self.execute_json(
            "review.setMarkupMode",
            json!({ "mode": markup_mode_str(mode) }),
        )
    }

    /// Updates the active revision/comment visibility [`MarkupFilter`] (`review.setMarkupFilter`).
    pub fn set_markup_filter(&mut self, filter: &MarkupFilter) -> Result<CommandOutcome, ApiError> {
        self.execute_json(
            "review.setMarkupFilter",
            json!({
                "showInsertionsDeletions": filter.show_insertions_deletions,
                "showFormatting": filter.show_formatting,
                "showComments": filter.show_comments,
                "hiddenAuthors": filter.hidden_authors,
            }),
        )
    }

    /// Scans and returns all atomic tracked-change groups, reviewers, palette colors, and active
    /// change group (`review.listChanges`).
    pub fn list_changes(&mut self) -> Result<ChangeInventoryResult, ApiError> {
        self.execute_typed("review.listChanges", json!({}))
    }

    /// Atomically accepts a single tracked change group (`group_id`), or the active/next visible
    /// group when `group_id` is `None` (`review.acceptChange`).
    pub fn accept_change(
        &mut self,
        group_id: Option<RevisionChangeId>,
    ) -> Result<ChangeResolutionResult, ApiError> {
        self.execute_typed("review.acceptChange", group_id_param(group_id))
    }

    /// Atomically rejects a single tracked change group (`group_id`), or the active/next visible
    /// group when `group_id` is `None` (`review.rejectChange`).
    pub fn reject_change(
        &mut self,
        group_id: Option<RevisionChangeId>,
    ) -> Result<ChangeResolutionResult, ApiError> {
        self.execute_typed("review.rejectChange", group_id_param(group_id))
    }

    /// Atomically accepts all unlocked tracked changes (`review.acceptAll`).
    ///
    /// Note: `rocx-commands` always filters `review.acceptAll` by the session's active
    /// [`MarkupFilter`]. When `shown_only` is `false` and the active filter currently hides
    /// revisions (`!group.visible`), this method refuses with [`ApiError::InvalidArgument`] rather
    /// than silently skipping hidden revisions or clearing the caller's filter.
    pub fn accept_all_changes(&mut self, shown_only: bool) -> Result<CommandOutcome, ApiError> {
        self.resolve_all_changes("review.acceptAll", shown_only)
    }

    /// Atomically rejects all unlocked tracked changes (`review.rejectAll`).
    ///
    /// Note: `rocx-commands` always filters `review.rejectAll` by the session's active
    /// [`MarkupFilter`]. When `shown_only` is `false` and the active filter currently hides
    /// revisions (`!group.visible`), this method refuses with [`ApiError::InvalidArgument`] rather
    /// than silently skipping hidden revisions or clearing the caller's filter.
    pub fn reject_all_changes(&mut self, shown_only: bool) -> Result<CommandOutcome, ApiError> {
        self.resolve_all_changes("review.rejectAll", shown_only)
    }

    /// Lists all comment threads with replies, resolution flags, and layout anchors
    /// (`comment.listThreads`).
    pub fn list_comments(&mut self) -> Result<Vec<CommentThreadInfo>, ApiError> {
        let envelope: CommentThreadListEnvelope =
            self.execute_typed("comment.listThreads", json!({}))?;
        Ok(envelope.threads)
    }

    /// Creates a new root comment anchored at the active selection (`comment.create`) and returns
    /// its resolved [`CommentThreadInfo`].
    pub fn create_comment(&mut self, text: &str) -> Result<CommentThreadInfo, ApiError> {
        let created: CreateCommentEnvelope =
            self.execute_typed("comment.create", json!({ "text": text }))?;
        let comment_id = created.comment_id;
        self.list_comments()?
            .into_iter()
            .find(|thread| thread.root.id == comment_id)
            .ok_or_else(|| {
                ApiError::Command(CommandError::InternalError(format!(
                    "newly created comment `{comment_id}` missing from `comment.listThreads`"
                )))
            })
    }

    /// Adds a reply under `comment_id` (`comment.reply`).
    pub fn reply_comment(
        &mut self,
        comment_id: &str,
        text: &str,
    ) -> Result<CommandOutcome, ApiError> {
        self.execute_json(
            "comment.reply",
            json!({ "parentCommentId": comment_id, "text": text }),
        )
    }

    /// Replaces the text body of an existing comment (`comment.edit`).
    pub fn edit_comment(
        &mut self,
        comment_id: &str,
        text: &str,
    ) -> Result<CommandOutcome, ApiError> {
        self.execute_json(
            "comment.edit",
            json!({ "commentId": comment_id, "text": text }),
        )
    }

    /// Marks the comment thread owning `comment_id` as resolved (`comment.resolve`).
    pub fn resolve_comment(&mut self, comment_id: &str) -> Result<CommandOutcome, ApiError> {
        self.execute_json("comment.resolve", json!({ "commentId": comment_id }))
    }

    /// Reopens a resolved comment thread owning `comment_id` (`comment.reopen`).
    pub fn reopen_comment(&mut self, comment_id: &str) -> Result<CommandOutcome, ApiError> {
        self.execute_json("comment.reopen", json!({ "commentId": comment_id }))
    }

    /// Deletes a single reply or entire root comment thread (`comment.delete`).
    pub fn delete_comment(&mut self, comment_id: &str) -> Result<CommandOutcome, ApiError> {
        self.execute_json("comment.delete", json!({ "commentId": comment_id }))
    }

    /// Compares two `.docx` files inside the backend's `PathSandbox`, optionally writing the
    /// redlined comparison `.docx` to `params.output_path` (`compare.documents`).
    pub fn compare_documents(
        &mut self,
        params: &CompareDocumentsParams,
    ) -> Result<CompareResult, ApiError> {
        let orig_str = path_to_utf8(&params.original_path)?;
        let rev_str = path_to_utf8(&params.revised_path)?;
        let mut map = compare_options_map(&params.options)?;
        map.insert(
            "originalPath".to_owned(),
            Value::String(orig_str.to_owned()),
        );
        map.insert("revisedPath".to_owned(), Value::String(rev_str.to_owned()));
        if let Some(out_path) = params.output_path.as_deref() {
            let out_str = path_to_utf8(out_path)?;
            map.insert("outputPath".to_owned(), Value::String(out_str.to_owned()));
        }
        self.execute_typed("compare.documents", Value::Object(map))
    }

    /// Combines `ours` and `theirs` `.docx` files relative to a common `base` `.docx` inside the
    /// backend's `PathSandbox`, optionally writing the merged `.docx` to `params.output_path`
    /// (`compare.merge3Way`).
    pub fn merge_documents(
        &mut self,
        params: &MergeDocumentsParams,
    ) -> Result<MergeResult, ApiError> {
        let _ = path_to_utf8(&params.base_path)?;
        let _ = path_to_utf8(&params.ours_path)?;
        let _ = path_to_utf8(&params.theirs_path)?;
        if let Some(out_path) = params.output_path.as_deref() {
            let _ = path_to_utf8(out_path)?;
        }
        let payload = serde_json::to_value(params).map_err(|err| {
            ApiError::InvalidArgument(format!("failed to serialize merge parameters: {err}"))
        })?;
        self.execute_typed("compare.merge3Way", payload)
    }

    /// Audits the active document for identifying metadata, comments, revisions, RSIDs, printer
    /// settings, and embedded image metadata (`privacy.auditMetadata`).
    pub fn audit_privacy_metadata(&mut self) -> Result<PrivacyAuditReport, ApiError> {
        let wire: PrivacyAuditReportWire =
            self.execute_typed("privacy.auditMetadata", json!({}))?;
        Ok(wire.into_report())
    }

    /// Strips selected identifying metadata, comments, tracked revisions, RSIDs, printer
    /// settings, and embedded image metadata (`privacy.stripMetadata`).
    pub fn strip_privacy_metadata(
        &mut self,
        opts: &PrivacyScrubOptions,
    ) -> Result<PrivacyScrubReport, ApiError> {
        let wire: PrivacyScrubReportWire = self.execute_typed(
            "privacy.stripMetadata",
            json!({
                "stripCoreProperties": opts.strip_core_properties,
                "stripAppProperties": opts.strip_app_properties,
                "stripCustomProperties": opts.strip_custom_properties,
                "stripComments": opts.strip_comments,
                "acceptAndStripRevisions": opts.accept_and_strip_revisions,
                "stripRsids": opts.strip_rsids,
                "stripPrinterAndAuthorSettings": opts.strip_printer_and_author_settings,
                "stripImageMetadata": opts.strip_image_metadata,
            }),
        )?;
        Ok(wire.into_report())
    }

    /// Marks the active selection for permanent rasterized PDF redaction (`redact.addSelection`).
    pub fn add_redaction_for_selection(
        &mut self,
        style: RedactionStyle,
        label: Option<&str>,
    ) -> Result<RedactionMark, ApiError> {
        let mut map = Map::new();
        map.insert(
            "style".to_owned(),
            Value::String(style.as_id_str().to_owned()),
        );
        if let Some(lbl) = label {
            map.insert("label".to_owned(), Value::String(lbl.to_owned()));
        }
        let envelope: AddSelectionEnvelope =
            self.execute_typed("redact.addSelection", Value::Object(map))?;
        extract_redaction_mark(envelope, "redact.addSelection")
    }

    /// Marks a page-coordinate rectangle for redaction (`redact.addRect`).
    pub fn add_redaction_rect(
        &mut self,
        rect: RedactionPageRect,
        style: RedactionStyle,
        label: Option<&str>,
    ) -> Result<RedactionMark, ApiError> {
        let mut map = Map::new();
        map.insert("pageIndex".to_owned(), json!(rect.page_index));
        map.insert("xPt".to_owned(), json!(rect.x_pt));
        map.insert("yPt".to_owned(), json!(rect.y_pt));
        map.insert("widthPt".to_owned(), json!(rect.width_pt));
        map.insert("heightPt".to_owned(), json!(rect.height_pt));
        map.insert(
            "style".to_owned(),
            Value::String(style.as_id_str().to_owned()),
        );
        if let Some(lbl) = label {
            map.insert("label".to_owned(), Value::String(lbl.to_owned()));
        }
        let envelope: AddSelectionEnvelope =
            self.execute_typed("redact.addRect", Value::Object(map))?;
        extract_redaction_mark(envelope, "redact.addRect")
    }

    /// Clears all pending redaction marks in the active session (`redact.clearMarks`).
    pub fn clear_redactions(&mut self) -> Result<usize, ApiError> {
        let envelope: ClearRedactionsEnvelope =
            self.execute_typed("redact.clearMarks", json!({}))?;
        Ok(envelope.cleared_count)
    }

    /// Permanently applies pending text and node redaction marks to the active document
    /// (`redact.applyToDocument`).
    pub fn apply_redactions_to_document(
        &mut self,
        replacement: Option<&str>,
    ) -> Result<ApplyRedactionsResult, ApiError> {
        let mut map = Map::new();
        if let Some(rep) = replacement {
            map.insert("replacement".to_owned(), Value::String(rep.to_owned()));
        }
        self.execute_typed("redact.applyToDocument", Value::Object(map))
    }

    /// Lists available OS and virtual printers with duplex, color, and paper tray capabilities
    /// (`print.listPrinters`).
    pub fn list_printers(&mut self, refresh: bool) -> Result<Vec<PrinterInfo>, ApiError> {
        let envelope: ListPrintersEnvelope =
            self.execute_typed("print.listPrinters", json!({ "refresh": refresh }))?;
        Ok(envelope.printers)
    }

    /// Validates print job settings and returns the planned pages and physical sheet count
    /// (`print.planJob`).
    pub fn plan_print_job(
        &mut self,
        params: &PrintJobPlanParams,
    ) -> Result<PrintJobPlanResult, ApiError> {
        let mut map = Map::new();
        if let Some(printer_name) = &params.printer_name {
            map.insert(
                "printerName".to_owned(),
                Value::String(printer_name.clone()),
            );
        }
        if let Some(tray) = &params.tray {
            map.insert("tray".to_owned(), Value::String(tray.clone()));
        }
        if let Some(duplex) = &params.duplex {
            map.insert("duplex".to_owned(), Value::String(duplex.clone()));
        }
        if let Some(color_mode) = &params.color_mode {
            map.insert("colorMode".to_owned(), Value::String(color_mode.clone()));
        }
        if let Some(comments_mode) = &params.comments_mode {
            map.insert(
                "commentsMode".to_owned(),
                Value::String(comments_mode.clone()),
            );
        }
        if let Some(range_spec) = &params.range_spec {
            map.insert("rangeSpec".to_owned(), Value::String(range_spec.clone()));
        }
        if let Some(parity) = &params.parity {
            map.insert("parity".to_owned(), Value::String(parity.clone()));
        }
        if let Some(copies) = params.copies {
            map.insert("copies".to_owned(), json!(copies));
        }
        if let Some(collate) = params.collate {
            map.insert("collate".to_owned(), json!(collate));
        }
        if let Some(imposition) = &params.imposition {
            map.insert("imposition".to_owned(), imposition.clone());
        }
        self.execute_typed("print.planJob", Value::Object(map))
    }

    /// Searches all stories for `query` and queues redaction marks on all hits
    /// (`redact.findAndMark`).
    pub fn find_and_mark_redactions(
        &mut self,
        query: &str,
        match_case: bool,
        whole_word: bool,
        style: RedactionStyle,
    ) -> Result<Vec<RedactionMark>, ApiError> {
        let envelope: RedactionMarksEnvelope = self.execute_typed(
            "redact.findAndMark",
            json!({
                "query": query,
                "matchCase": match_case,
                "wholeWord": whole_word,
                "style": style.as_id_str(),
            }),
        )?;
        decode_redaction_marks(envelope.marks)
    }

    /// Lists all queued redaction marks on the active session (`redact.listMarks`).
    pub fn list_redactions(&mut self) -> Result<Vec<RedactionMark>, ApiError> {
        let envelope: RedactionMarksEnvelope = self.execute_typed("redact.listMarks", json!({}))?;
        decode_redaction_marks(envelope.marks)
    }

    /// Removes a queued redaction mark by `id` (`redact.removeMark`).
    pub fn remove_redaction(&mut self, id: u64) -> Result<CommandOutcome, ApiError> {
        self.execute_json("redact.removeMark", json!({ "id": id }))
    }

    /// Exports a pixel-flattened redacted PDF to `output_path` within the write sandbox
    /// (`redact.exportFlattenedPdf`).
    pub fn export_redacted_pdf(
        &mut self,
        output_path: &Path,
        opts: &RedactionPdfOptions,
    ) -> Result<CommandOutcome, ApiError> {
        let out_str = path_to_utf8(output_path)?;
        self.execute_json(
            "redact.exportFlattenedPdf",
            json!({
                "outputPath": out_str,
                "dpi": opts.dpi,
                "style": opts.style.as_id_str(),
                "stripAllMetadata": opts.strip_all_metadata,
            }),
        )
    }

    /// Inspects document features that would be stripped or degraded when exporting to `format`
    /// (`file.inspectExportLoss`).
    pub fn inspect_export_loss(
        &mut self,
        format: ConvertFormat,
    ) -> Result<ExportLossReport, ApiError> {
        let wire: ExportLossReportWire = self.execute_typed(
            "file.inspectExportLoss",
            json!({ "format": format.as_str() }),
        )?;
        Ok(ExportLossReport {
            format: parse_format_id_str(&wire.format),
            categories: wire.categories,
            i18n_keys: wire.i18n_keys,
        })
    }

    /// Lists Keep-Standard local version history entries for the active document (`version.list`).
    pub fn list_versions(&mut self) -> Result<VersionListResult, ApiError> {
        self.execute_typed("version.list", json!({}))
    }

    /// Saves a pinned named snapshot of the current document in `<profile>/versions/`
    /// (`version.saveNamed`).
    pub fn save_named_version(&mut self, label: &str) -> Result<VersionEntryInfo, ApiError> {
        let envelope: SaveVersionEnvelope =
            self.execute_typed("version.saveNamed", json!({ "label": label }))?;
        Ok(envelope.version)
    }

    /// Renames an existing local version snapshot (`version.rename`).
    pub fn rename_version(
        &mut self,
        version_id: &str,
        label: &str,
    ) -> Result<CommandOutcome, ApiError> {
        self.execute_json(
            "version.rename",
            json!({ "versionId": version_id, "label": label }),
        )
    }

    /// Pins or unpins a local version snapshot against FIFO eviction (`version.setPinned`).
    pub fn set_version_pinned(
        &mut self,
        version_id: &str,
        pinned: bool,
    ) -> Result<CommandOutcome, ApiError> {
        self.execute_json(
            "version.setPinned",
            json!({ "versionId": version_id, "pinned": pinned }),
        )
    }

    /// Compares a stored local version snapshot against the active document
    /// (`version.compareWithCurrent`).
    pub fn compare_version_with_current(
        &mut self,
        version_id: &str,
        opts: &CompareOptions,
    ) -> Result<CompareResult, ApiError> {
        let mut map = compare_options_map(opts)?;
        map.insert("versionId".to_owned(), Value::String(version_id.to_owned()));
        self.execute_typed("version.compareWithCurrent", Value::Object(map))
    }

    /// Restores a stored local version snapshot as a standalone copy, optionally writing it inside
    /// `PathSandbox` write roots to `output_path` (`version.restoreAsCopy`).
    pub fn restore_version_as_copy(
        &mut self,
        version_id: &str,
        output_path: Option<&Path>,
    ) -> Result<RestoreAsCopyResult, ApiError> {
        let params = match output_path {
            Some(path) => {
                let out_str = path_to_utf8(path)?;
                json!({ "versionId": version_id, "outputPath": out_str })
            }
            None => json!({ "versionId": version_id }),
        };
        self.execute_typed("version.restoreAsCopy", params)
    }

    /// Restores a stored local version snapshot into the active session after capturing a
    /// [`rocx_versioning::VersionKind::PreRestore`] safety snapshot (`version.restoreIntoCurrent`).
    pub fn restore_version_into_current(
        &mut self,
        version_id: &str,
    ) -> Result<VersionRestoreResult, ApiError> {
        self.execute_typed(
            "version.restoreIntoCurrent",
            json!({ "versionId": version_id }),
        )
    }

    /// Deletes a local version snapshot from `<profile>/versions/` (`version.delete`).
    pub fn delete_version(&mut self, version_id: &str) -> Result<CommandOutcome, ApiError> {
        self.execute_json("version.delete", json!({ "versionId": version_id }))
    }

    fn resolve_all_changes(
        &mut self,
        command: &str,
        shown_only: bool,
    ) -> Result<CommandOutcome, ApiError> {
        if !shown_only {
            let inventory = self.list_changes()?;
            if inventory.changes.iter().any(|group| !group.visible) {
                return Err(ApiError::InvalidArgument(
                    "cannot resolve hidden changes when `shown_only` is false while a markup filter hides revisions; clear the markup filter first or pass `shown_only = true`"
                        .to_owned(),
                ));
            }
        }
        self.execute_json(command, json!({}))
    }
}

fn group_id_param(group_id: Option<RevisionChangeId>) -> Value {
    match group_id {
        Some(id) => json!({ "groupId": id.0 }),
        None => json!({}),
    }
}

fn compare_options_map(opts: &CompareOptions) -> Result<Map<String, Value>, ApiError> {
    let value = serde_json::to_value(opts).map_err(|err| {
        ApiError::InvalidArgument(format!("failed to serialize compare options: {err}"))
    })?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(ApiError::InvalidArgument(
            "compare options must serialize to a JSON object".to_owned(),
        )),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrivacyAuditReportWire {
    has_core_metadata: bool,
    author: Option<String>,
    last_saved_by: Option<String>,
    company: Option<String>,
    custom_property_count: usize,
    comment_count: usize,
    revision_count: usize,
    rsid_count: usize,
    has_printer_settings: bool,
    images_with_metadata: usize,
    #[serde(default)]
    people_count: usize,
}

impl PrivacyAuditReportWire {
    fn into_report(self) -> PrivacyAuditReport {
        PrivacyAuditReport {
            has_core_metadata: self.has_core_metadata,
            author: self.author,
            last_saved_by: self.last_saved_by,
            company: self.company,
            custom_property_count: self.custom_property_count,
            comment_count: self.comment_count,
            revision_count: self.revision_count,
            rsid_count: self.rsid_count,
            has_printer_settings: self.has_printer_settings,
            images_with_metadata: self.images_with_metadata,
            people_count: self.people_count,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrivacyScrubReportWire {
    cleared_core_fields: usize,
    cleared_app_fields: usize,
    removed_custom_properties: usize,
    removed_comments: usize,
    resolved_revisions: usize,
    stripped_rsids: usize,
    removed_printer_settings: usize,
    scrubbed_images: usize,
    #[serde(default)]
    removed_people: usize,
}

impl PrivacyScrubReportWire {
    fn into_report(self) -> PrivacyScrubReport {
        PrivacyScrubReport {
            cleared_core_fields: self.cleared_core_fields,
            cleared_app_fields: self.cleared_app_fields,
            removed_custom_properties: self.removed_custom_properties,
            removed_comments: self.removed_comments,
            resolved_revisions: self.resolved_revisions,
            stripped_rsids: self.stripped_rsids,
            removed_printer_settings: self.removed_printer_settings,
            scrubbed_images: self.scrubbed_images,
            removed_people: self.removed_people,
        }
    }
}

fn extract_redaction_mark(
    envelope: AddSelectionEnvelope,
    command_id: &str,
) -> Result<RedactionMark, ApiError> {
    let mark_wire = envelope.mark.ok_or_else(|| {
        ApiError::Command(CommandError::InternalError(format!(
            "`{command_id}` returned no redaction mark"
        )))
    })?;
    mark_wire.into_mark()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddSelectionEnvelope {
    mark: Option<RedactionMarkWire>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClearRedactionsEnvelope {
    cleared_count: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListPrintersEnvelope {
    printers: Vec<PrinterInfo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RedactionMarksEnvelope {
    marks: Vec<RedactionMarkWire>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RedactionMarkWire {
    id: u64,
    style: String,
    label: Option<String>,
    target: RedactionTargetWire,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum RedactionTargetWire {
    #[serde(rename_all = "camelCase")]
    ParagraphRange {
        part_id: PartId,
        paragraph_id: NodeId,
        utf16_start: u32,
        utf16_end: u32,
    },
    #[serde(rename_all = "camelCase")]
    BlockNode { part_id: PartId, node_id: NodeId },
    #[serde(rename_all = "camelCase")]
    PageRect {
        page_index: usize,
        x_pt: f64,
        y_pt: f64,
        width_pt: f64,
        height_pt: f64,
    },
}

impl RedactionMarkWire {
    fn into_mark(self) -> Result<RedactionMark, ApiError> {
        let style = RedactionStyle::from_id_str(&self.style).ok_or_else(|| {
            ApiError::Command(CommandError::InternalError(format!(
                "unsupported redaction style `{}` returned by server",
                self.style
            )))
        })?;
        let target = match self.target {
            RedactionTargetWire::ParagraphRange {
                part_id,
                paragraph_id,
                utf16_start,
                utf16_end,
            } => RedactionTarget::ParagraphRange {
                part_id,
                paragraph_id,
                utf16_start,
                utf16_end,
            },
            RedactionTargetWire::BlockNode { part_id, node_id } => {
                RedactionTarget::BlockNode { part_id, node_id }
            }
            RedactionTargetWire::PageRect {
                page_index,
                x_pt,
                y_pt,
                width_pt,
                height_pt,
            } => RedactionTarget::PageRect {
                page_index,
                x_pt,
                y_pt,
                width_pt,
                height_pt,
            },
        };
        Ok(RedactionMark {
            id: self.id,
            target,
            style,
            label: self.label,
        })
    }
}

fn decode_redaction_marks(wires: Vec<RedactionMarkWire>) -> Result<Vec<RedactionMark>, ApiError> {
    wires
        .into_iter()
        .map(RedactionMarkWire::into_mark)
        .collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportLossReportWire {
    format: String,
    categories: Vec<String>,
    i18n_keys: Vec<String>,
}

fn parse_format_id_str(raw: &str) -> FormatId {
    match raw.trim().to_ascii_lowercase().as_str() {
        "docx" => FormatId::Docx,
        "dotx" => FormatId::Dotx,
        "docm" => FormatId::Docm,
        "dotm" => FormatId::Dotm,
        "doc" => FormatId::Doc,
        "odt" => FormatId::Odt,
        "fodt" => FormatId::Fodt,
        "hwpx" => FormatId::Hwpx,
        "markdown" | "md" => FormatId::Markdown,
        "pdf" => FormatId::Pdf,
        "rtf" => FormatId::Rtf,
        "txt" | "plaintext" | "plain_text" | "plain-text" => FormatId::PlainText,
        "html" | "htm" => FormatId::Html,
        "epub" => FormatId::Epub,
        "wpd" | "wp" | "wp5" | "wp6" | "wordperfect" => FormatId::Wpd,
        _ => FormatId::Custom(Arc::from(raw)),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::Duration;

    use rocx_commands::{
        ControlServer, ControlServerConfig, EditorSession, PathSandbox, QueuedDocumentHost,
        SessionConfig,
    };
    use rocx_contracts::{
        AuthorIdentity, ControlErrorCode, MarkupFilter, MarkupViewMode, ResourceLimits,
        RevisionKind,
    };
    use rocx_store::{OoxmlPackage, read_zip_bounded, validate_package_invariants};
    use rocx_versioning::{VersionKind, VersionStore, VersionStoreConfig};

    use crate::{
        ApiConfig, ApiError, CompareDocumentsParams, CompareOptions, ConnectOptions, DocxClient,
        SetSelectionParams, TextQueryOptions,
    };

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rust_docx_api_review_{prefix}_{}_{}",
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

    struct LivePump {
        running: Arc<AtomicBool>,
        server: ControlServer,
        pump: Option<std::thread::JoinHandle<()>>,
    }

    impl LivePump {
        fn start(
            profile_dir: &Path,
            instance_id: &str,
            sandbox: PathSandbox,
            versions_root: Option<&Path>,
        ) -> (Self, u16) {
            let (host_client, mut inbox) = QueuedDocumentHost::pair(32);
            let running = Arc::new(AtomicBool::new(true));
            let flag = Arc::clone(&running);
            let version_store = versions_root.map(|root| {
                Arc::new(
                    VersionStore::new(VersionStoreConfig::with_versions_root(root))
                        .expect("create VersionStore"),
                )
            });
            let pump = std::thread::spawn(move || {
                let mut session = EditorSession::new_blank(SessionConfig {
                    sandbox,
                    version_store,
                    author: AuthorIdentity::new("Alice", Some("A")).expect("author"),
                    date_override: Some("2026-11-23T10:00:00Z".to_owned()),
                    ..SessionConfig::default()
                })
                .expect("session");
                while flag.load(Ordering::Acquire) {
                    if inbox.drain_on_main_thread(&mut session) == 0 {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }
            });
            let server = ControlServer::start_with_client(
                ControlServerConfig {
                    bind_host: "127.0.0.1".to_owned(),
                    bind_port: 0,
                    profile_dir: profile_dir.to_path_buf(),
                    instance_id: instance_id.to_owned(),
                    ..ControlServerConfig::default()
                },
                host_client,
            )
            .expect("start ControlServer");
            let port = server.local_addr().port();
            (
                Self {
                    running,
                    server,
                    pump: Some(pump),
                },
                port,
            )
        }
    }

    impl Drop for LivePump {
        fn drop(&mut self) {
            self.running.store(false, Ordering::Release);
            self.server.stop();
            if let Some(handle) = self.pump.take() {
                let _ = handle.join();
            }
        }
    }

    fn assert_keep_standard_docx(path: &Path) -> OoxmlPackage {
        let bytes = std::fs::read(path).expect("read .docx");
        let zip = read_zip_bounded(&bytes, &ResourceLimits::DEFAULT).expect("read zip");
        assert!(
            !zip.entries.iter().any(|e| {
                let low = e.key.to_ascii_lowercase();
                low.contains("version") || low.contains("customxml")
            }),
            "Keep-Standard violation in {}",
            path.display()
        );
        let (pkg, _) =
            OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("parse .docx");
        validate_package_invariants(&pkg).expect("validate package invariants");
        pkg
    }

    fn seed_tracked_edits_and_verify_markup_modes(client: &mut DocxClient) {
        client.insert_text("Base text").expect("seed base text");
        let tc_on = client
            .set_track_changes(true)
            .expect("enable track changes");
        assert!(tc_on.snapshot.track_revisions);

        client
            .set_selection(SetSelectionParams::at_paragraph(0, 4))
            .expect("caret after Base");
        client.insert_text(" tracked").expect("tracked insert");

        client
            .set_selection(SetSelectionParams::range_in_paragraph(0, 12, 17))
            .expect("select ' text'");
        client.delete_backward().expect("tracked delete");

        let inv = client.list_changes().expect("list_changes");
        assert_eq!(inv.changes.len(), 2);
        assert!(
            inv.changes
                .iter()
                .any(|c| c.kind == RevisionKind::Insertion)
        );
        assert!(inv.changes.iter().any(|c| c.kind == RevisionKind::Deletion));
        assert!(!inv.reviewers.is_empty());
        assert!(inv.author_colors.contains_key("Alice"));
        assert!(inv.changes.iter().all(|c| {
            c.visible
                && !c.atoms.is_empty()
                && !c.revision_ids.is_empty()
                && c.primary_part_id.as_str() == "word/document.xml"
                && c.paragraph_id.is_some()
                && !c.summary_text.is_empty()
                && c.author == "Alice"
        }));

        client
            .set_markup_mode(MarkupViewMode::AllMarkup)
            .expect("AllMarkup");
        let text_all = client
            .get_text(TextQueryOptions::default())
            .expect("text AllMarkup");
        assert_eq!(text_all.markup_mode, MarkupViewMode::AllMarkup);
        assert_eq!(text_all.text, "Base tracked text");

        client
            .set_markup_mode(MarkupViewMode::SimpleMarkup)
            .expect("SimpleMarkup");
        let text_simple = client
            .get_text(TextQueryOptions::default())
            .expect("text SimpleMarkup");
        assert_eq!(text_simple.markup_mode, MarkupViewMode::SimpleMarkup);
        assert_eq!(text_simple.text, "Base tracked");

        client
            .set_markup_mode(MarkupViewMode::NoMarkup)
            .expect("NoMarkup");
        let text_no = client
            .get_text(TextQueryOptions::default())
            .expect("text NoMarkup");
        assert_eq!(text_no.markup_mode, MarkupViewMode::NoMarkup);
        assert_eq!(text_no.text, "Base tracked");

        client
            .set_markup_mode(MarkupViewMode::Original)
            .expect("Original");
        let text_orig = client
            .get_text(TextQueryOptions::default())
            .expect("text Original");
        assert_eq!(text_orig.markup_mode, MarkupViewMode::Original);
        assert_eq!(text_orig.text, "Base text");

        client
            .set_markup_mode(MarkupViewMode::AllMarkup)
            .expect("restore AllMarkup");
    }

    fn exercise_comments_lifecycle(client: &mut DocxClient) {
        client
            .set_selection(SetSelectionParams::range_in_paragraph(0, 0, 4))
            .expect("select Base");
        let created = client
            .create_comment("Initial review note")
            .expect("create_comment");
        let cid = created.root.id.clone();
        assert_eq!(created.root.text, "Initial review note");
        assert!(!created.done);

        client
            .reply_comment(&cid, "Follow-up reply")
            .expect("reply_comment");
        client
            .edit_comment(&cid, "Updated review note")
            .expect("edit_comment");
        client.resolve_comment(&cid).expect("resolve_comment");

        let resolved_list = client.list_comments().expect("list_comments resolved");
        assert_eq!(resolved_list.len(), 1);
        assert_eq!(resolved_list[0].root.text, "Updated review note");
        assert_eq!(resolved_list[0].replies.len(), 1);
        assert_eq!(resolved_list[0].replies[0].text, "Follow-up reply");
        assert!(resolved_list[0].done);
        assert_eq!(
            resolved_list[0].anchored_part.as_ref().map(|p| p.as_str()),
            Some("word/document.xml")
        );
        assert_eq!(resolved_list[0].anchor_page, Some(0));
        assert!(resolved_list[0].anchor_y_pt.is_some());

        client.reopen_comment(&cid).expect("reopen_comment");
        let reopened_list = client.list_comments().expect("list_comments reopened");
        assert!(!reopened_list[0].done);

        client.delete_comment(&cid).expect("delete_comment");
        let after_delete = client.list_comments().expect("list_comments after delete");
        assert!(after_delete.is_empty());
    }

    fn exercise_change_resolution(client: &mut DocxClient) {
        let initial = client.list_changes().expect("list_changes before filter");
        let author_name = initial.changes[0].author.clone();
        let hidden_filter = MarkupFilter {
            hidden_authors: BTreeSet::from([author_name]),
            ..MarkupFilter::default()
        };
        client
            .set_markup_filter(&hidden_filter)
            .expect("hide author");
        let filtered_inv = client.list_changes().expect("list filtered");
        assert!(filtered_inv.changes.iter().all(|c| !c.visible));

        let refused_all = client
            .accept_all_changes(false)
            .expect_err("accept_all_changes(false) refuses when hidden changes exist");
        assert!(matches!(refused_all, ApiError::InvalidArgument(_)));

        let shown_empty = client
            .accept_all_changes(true)
            .expect("accept_all_changes(true) skips hidden changes");
        assert!(!shown_empty.changed);

        client
            .set_markup_filter(&MarkupFilter::default())
            .expect("clear filter");

        let inv = client.list_changes().expect("list visible");
        assert_eq!(inv.changes.len(), 2);
        let first_id = inv.changes[0].group_id;
        let second_id = inv.changes[1].group_id;

        let acc = client.accept_change(Some(first_id)).expect("accept_change");
        assert_eq!(acc.resolved_groups, 1);
        let rej_next = client
            .reject_change(None)
            .expect("reject_change(None) resolves remaining change");
        assert_eq!(rej_next.resolved_groups, 1);
        client.undo().expect("undo reject_change(None)");

        client.undo().expect("undo accept_change");
        let rej = client
            .reject_change(Some(second_id))
            .expect("reject_change");
        assert_eq!(rej.resolved_groups, 1);

        let acc_next = client
            .accept_change(None)
            .expect("accept_change(None) resolves remaining change");
        assert_eq!(acc_next.resolved_groups, 1);
        client.undo().expect("undo accept_change(None)");
        client.undo().expect("undo reject_change");

        let rej_all = client.reject_all_changes(true).expect("reject_all_changes");
        assert!(rej_all.changed);
        assert!(client.list_changes().expect("empty").changes.is_empty());

        client.undo().expect("undo reject_all");
        let acc_all = client
            .accept_all_changes(false)
            .expect("accept_all_changes");
        assert!(acc_all.changed);
        assert!(
            client
                .list_changes()
                .expect("empty after accept_all")
                .changes
                .is_empty()
        );
    }

    fn exercise_review_and_comments(client: &mut DocxClient) {
        seed_tracked_edits_and_verify_markup_modes(client);
        exercise_comments_lifecycle(client);
        exercise_change_resolution(client);
        let tc_off = client
            .set_track_changes(false)
            .expect("disable track changes");
        assert!(!tc_off.snapshot.track_revisions);
    }

    #[test]
    fn review_comments_and_markup_modes_round_trip() {
        let temp = TempDirGuard::new("review_rt");
        let profile_dir = temp.path().join("profile");
        std::fs::create_dir_all(&profile_dir).expect("create profile");

        let mut headless = DocxClient::new_blank(ApiConfig {
            author: Some(AuthorIdentity::new("Alice", Some("A")).expect("author")),
            ..ApiConfig::default()
        })
        .expect("headless");
        exercise_review_and_comments(&mut headless);

        let (_pump, port) =
            LivePump::start(&profile_dir, "review", PathSandbox::unrestricted(), None);
        let mut live = DocxClient::connect(ConnectOptions {
            port,
            profile_dir: Some(profile_dir),
            instance_id: Some("review".to_owned()),
            ..ConnectOptions::default()
        })
        .expect("connect live");
        exercise_review_and_comments(&mut live);

        assert_eq!(
            headless
                .get_text(TextQueryOptions::default())
                .expect("h text"),
            live.get_text(TextQueryOptions::default()).expect("l text")
        );
    }

    fn exercise_version_history(client: &mut DocxClient, write_dir: &Path, outside_dir: &Path) {
        let active_doc = write_dir.join("active.docx");
        client.save_as(&active_doc).expect("bind active path");
        client.insert_text("Draft clause one").expect("insert v1");
        client.save().expect("auto-save snapshot");

        let named = client
            .save_named_version("Signed Milestone")
            .expect("save_named_version");
        assert_eq!(named.kind, VersionKind::Named);
        assert!(named.pinned);
        assert_eq!(named.sha256_hex.len(), 64);
        assert!(named.byte_len > 0);
        assert_eq!(named.author, "Alice");
        assert!(named.created_epoch_secs > 0);
        assert_eq!(named.label.as_deref(), Some("Signed Milestone"));

        let list1 = client.list_versions().expect("list_versions 1");
        assert!(!list1.doc_key.is_empty());
        assert!(
            list1
                .versions
                .iter()
                .any(|v| v.kind == VersionKind::AutoSave)
        );
        assert!(
            list1
                .versions
                .iter()
                .any(|v| v.version_id == named.version_id)
        );

        client
            .rename_version(&named.version_id, "Renamed Milestone")
            .expect("rename_version");
        client
            .set_version_pinned(&named.version_id, false)
            .expect("set_version_pinned");

        let list2 = client.list_versions().expect("list_versions 2");
        let renamed_entry = list2
            .versions
            .iter()
            .find(|v| v.version_id == named.version_id)
            .expect("renamed entry");
        assert_eq!(renamed_entry.label.as_deref(), Some("Renamed Milestone"));
        assert!(!renamed_entry.pinned);

        client.insert_text(" plus addendum").expect("modify doc");
        let cmp_opts = CompareOptions::default().with_author("Reviewer");
        let cmp_ver = client
            .compare_version_with_current(&named.version_id, &cmp_opts)
            .expect("compare_version_with_current");
        assert!(!cmp_ver.identical);
        assert_eq!(cmp_ver.modified_paragraphs, 1);

        verify_restore_and_delete(
            client,
            &named.version_id,
            &active_doc,
            write_dir,
            outside_dir,
        );
    }

    fn verify_restore_and_delete(
        client: &mut DocxClient,
        version_id: &str,
        active_doc: &Path,
        write_dir: &Path,
        outside_dir: &Path,
    ) {
        let copy_mem = client
            .restore_version_as_copy(version_id, None)
            .expect("restore_version_as_copy in-memory");
        assert!(copy_mem.byte_len > 0);
        assert_eq!(copy_mem.output_path, None);

        let copy_out = write_dir.join("restored_copy.docx");
        let copy_res = client
            .restore_version_as_copy(version_id, Some(&copy_out))
            .expect("restore_version_as_copy to disk");
        assert!(copy_res.byte_len > 0);
        assert!(copy_out.exists());
        assert_keep_standard_docx(&copy_out);

        let copy_escape = client
            .restore_version_as_copy(version_id, Some(&outside_dir.join("escape.docx")))
            .expect_err("restore_version_as_copy outside write root must fail");
        assert_eq!(copy_escape.error_code(), ControlErrorCode::Rejected);

        let restored = client
            .restore_version_into_current(version_id)
            .expect("restore_version_into_current");
        let safety = restored
            .safety_snapshot
            .expect("PreRestore snapshot created");
        assert_eq!(safety.kind, VersionKind::PreRestore);
        assert_eq!(
            client
                .get_text(TextQueryOptions::default())
                .expect("restored text")
                .text,
            "Draft clause one"
        );

        client.save().expect("save restored");
        assert_keep_standard_docx(active_doc);

        client.delete_version(version_id).expect("delete_version");
        let list3 = client.list_versions().expect("list_versions after delete");
        assert!(!list3.versions.iter().any(|v| v.version_id == version_id));
    }

    fn exercise_compare_documents(
        client: &mut DocxClient,
        read_dir: &Path,
        write_dir: &Path,
        outside_dir: &Path,
    ) {
        let orig_path = read_dir.join("orig.docx");
        let rev_path = read_dir.join("rev.docx");
        let outside_path = outside_dir.join("secret.docx");
        let out_diff = write_dir.join("diff.docx");

        let mut c1 = DocxClient::new_blank(ApiConfig::default()).expect("c1");
        c1.insert_text("Original sentence").expect("c1 text");
        c1.save_as(&orig_path).expect("save orig");

        let mut c2 = DocxClient::new_blank(ApiConfig::default()).expect("c2");
        c2.insert_text("Revised sentence").expect("c2 text");
        c2.save_as(&rev_path).expect("save rev");
        c2.save_as(&outside_path).expect("save outside");

        let denied_read = client
            .compare_documents(&CompareDocumentsParams::new(&outside_path, &rev_path))
            .expect_err("outside originalPath must fail sandbox");
        assert_eq!(denied_read.error_code(), ControlErrorCode::Rejected);

        let denied_rev_read = client
            .compare_documents(&CompareDocumentsParams::new(&orig_path, &outside_path))
            .expect_err("outside revisedPath must fail sandbox");
        assert_eq!(denied_rev_read.error_code(), ControlErrorCode::Rejected);

        let denied_write = client
            .compare_documents(
                &CompareDocumentsParams::new(&orig_path, &rev_path)
                    .with_output_path(outside_dir.join("escape_diff.docx")),
            )
            .expect_err("outside outputPath must fail sandbox");
        assert_eq!(denied_write.error_code(), ControlErrorCode::Rejected);

        let same_cmp = client
            .compare_documents(
                &CompareDocumentsParams::new(&orig_path, &orig_path).with_options(
                    CompareOptions {
                        compare_formatting: false,
                        compare_tables: false,
                        compare_headers_footers: false,
                        compare_notes: false,
                        ..CompareOptions::default()
                    }
                    .with_author_identity(
                        &AuthorIdentity::new("Reviewer", Some("R")).expect("reviewer"),
                    ),
                ),
            )
            .expect("identical compare_documents");
        assert!(same_cmp.identical);
        assert_eq!(same_cmp.output_path, None);

        let cmp_res = client
            .compare_documents(
                &CompareDocumentsParams::new(&orig_path, &rev_path).with_output_path(&out_diff),
            )
            .expect("compare_documents");
        assert!(!cmp_res.identical);
        assert_eq!(cmp_res.modified_paragraphs, 1);
        assert!(cmp_res.output_path.is_some());
        assert!(out_diff.exists());
        assert_keep_standard_docx(&out_diff);
    }

    #[test]
    fn compare_and_local_version_history_preserve_keep_standard_docx() {
        let temp = TempDirGuard::new("cmp_ver");
        let read_dir = temp.path().join("read");
        let write_dir = temp.path().join("write");
        let outside_dir = temp.path().join("outside");
        let h_profile = write_dir.join("h_profile");
        let l_profile = temp.path().join("l_control_profile");
        let l_versions = write_dir.join("l_versions");
        std::fs::create_dir_all(&read_dir).expect("read");
        std::fs::create_dir_all(&write_dir).expect("write");
        std::fs::create_dir_all(&outside_dir).expect("outside");
        std::fs::create_dir_all(&h_profile).expect("h_profile");
        std::fs::create_dir_all(&l_profile).expect("l_profile");

        let sandbox = PathSandbox::confined(
            vec![read_dir.clone(), write_dir.clone()],
            vec![write_dir.clone()],
        );
        let mut headless = DocxClient::new_blank(ApiConfig {
            sandbox: sandbox.clone(),
            author: Some(AuthorIdentity::new("Alice", Some("A")).expect("author")),
            version_profile_dir: Some(h_profile),
            ..ApiConfig::default()
        })
        .expect("headless");
        exercise_version_history(&mut headless, &write_dir, &outside_dir);
        exercise_compare_documents(&mut headless, &read_dir, &write_dir, &outside_dir);

        let (_pump, port) = LivePump::start(&l_profile, "ver-test", sandbox, Some(&l_versions));
        let mut live = DocxClient::connect(ConnectOptions {
            port,
            profile_dir: Some(l_profile),
            instance_id: Some("ver-test".to_owned()),
            ..ConnectOptions::default()
        })
        .expect("connect live");
        let live_write = write_dir.join("live_sub");
        std::fs::create_dir_all(&live_write).expect("live_write");
        exercise_version_history(&mut live, &live_write, &outside_dir);
        exercise_compare_documents(&mut live, &read_dir, &live_write, &outside_dir);
    }

    fn exercise_merge_privacy_redaction_and_loss(
        client: &mut DocxClient,
        read_dir: &Path,
        write_dir: &Path,
        outside_dir: &Path,
        tag: &str,
    ) {
        let base_path = read_dir.join(format!("{tag}_base.docx"));
        let ours_path = read_dir.join(format!("{tag}_ours.docx"));
        let theirs_path = read_dir.join(format!("{tag}_theirs.docx"));
        let merged_out = write_dir.join(format!("{tag}_merged.docx"));

        for (p, text) in [
            (&base_path, "Clause one.\nClause two."),
            (&ours_path, "Clause one edited by ours.\nClause two."),
            (&theirs_path, "Clause one.\nClause two edited by theirs."),
        ] {
            let mut doc = DocxClient::new_blank(ApiConfig::default()).expect("doc");
            for (idx, line) in text.lines().enumerate() {
                if idx > 0 {
                    doc.split_paragraph().expect("split");
                }
                doc.insert_text(line).expect("insert");
            }
            doc.save_as(p).expect("save merge input");
        }

        let merge_res = client
            .merge_documents(
                &crate::MergeDocumentsParams::new(&base_path, &ours_path, &theirs_path)
                    .with_output_path(&merged_out)
                    .with_conflict_policy(rocx_contracts::MergeConflictPolicy::KeepBothAsTracked)
                    .with_ours_author("Alice")
                    .with_theirs_author("Bob"),
            )
            .expect("merge_documents");
        assert_eq!(merge_res.conflict_count, 0);
        assert_eq!(
            merge_res.conflict_policy,
            rocx_contracts::MergeConflictPolicy::KeepBothAsTracked
        );
        assert!(merged_out.exists());
        assert_keep_standard_docx(&merged_out);

        let merge_escape = client
            .merge_documents(
                &crate::MergeDocumentsParams::new(&base_path, &ours_path, &theirs_path)
                    .with_output_path(outside_dir.join("escape_merged.docx")),
            )
            .expect_err("merge output outside sandbox must fail");
        assert_eq!(merge_escape.error_code(), ControlErrorCode::Rejected);

        client
            .insert_text("Confidential SSN 123-45-6789 and Secret token.")
            .expect("insert sensitive text");
        client
            .set_selection(SetSelectionParams::range_in_paragraph(0, 0, 12))
            .expect("select Confidential");
        let sel_mark = client
            .add_redaction_for_selection(rocx_contracts::RedactionStyle::Black, Some("PII"))
            .expect("add_redaction_for_selection");
        assert_eq!(sel_mark.style, rocx_contracts::RedactionStyle::Black);
        assert_eq!(sel_mark.label.as_deref(), Some("PII"));

        let found_marks = client
            .find_and_mark_redactions("Secret", true, true, rocx_contracts::RedactionStyle::White)
            .expect("find_and_mark_redactions");
        assert_eq!(found_marks.len(), 1);
        assert_eq!(found_marks[0].style, rocx_contracts::RedactionStyle::White);

        let listed = client.list_redactions().expect("list_redactions");
        assert_eq!(listed.len(), 2);

        client
            .remove_redaction(found_marks[0].id)
            .expect("remove_redaction");
        let listed_after = client.list_redactions().expect("list_redactions after");
        assert_eq!(listed_after.len(), 1);

        let redacted_pdf = write_dir.join(format!("{tag}_redacted.pdf"));
        let pdf_outcome = client
            .export_redacted_pdf(
                &redacted_pdf,
                &rocx_contracts::RedactionPdfOptions::default(),
            )
            .expect("export_redacted_pdf");
        assert!(redacted_pdf.exists());
        assert!(
            pdf_outcome
                .data
                .get("bytes")
                .and_then(serde_json::Value::as_u64)
                .is_some_and(|n| n > 0)
        );

        let loss = client
            .inspect_export_loss(crate::ConvertFormat::PlainText)
            .expect("inspect_export_loss");
        assert_eq!(loss.format, rocx_io::FormatId::PlainText);

        client
            .execute_json(
                "doc.setProperties",
                serde_json::json!({ "creator": "LeakAuthor" }),
            )
            .expect("set creator property");
        let audit_before = client
            .audit_privacy_metadata()
            .expect("audit_privacy_metadata before");
        assert!(audit_before.has_findings());
        assert_eq!(audit_before.author.as_deref(), Some("LeakAuthor"));

        let scrub_rep = client
            .strip_privacy_metadata(&rocx_contracts::PrivacyScrubOptions::all())
            .expect("strip_privacy_metadata");
        assert!(scrub_rep.cleared_core_fields >= 1);

        let audit_after = client
            .audit_privacy_metadata()
            .expect("audit_privacy_metadata after");
        assert!(!audit_after.has_findings());
    }

    #[test]
    fn api_converts_rtf_txt_html_epub_and_dispatches_merge_privacy_redaction() {
        let temp = TempDirGuard::new("m20_review");
        let read_dir = temp.path().join("read");
        let write_dir = temp.path().join("write");
        let outside_dir = temp.path().join("outside");
        let l_profile = temp.path().join("l_control_profile");
        std::fs::create_dir_all(&read_dir).expect("read");
        std::fs::create_dir_all(&write_dir).expect("write");
        std::fs::create_dir_all(&outside_dir).expect("outside");
        std::fs::create_dir_all(&l_profile).expect("l_profile");

        let sandbox = PathSandbox::confined(
            vec![read_dir.clone(), write_dir.clone()],
            vec![write_dir.clone()],
        );
        let mut headless = DocxClient::new_blank(ApiConfig {
            sandbox: sandbox.clone(),
            author: Some(AuthorIdentity::new("Alice", Some("A")).expect("author")),
            ..ApiConfig::default()
        })
        .expect("headless");
        exercise_merge_privacy_redaction_and_loss(
            &mut headless,
            &read_dir,
            &write_dir,
            &outside_dir,
            "headless",
        );

        let (_pump, port) = LivePump::start(&l_profile, "m20-review", sandbox, None);
        let mut live = DocxClient::connect(ConnectOptions {
            port,
            profile_dir: Some(l_profile),
            instance_id: Some("m20-review".to_owned()),
            ..ConnectOptions::default()
        })
        .expect("connect live");
        exercise_merge_privacy_redaction_and_loss(
            &mut live,
            &read_dir,
            &write_dir,
            &outside_dir,
            "live",
        );
    }

    #[test]
    fn parse_format_id_str_covers_all_builtin_variants_and_aliases() {
        use super::parse_format_id_str;
        use rocx_io::FormatId;
        assert_eq!(parse_format_id_str("docx"), FormatId::Docx);
        assert_eq!(parse_format_id_str("dotx"), FormatId::Dotx);
        assert_eq!(parse_format_id_str("odt"), FormatId::Odt);
        assert_eq!(parse_format_id_str("fodt"), FormatId::Fodt);
        assert_eq!(parse_format_id_str("hwpx"), FormatId::Hwpx);
        assert_eq!(parse_format_id_str(" HWPX "), FormatId::Hwpx);
        assert_eq!(parse_format_id_str("markdown"), FormatId::Markdown);
        assert_eq!(parse_format_id_str("md"), FormatId::Markdown);
        assert_eq!(parse_format_id_str("pdf"), FormatId::Pdf);
        assert_eq!(parse_format_id_str("rtf"), FormatId::Rtf);
        assert_eq!(parse_format_id_str("txt"), FormatId::PlainText);
        assert_eq!(parse_format_id_str("plainText"), FormatId::PlainText);
        assert_eq!(parse_format_id_str("plain_text"), FormatId::PlainText);
        assert_eq!(parse_format_id_str("plain-text"), FormatId::PlainText);
        assert_eq!(parse_format_id_str("html"), FormatId::Html);
        assert_eq!(parse_format_id_str("htm"), FormatId::Html);
        assert_eq!(parse_format_id_str("epub"), FormatId::Epub);
        assert_eq!(
            parse_format_id_str("custom_x"),
            FormatId::Custom(Arc::from("custom_x"))
        );
    }
}
