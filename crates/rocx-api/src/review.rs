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
        let mut params = json!({
            "stripCoreProperties": opts.strip_core_properties,
            "stripAppProperties": opts.strip_app_properties,
            "stripCustomProperties": opts.strip_custom_properties,
            "stripComments": opts.strip_comments,
            "acceptAndStripRevisions": opts.accept_and_strip_revisions,
            "stripRsids": opts.strip_rsids,
            "stripPrinterAndAuthorSettings": opts.strip_printer_and_author_settings,
            "stripImageMetadata": opts.strip_image_metadata,
        });
        if opts.preserve_accessibility_properties
            && let Some(map) = params.as_object_mut()
        {
            map.insert(
                "preserveAccessibilityProperties".to_owned(),
                Value::Bool(true),
            );
        }
        let wire: PrivacyScrubReportWire =
            self.execute_typed("privacy.stripMetadata", params)?;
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
    #[serde(default)]
    zotero_pref_count: usize,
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
            zotero_pref_count: self.zotero_pref_count,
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
mod tests;
