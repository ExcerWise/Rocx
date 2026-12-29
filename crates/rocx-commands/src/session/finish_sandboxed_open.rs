use super::{
    Arc, AuditEventKind, AuthorIdentity, CommandError, DocumentProtectionEdit, EditorMode,
    EditorSession, EngineError, ExportContext, ExportLossReport, ExportOptions, FormatId,
    FormatPainterState, ImportOptions, ImportWarning, MAX_MAIL_MERGE_PREVIEW_WINDOW,
    MailMergeDataset, MailMergePreviewData, MarkupFilter, MarkupViewMode, OoxmlElement,
    OoxmlPackage, PackageKind, Path, PathBuf, PrivacyAuditReport, PrivacyScrubOptions,
    PrivacyScrubReport, RevisionChangeId, SandboxPolicy, SandboxedImportResult, SecretCredential,
    SessionMailMergeState, StoryScope, TrackedAuthoringConfig, TransactionOptions, VersionDocKey,
    VersionStore, ViewTransition, canonicalize_version_target_path, find_element_in_part,
    find_element_opt_index, infer_save_format_from_path, inspect_format_export_loss,
    is_native_editable_format, project_paragraph_for_markup_mode, project_paragraph_text_in_part,
    project_paragraph_text_opt_index, read_document_protection, read_mail_merge_settings,
    read_tracking_settings, resolve_extension_hint, store_audit_privacy_metadata,
    store_scrub_privacy_metadata,
};

impl EditorSession {
    pub(crate) fn clear_stale_review_ids(&mut self) {
        if let Some(active_change) = self.active_change_id {
            let keep = rocx_review::RevisionInventory::scan(self.store.package())
                .is_ok_and(|inv| inv.group(active_change).is_some());
            if !keep {
                self.active_change_id = None;
            }
        }
        if let Some(active_comment) = self.active_comment_id.as_deref() {
            let keep = rocx_store::list_comments(self.store.package())
                .iter()
                .any(|c| c.id == active_comment);
            if !keep {
                self.active_comment_id = None;
            }
        }
    }

    pub(crate) fn normalize_selection_after_mutation(&mut self) {
        let current_story = self.selection.story().clone();
        if self.normalize_selection_in_story(&current_story).is_ok() {
            return;
        }
        let _ = self.set_story_and_collapse(StoryScope::Body);
    }

    /// Returns the active reviewer identity attached to newly authored tracked changes and comments.
    #[must_use]
    pub const fn author(&self) -> &AuthorIdentity {
        &self.author
    }

    /// Replaces the active reviewer identity used for tracked authoring and comments.
    pub fn set_author(&mut self, author: AuthorIdentity) {
        self.author = author;
    }

    /// Returns the optional deterministic ISO-8601 UTC timestamp override.
    #[must_use]
    pub fn date_override(&self) -> Option<&str> {
        self.date_override.as_deref()
    }

    /// Sets or clears the optional deterministic ISO-8601 UTC timestamp override.
    pub fn set_date_override(&mut self, date_override: Option<String>) {
        self.date_override = date_override;
    }

    /// Builds a [`TrackedAuthoringConfig`] from the session's active author and date override.
    #[must_use]
    pub fn authoring_config(&self) -> TrackedAuthoringConfig {
        TrackedAuthoringConfig {
            author: self.author.clone(),
            date_override: self.date_override.clone(),
        }
    }

    pub(crate) fn is_tracked_authoring(&self) -> bool {
        let tracking = read_tracking_settings(self.store.package());
        tracking.track_revisions || tracking.restricted_to_tracked_changes
    }

    /// Returns `true` when session-local Viewing mode is enabled.
    #[must_use]
    pub const fn is_viewing_mode(&self) -> bool {
        self.viewing_mode
    }

    /// Sets session-local Viewing mode, clearing transient authoring state when entering Viewing.
    pub fn set_viewing_mode(&mut self, viewing: bool) {
        self.viewing_mode = viewing;
        if viewing {
            self.format_painter = FormatPainterState::default();
            self.clear_pending_run_formatting();
        }
    }

    /// Computes the effective [`EditorMode`] from session Viewing mode, document protection, and tracking.
    #[must_use]
    pub fn editor_mode(&self) -> EditorMode {
        let prot = read_document_protection(self.store.package());
        if self.viewing_mode
            || (prot.enforced
                && matches!(
                    prot.edit,
                    DocumentProtectionEdit::ReadOnly | DocumentProtectionEdit::Comments
                ))
        {
            EditorMode::Viewing
        } else if self.is_tracked_authoring() {
            EditorMode::Reviewing
        } else {
            EditorMode::Editing
        }
    }

    pub(crate) fn tracked_authoring_config_opt(&self) -> Option<TrackedAuthoringConfig> {
        self.is_tracked_authoring().then(|| self.authoring_config())
    }

    /// Returns the active layout and selection [`MarkupViewMode`].
    #[must_use]
    pub const fn markup_mode(&self) -> MarkupViewMode {
        self.markup_mode
    }

    /// Updates [`Self::markup_mode`], remaps selection and redaction coordinates cleanly, and invalidates layout.
    pub fn set_markup_mode(&mut self, mode: MarkupViewMode) {
        if self.markup_mode == mode {
            return;
        }
        let old_mode = self.markup_mode;
        let filter = self.markup_filter.clone();
        self.remap_selection_between_views(old_mode, &filter, mode, &filter);
        self.remap_redaction_marks_between_views(ViewTransition {
            from_mode: old_mode,
            from_filter: &filter,
            to_mode: mode,
            to_filter: &filter,
        });
        self.markup_mode = mode;
        let story = self.selection.story().clone();
        let _ = self.normalize_selection_in_story(&story);
        self.layout = None;
        self.layout_dirty = true;
        self.pending_layout_change = None;
    }

    /// Returns the active [`MarkupFilter`] governing reviewer visibility in layout and projections.
    #[must_use]
    pub const fn markup_filter(&self) -> &MarkupFilter {
        &self.markup_filter
    }

    /// Updates [`Self::markup_filter`], remaps selection and redaction coordinates cleanly, and invalidates layout.
    pub fn set_markup_filter(&mut self, filter: MarkupFilter) {
        if self.markup_filter == filter {
            return;
        }
        let mode = self.markup_mode;
        let old_filter = std::mem::replace(&mut self.markup_filter, filter);
        let new_filter = self.markup_filter.clone();
        self.remap_selection_between_views(mode, &old_filter, mode, &new_filter);
        self.remap_redaction_marks_between_views(ViewTransition {
            from_mode: mode,
            from_filter: &old_filter,
            to_mode: mode,
            to_filter: &new_filter,
        });
        let story = self.selection.story().clone();
        let _ = self.normalize_selection_in_story(&story);
        self.layout = None;
        self.layout_dirty = true;
        self.pending_layout_change = None;
    }

    /// Returns the currently highlighted revision group identifier, if any.
    #[must_use]
    pub const fn active_change_id(&self) -> Option<RevisionChangeId> {
        self.active_change_id
    }

    /// Updates the currently highlighted revision group identifier.
    pub fn set_active_change_id(&mut self, id: Option<RevisionChangeId>) {
        self.active_change_id = id;
    }

    /// Returns the currently focused comment identifier, if any.
    #[must_use]
    pub fn active_comment_id(&self) -> Option<&str> {
        self.active_comment_id.as_deref()
    }

    /// Updates the currently focused comment identifier.
    pub fn set_active_comment_id(&mut self, id: Option<String>) {
        self.active_comment_id = id;
    }

    /// Returns `true` when the Reviewing Changes pane is open.
    #[must_use]
    pub const fn reviewing_pane_open(&self) -> bool {
        self.reviewing_pane_open
    }

    /// Sets whether the Reviewing Changes pane is open.
    pub fn set_reviewing_pane_open(&mut self, open: bool) {
        self.reviewing_pane_open = open;
    }

    /// Returns `true` when the Comments pane is open.
    #[must_use]
    pub const fn comments_pane_open(&self) -> bool {
        self.comments_pane_open
    }

    /// Sets whether the Comments pane is open.
    pub fn set_comments_pane_open(&mut self, open: bool) {
        self.comments_pane_open = open;
    }

    /// Returns `true` when the Version History pane is open.
    #[must_use]
    pub const fn version_history_pane_open(&self) -> bool {
        self.version_history_pane_open
    }

    /// Sets whether the Version History pane is open.
    pub fn set_version_history_pane_open(&mut self, open: bool) {
        self.version_history_pane_open = open;
    }

    /// Returns `true` when the Redaction pane is open.
    #[must_use]
    pub const fn redaction_pane_open(&self) -> bool {
        self.redaction_pane_open
    }

    /// Sets whether the Redaction pane is open.
    pub fn set_redaction_pane_open(&mut self, open: bool) {
        self.redaction_pane_open = open;
    }

    /// Returns the configured [`VersionStore`] handle, if any.
    #[must_use]
    pub fn version_store(&self) -> Option<&Arc<VersionStore>> {
        self.version_store.as_ref()
    }

    /// Configures or clears the local [`VersionStore`] handle used for auto-save snapshots.
    pub fn set_version_store(&mut self, store: Option<Arc<VersionStore>>) {
        self.version_store = store;
    }

    /// Returns the most recent non-fatal versioning warning captured during `save_to_path`, if any.
    #[must_use]
    pub fn last_versioning_warning(&self) -> Option<&str> {
        self.last_versioning_warning.as_deref()
    }

    /// Derives the deterministic [`VersionDocKey`] from the bound canonical path or session ID fallback.
    pub fn version_doc_key(&self) -> Result<VersionDocKey, CommandError> {
        if let Some(path) = self.lifecycle.source_path.as_deref()
            && let Some(canon) = canonicalize_version_target_path(path)
        {
            return VersionDocKey::from_canonical_path(&canon).map_err(CommandError::from);
        }
        VersionDocKey::from_stable_id(self.document_id.as_str()).map_err(CommandError::from)
    }

    /// Returns the pending compared [`OoxmlPackage`] queued for host new-window handoff, if any.
    #[must_use]
    pub const fn pending_compare_package(&self) -> Option<&OoxmlPackage> {
        self.pending_compare_package.as_ref()
    }

    /// Stages or clears a compared [`OoxmlPackage`] for host new-window handoff.
    pub fn set_pending_compare_package(&mut self, package: Option<OoxmlPackage>) {
        self.pending_compare_package = package;
    }

    /// Takes ownership of any pending compared [`OoxmlPackage`] queued for host handoff.
    pub fn take_pending_compare_package(&mut self) -> Option<OoxmlPackage> {
        self.pending_compare_package.take()
    }

    /// Projects plain UTF-8 paragraph text aligned 1:1 with the active `(markup_mode, markup_filter)`
    /// and enclosing `<w:del>` / `<w:moveFrom>` block revision state.
    #[must_use]
    pub fn project_paragraph_text(&self, paragraph: &OoxmlElement) -> String {
        let pkg = self.store.package();
        if let Some((part, index)) = self.story_part_and_index(self.selection.story())
            && find_element_opt_index(part, index, paragraph.id).is_some()
        {
            return project_paragraph_text_opt_index(
                part,
                index,
                paragraph,
                self.markup_mode,
                &self.markup_filter,
            );
        }
        for part in pkg.parts().values() {
            if find_element_in_part(part, paragraph.id).is_some() {
                return project_paragraph_text_in_part(
                    part,
                    paragraph,
                    self.markup_mode,
                    &self.markup_filter,
                );
            }
        }
        project_paragraph_for_markup_mode(paragraph, self.markup_mode, &self.markup_filter).text
    }

    /// Saves the active package atomically to `path`, binds lifecycle metadata, and records a
    /// deduplicated auto-save snapshot when [`Self::version_store`] is configured.
    ///
    /// Versioning errors (such as `LockHeld` or `QuotaExceeded`) are recorded non-fatally and
    /// never fail saving or embed custom parts into the user `.docx`.
    /// Saves the current document to `path` inferring format from extension (`.dotx`, `.md`,
    /// `.odt`, `.fodt`, `.hwpx`, or `.docx`).
    pub fn save_to_path(&mut self, path: &Path) -> Result<PathBuf, CommandError> {
        let fmt = infer_save_format_from_path(path);
        self.save_to_path_with_format(path, fmt, true)
    }

    /// Saves the current document to `path` while stripping `_xmlsignatures/*` digital signature
    /// parts from the exported package (for Community Save As on edited signed documents).
    pub fn save_to_path_stripping_signatures(
        &mut self,
        path: &Path,
    ) -> Result<PathBuf, CommandError> {
        let fmt = infer_save_format_from_path(path);
        Ok(self
            .save_to_path_with_format_detailed_inner(path, fmt, true, true)?
            .path)
    }

    /// Infers a built-in [`FormatId`] from `path`'s file extension (`.docx`, `.dotx`, `.docm`,
    /// `.dotm`, `.md`, `.markdown`, `.odt`, `.fodt`, `.hwpx`, `.pdf`, `.rtf`, `.txt`, `.html`,
    /// `.htm`, or `.epub`).
    #[must_use]
    pub fn infer_format_from_path(path: &Path) -> Option<FormatId> {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase)?;
        match ext.as_str() {
            "docx" => Some(FormatId::Docx),
            "dotx" => Some(FormatId::Dotx),
            "docm" => Some(FormatId::Docm),
            "dotm" => Some(FormatId::Dotm),
            "doc" => Some(FormatId::Doc),
            "md" | "markdown" => Some(FormatId::Markdown),
            "odt" => Some(FormatId::Odt),
            "fodt" => Some(FormatId::Fodt),
            "hwpx" => Some(FormatId::Hwpx),
            "pdf" => Some(FormatId::Pdf),
            "rtf" => Some(FormatId::Rtf),
            "txt" => Some(FormatId::PlainText),
            "html" | "htm" => Some(FormatId::Html),
            "epub" => Some(FormatId::Epub),
            "wpd" | "wp" | "wp5" | "wp6" => Some(FormatId::Wpd),
            _ => None,
        }
    }

    /// Opens `path` inside [`Self::sandbox`], importing all built-in formats inside an isolated
    /// worker process using [`SandboxPolicy::standard()`].
    pub fn open_file(&mut self, path: &Path) -> Result<Vec<ImportWarning>, CommandError> {
        self.open_file_with_policy(path, &SandboxPolicy::standard())
    }

    /// Opens `path` inside [`Self::sandbox`] under an explicit [`SandboxPolicy`].
    pub fn open_file_with_policy(
        &mut self,
        path: &Path,
        policy: &SandboxPolicy,
    ) -> Result<Vec<ImportWarning>, CommandError> {
        let resolved = self.sandbox.resolve_read_path(path)?;
        crate::sandbox::ensure_safe_read_leaf(path)?;
        let limits = self.resource_limits;
        let bytes = crate::sandbox::read_bounded_regular_file(&resolved, limits.max_package_bytes)?;
        let ext = resolved.extension().and_then(|s| s.to_str());
        let fmt = self
            .format_registry
            .detect_format(&bytes, ext, None)
            .ok_or_else(|| {
                CommandError::BadRequest(format!(
                    "unable to recognize document format for `{}`",
                    resolved.display()
                ))
            })?;
        let sandboxed = self.import_via_sandbox_or_custom(
            &fmt,
            &bytes,
            &ImportOptions {
                limits,
                source_path: Some(resolved.clone()),
                ..ImportOptions::default()
            },
            policy,
        )?;
        let display_name = resolved
            .file_name()
            .and_then(|s| s.to_str())
            .map(ToOwned::to_owned);
        self.finish_sandboxed_open(fmt, sandboxed, Some(resolved), display_name)
    }

    /// Imports `bytes` inside [`Self::sandbox`] using [`SandboxPolicy::standard()`] without
    /// binding a filesystem `source_path` (for Android SAF content URIs or memory buffers).
    pub fn open_bytes(
        &mut self,
        bytes: &[u8],
        display_name: Option<&str>,
        extension_hint: Option<&str>,
    ) -> Result<Vec<ImportWarning>, CommandError> {
        self.open_bytes_with_policy(
            bytes,
            display_name,
            extension_hint,
            &SandboxPolicy::standard(),
        )
    }

    /// Imports `bytes` inside [`Self::sandbox`] under an explicit [`SandboxPolicy`] without
    /// binding a filesystem `source_path`.
    pub fn open_bytes_with_policy(
        &mut self,
        bytes: &[u8],
        display_name: Option<&str>,
        extension_hint: Option<&str>,
        policy: &SandboxPolicy,
    ) -> Result<Vec<ImportWarning>, CommandError> {
        self.open_bytes_with_policy_and_password(bytes, display_name, extension_hint, policy, None)
    }

    /// Imports `bytes` inside [`Self::sandbox`] with an optional decryption credential.
    pub fn open_bytes_with_password(
        &mut self,
        bytes: &[u8],
        display_name: Option<&str>,
        extension_hint: Option<&str>,
        password: Option<SecretCredential>,
    ) -> Result<Vec<ImportWarning>, CommandError> {
        self.open_bytes_with_policy_and_password(
            bytes,
            display_name,
            extension_hint,
            &SandboxPolicy::standard(),
            password,
        )
    }

    pub(super) fn open_bytes_with_policy_and_password(
        &mut self,
        bytes: &[u8],
        display_name: Option<&str>,
        extension_hint: Option<&str>,
        policy: &SandboxPolicy,
        password: Option<SecretCredential>,
    ) -> Result<Vec<ImportWarning>, CommandError> {
        let limits = self.resource_limits;
        if bytes.len() > limits.max_package_bytes {
            return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
                format!(
                    "document payload ({} bytes) exceeds {} byte limit",
                    bytes.len(),
                    limits.max_package_bytes
                ),
            )));
        }
        let ext = resolve_extension_hint(extension_hint, display_name);
        let fmt = self
            .format_registry
            .detect_format(bytes, ext, None)
            .ok_or_else(|| {
                let label = display_name.unwrap_or("<bytes>");
                CommandError::BadRequest(format!(
                    "unable to recognize document format for `{label}`"
                ))
            })?;
        let sandboxed = self.import_via_sandbox_or_custom(
            &fmt,
            bytes,
            &ImportOptions {
                limits,
                source_path: None,
                password,
                security_providers: Some(self.security_providers.clone()),
                ..ImportOptions::default()
            },
            policy,
        )?;
        let owned_name = display_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        self.finish_sandboxed_open(fmt, sandboxed, None, owned_name)
    }

    pub(super) fn finish_sandboxed_open(
        &mut self,
        fmt: FormatId,
        sandboxed: SandboxedImportResult,
        candidate_source_path: Option<PathBuf>,
        candidate_display_name: Option<String>,
    ) -> Result<Vec<ImportWarning>, CommandError> {
        let predecoded = Arc::clone(&sandboxed.predecoded_media);
        let preprobed = Arc::clone(&sandboxed.preprobed_media);
        let embedded_fonts = sandboxed.validated_embedded_fonts;
        let outcome = sandboxed.import;
        let converted_dotx_to_doc = matches!(fmt, FormatId::Dotx | FormatId::Dotm)
            && outcome.package.package_kind() == PackageKind::Document;
        let opened_format = if converted_dotx_to_doc {
            FormatId::Docx
        } else {
            fmt
        };
        let lossy = !is_native_editable_format(&opened_format)
            || (outcome.lossy_source
                && matches!(
                    opened_format,
                    FormatId::Docx | FormatId::Dotx | FormatId::Docm | FormatId::Dotm
                ));
        let source_path = if !lossy && !converted_dotx_to_doc {
            candidate_source_path
        } else {
            None
        };
        let display_name = if converted_dotx_to_doc {
            None
        } else {
            candidate_display_name
        };
        let warnings = outcome.warnings.clone();
        self.replace_loaded_document(
            outcome.package,
            source_path,
            display_name,
            opened_format,
            lossy,
            outcome.warnings,
        )?;
        if !matches!(self.lifecycle.opened_format, FormatId::Custom(_)) {
            self.install_sandboxed_media_and_fonts(predecoded, preprobed, &embedded_fonts);
        }
        Ok(warnings)
    }

    /// Non-destructively exports the active package to `path` using `fmt` inside [`Self::sandbox`].
    pub fn export_to_path_with_format(
        &mut self,
        path: &Path,
        fmt: FormatId,
    ) -> Result<PathBuf, CommandError> {
        Ok(self.export_to_path_with_format_bytes(path, fmt)?.0)
    }

    /// Non-destructively exports the active package to an in-memory byte buffer using `fmt`,
    /// enforcing [`SessionPolicy::is_export_format_blocked`] and [`SessionPolicy::require_audit_logging`].
    pub fn export_to_bytes(&mut self, fmt: FormatId) -> Result<Vec<u8>, CommandError> {
        Ok(self.export_to_bytes_with_diagnostics(fmt)?.0)
    }

    pub(super) fn export_to_bytes_with_diagnostics(
        &mut self,
        fmt: FormatId,
    ) -> Result<(Vec<u8>, usize, rocx_contracts::FidelityDiagnostics), CommandError> {
        if self.policy.is_export_format_blocked(fmt.as_str()) {
            self.emit_audit_event(AuditEventKind::PolicyBlockedCommand, fmt.as_str());
            return Err(CommandError::Engine(EngineError::SecurityViolation(
                format!("export format `{}` blocked by session policy", fmt.as_str()),
            )));
        }
        let layout_snapshot = if fmt == FormatId::Pdf {
            Some(self.ensure_print_layout_arc()?)
        } else {
            None
        };
        let page_count = layout_snapshot.as_ref().map_or(0, |l| l.pages.len());
        let artifact = {
            let registry = self.format_registry_arc();
            let ctx = ExportContext {
                package: self.store.package(),
                layout: layout_snapshot.as_deref(),
                fonts: Some(self.fonts()),
            };
            let export_opts = ExportOptions {
                security_providers: Some(self.security_providers.clone()),
                ..ExportOptions::default()
            };
            registry.export_bytes(&fmt, &ctx, &export_opts)?
        };
        if self.policy.require_audit_logging {
            self.emit_audit_event(AuditEventKind::DocumentExported, fmt.as_str());
        }
        Ok((artifact.bytes, page_count, artifact.diagnostics))
    }

    pub(crate) fn mail_merge_state(&self) -> &SessionMailMergeState {
        &self.mail_merge
    }

    pub(crate) fn set_mail_merge_dataset(
        &mut self,
        dataset: MailMergeDataset,
        source_path: Option<String>,
    ) {
        let kind = dataset.source_kind;
        let first_idx = (!dataset.rows.is_empty()).then_some(0);
        self.mail_merge.dataset = Some(Arc::new(dataset));
        self.mail_merge.source_path = source_path;
        self.mail_merge.source_kind = Some(kind);
        self.mail_merge.preview_record = first_idx;
        self.refresh_mail_merge_preview_cache();
    }

    pub(crate) fn clear_mail_merge_dataset(&mut self) {
        self.mail_merge = SessionMailMergeState::default();
        self.layout_dirty = true;
        self.layout = None;
    }

    pub(crate) fn set_mail_merge_preview_record(
        &mut self,
        record_index: Option<usize>,
    ) -> Result<(), CommandError> {
        if let Some(idx) = record_index {
            let len = self
                .mail_merge
                .dataset
                .as_ref()
                .map_or(0, |ds| ds.rows.len());
            if idx >= len {
                return Err(CommandError::BadRequest(format!(
                    "mail merge preview recordIndex {idx} out of bounds (rowCount={len})"
                )));
            }
        }
        self.mail_merge.preview_record = record_index;
        self.refresh_mail_merge_preview_cache();
        Ok(())
    }

    pub(crate) fn refresh_mail_merge_preview_cache(&mut self) {
        let next = match (&self.mail_merge.dataset, self.mail_merge.preview_record) {
            (Some(ds), Some(idx)) if idx < ds.rows.len() => {
                let field_map = read_mail_merge_settings(self.store.package())
                    .map(|s| s.field_maps().to_vec())
                    .unwrap_or_default();
                let rec_num = u32::try_from(idx.saturating_add(1)).unwrap_or(u32::MAX);
                Some(MailMergePreviewData {
                    record_number: rec_num,
                    merge_seq: rec_num,
                    records: ds.preview_window(idx, MAX_MAIL_MERGE_PREVIEW_WINDOW),
                    field_map,
                })
            }
            _ => None,
        };
        if self.mail_merge.preview_cache != next {
            self.mail_merge.preview_cache = next;
            self.layout_dirty = true;
            self.layout = None;
        }
    }

    pub(crate) fn export_package_to_pdf_bytes(
        &self,
        pkg: &OoxmlPackage,
    ) -> Result<Vec<u8>, CommandError> {
        if self.policy.is_export_format_blocked(FormatId::Pdf.as_str()) {
            self.emit_audit_event(AuditEventKind::PolicyBlockedCommand, FormatId::Pdf.as_str());
            return Err(CommandError::Engine(EngineError::SecurityViolation(
                "export format `pdf` blocked by session policy".to_owned(),
            )));
        }
        let registry = self.format_registry_arc();
        let ctx = ExportContext {
            package: pkg,
            layout: None,
            fonts: Some(self.fonts()),
        };
        let export_opts = ExportOptions {
            security_providers: Some(self.security_providers.clone()),
            ..ExportOptions::default()
        };
        let artifact = registry.export_bytes(&FormatId::Pdf, &ctx, &export_opts)?;
        if self.policy.require_audit_logging {
            self.emit_audit_event(AuditEventKind::DocumentExported, FormatId::Pdf.as_str());
        }
        Ok(artifact.bytes)
    }

    pub(crate) fn export_to_path_with_format_bytes(
        &mut self,
        path: &Path,
        fmt: FormatId,
    ) -> Result<(PathBuf, usize), CommandError> {
        let (written, bytes, _, _) =
            self.export_to_path_with_format_diagnostics(path, fmt, true)?;
        Ok((written, bytes))
    }

    pub(crate) fn export_to_path_with_format_diagnostics(
        &mut self,
        path: &Path,
        fmt: FormatId,
        replace: bool,
    ) -> Result<(PathBuf, usize, usize, rocx_contracts::FidelityDiagnostics), CommandError> {
        let _ = self.sandbox.resolve_write_path(path)?;
        let (bytes, page_count, diagnostics) = self.export_to_bytes_with_diagnostics(fmt)?;
        let written_path =
            crate::sandbox::write_atomic_bytes_with_replace(&self.sandbox, path, &bytes, replace)?;
        Ok((written_path, bytes.len(), page_count, diagnostics))
    }

    /// Inspects pre-export feature compatibility loss for `format` without mutating the document.
    #[must_use]
    pub fn inspect_export_loss(&self, format: &FormatId) -> ExportLossReport {
        inspect_format_export_loss(self.store.package(), format)
    }

    /// Audits identifying metadata, comments, revisions, RSIDs, printer settings, and image EXIF/tEXt.
    #[must_use]
    pub fn audit_privacy_metadata(&self) -> PrivacyAuditReport {
        store_audit_privacy_metadata(self.store.package())
    }

    /// Writes a sanitized DOCX without saving or modifying the active session.
    pub fn export_clean_copy(
        &mut self,
        path: &Path,
        options: &PrivacyScrubOptions,
    ) -> Result<PathBuf, CommandError> {
        let target = self.sandbox.resolve_write_path(path)?;
        if !target
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("docx"))
            || target.try_exists().unwrap_or(true)
            || self.lifecycle.source_path.as_deref() == Some(target.as_path())
        {
            return Err(CommandError::BadRequest(
                "Choose a new DOCX filename.".into(),
            ));
        }
        let fmt = FormatId::Docx;
        if self.policy.is_export_format_blocked(fmt.as_str())
            || !self
                .can_execute(&rocx_contracts::CommandId::new("privacy.stripMetadata")?)
                .enabled
        {
            self.emit_audit_event(AuditEventKind::PolicyBlockedCommand, fmt.as_str());
            return Err(CommandError::Engine(EngineError::SecurityViolation(
                "Clean copy unavailable".into(),
            )));
        }
        let mut package = self.package().clone();
        rocx_store::apply_scrub_privacy_metadata(&mut package, options)?;
        let ctx = ExportContext {
            package: &package,
            layout: None,
            fonts: Some(self.fonts()),
        };
        let opts = ExportOptions {
            security_providers: Some(self.security_providers.clone()),
            strip_digital_signatures: true,
            ..ExportOptions::default()
        };
        let bytes = self
            .format_registry_arc()
            .export_bytes(&fmt, &ctx, &opts)?
            .bytes;
        let written =
            crate::sandbox::write_atomic_bytes_with_replace(&self.sandbox, &target, &bytes, false)?;
        if self.policy.require_audit_logging {
            self.emit_audit_event(AuditEventKind::DocumentExported, fmt.as_str());
        }
        Ok(written)
    }

    /// Atomically scrubs selected privacy metadata categories inside an undoable package transaction.
    pub fn scrub_privacy_metadata(
        &mut self,
        opts: &PrivacyScrubOptions,
        tx_opts: TransactionOptions,
    ) -> Result<PrivacyScrubReport, CommandError> {
        let before_master = self.master_expansion.clone();
        let records_history = tx_opts.records_history;
        let history_group = tx_opts.history_group;
        let rev_before = self.store.revision();
        let report = store_scrub_privacy_metadata(&mut self.store, opts, tx_opts)?;
        self.sync_ime_after_store_mutation(None);
        if self.store.revision() != rev_before {
            self.record_master_history_step(
                before_master,
                None,
                records_history,
                history_group,
                true,
                true,
            );
            self.refresh_summary_and_layout(None);
            self.normalize_selection_after_mutation();
            self.clear_stale_review_ids();
            self.lifecycle.dirty = self.store.revision() != self.lifecycle.saved_revision;
            if self.lifecycle.dirty {
                self.notify_recovery_if_dirty();
            }
        }
        Ok(report)
    }
}
