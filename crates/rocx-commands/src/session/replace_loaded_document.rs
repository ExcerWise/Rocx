use super::{
    Arc, AssertUnwindSafe, AuditEvent, AuditEventKind, AuditSink, CachedStyleCascade,
    CanExecuteState, CaretPosition, ClipboardPayload, CommandError, CommandId, CommandOutcome,
    CommandRequest, CompatibilityProfile, DiscoveryMode, DocumentId, DocumentLifecycleState,
    DocumentSelection, EditorSession, EngineError, FontVariationCoord, FormatId,
    FormatPainterState, FormatRegistry, ImeCompositionState, ImportOptions, ImportWarning, Locale,
    MarkdownSaveInspection, MasterExpansionState, MediaProbeMap, NodeId, OdtSaveInspection,
    OnceLock, OoxmlPackage, OoxmlProperty, OpenTypeFeatureSettings, OrderedSelection, Path,
    PathBuf, PathSandbox, PredecodedMediaCache, RevisionId, SandboxPolicy, SandboxedImportResult,
    SelectionMark, SessionMailMergeState, SessionMutationBackup, SessionPolicy, SessionQueryCache,
    StoreRejection, StoryScope, StyleCascade, TextDirection, ThemeCatalog, TreeDocOp,
    TreePackageStore, builtin_registry, capture_body_top_blocks, catch_unwind,
    compute_package_text_summary_with_method, extract_display_name, format_panic_payload,
    inspect_markdown_save_loss, inspect_odt_save_loss, opt_arc_ptr_eq,
    reconcile_master_expansion_after_body_edit, settings_part_id, styles_part_id, theme_part_root,
};

impl EditorSession {
    pub(crate) fn import_via_sandbox_or_custom(
        &self,
        format: &FormatId,
        bytes: &[u8],
        opts: &ImportOptions,
        policy: &SandboxPolicy,
    ) -> Result<SandboxedImportResult, CommandError> {
        let mut effective_bytes: Option<Vec<u8>> = None;
        let mut effective_opts = opts.clone();
        if effective_opts.security_providers.is_none() {
            effective_opts.security_providers = Some(self.security_providers.clone());
        }

        let crypto = self.security_providers.crypto();
        if crypto.is_supported() && crypto.is_encrypted_container(bytes) {
            let credential = effective_opts.password.as_ref().ok_or_else(|| {
                CommandError::Engine(EngineError::SecurityViolation(
                    "password required to decrypt encrypted document".to_owned(),
                ))
            })?;
            let decrypted = crypto.decrypt_package(bytes, credential, &effective_opts.limits)?;
            if decrypted.len() > effective_opts.limits.max_package_bytes {
                return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
                    format!(
                        "decrypted package ({} bytes) exceeds {} byte limit",
                        decrypted.len(),
                        effective_opts.limits.max_package_bytes
                    ),
                )));
            }
            effective_bytes = Some(decrypted);
            effective_opts.password = None;
        }

        let payload = effective_bytes.as_deref().unwrap_or(bytes);
        if matches!(format, FormatId::Custom(_)) {
            let import = self
                .format_registry
                .import_bytes(format, payload, &effective_opts)?;
            return Ok(SandboxedImportResult {
                import,
                predecoded_media: Arc::new(PredecodedMediaCache::new()),
                preprobed_media: Arc::new(MediaProbeMap::new()),
                validated_embedded_fonts: std::collections::BTreeMap::new(),
            });
        }
        self.sandbox_loader
            .import_bytes(format.clone(), payload, &effective_opts, policy)
            .map_err(CommandError::from)
    }

    /// Returns the document lifecycle state.
    #[must_use]
    pub const fn lifecycle(&self) -> &DocumentLifecycleState {
        &self.lifecycle
    }

    /// Returns a mutable reference to the document lifecycle state.
    pub fn lifecycle_mut(&mut self) -> &mut DocumentLifecycleState {
        &mut self.lifecycle
    }

    /// Returns `true` when `Save` must prompt for `Save As`.
    #[must_use]
    pub fn requires_save_as(&self) -> bool {
        self.lifecycle.requires_save_as()
    }

    /// Scans the active package for styles and formatting that saving as Markdown will strip.
    #[must_use]
    pub fn inspect_markdown_save_loss(&self) -> MarkdownSaveInspection {
        inspect_markdown_save_loss(self.store.package())
    }

    /// Scans the active package for OOXML features that saving as OpenDocument Text will strip or degrade.
    #[must_use]
    pub fn inspect_odt_save_loss(&self) -> OdtSaveInspection {
        inspect_odt_save_loss(self.store.package())
    }

    /// Returns the IME composition state.
    #[must_use]
    pub const fn ime(&self) -> &ImeCompositionState {
        &self.ime
    }

    /// Returns the Format Painter state.
    #[must_use]
    pub const fn format_painter(&self) -> &FormatPainterState {
        &self.format_painter
    }

    /// Returns the most recent clipboard payload copied or cut in this session, if any.
    #[must_use]
    pub fn last_clipboard(&self) -> Option<&ClipboardPayload> {
        self.last_clipboard.as_deref()
    }

    /// Stores `payload` as the session-local fallback clipboard (`None` clears it).
    pub fn set_last_clipboard(&mut self, payload: Option<ClipboardPayload>) {
        self.last_clipboard = payload.map(Arc::new);
    }

    /// Returns a mutable reference to the Format Painter state.
    pub fn format_painter_mut(&mut self) -> &mut FormatPainterState {
        &mut self.format_painter
    }

    /// Returns the session's crash-recovery [`DocumentId`].
    #[must_use]
    pub const fn document_id(&self) -> &DocumentId {
        &self.document_id
    }

    /// Returns the active sibling original-backup path if one was created when no
    /// background recovery directory was configured.
    #[must_use]
    pub fn sibling_original_backup_path(&self) -> Option<&Path> {
        self.sibling_original_backup.as_deref()
    }

    pub(crate) fn set_original_source_bytes(&mut self, bytes: Vec<u8>, format: FormatId) {
        self.original_source_bytes = Some((bytes, format));
        self.original_preserved_for_edit = false;
        if self.recovery.is_some() && self.lifecycle.source_path.is_some() {
            self.ensure_original_backup_on_edit();
        }
    }

    /// Returns the active UI [`Locale`].
    #[must_use]
    pub const fn locale(&self) -> Locale {
        self.locale
    }

    /// Updates the active UI [`Locale`] and resets any manual direction override.
    pub fn set_locale(&mut self, locale: Locale) {
        self.locale = locale;
        self.direction_override = None;
    }

    /// Returns the active UI text direction (including any explicit `view.direction` override).
    #[must_use]
    pub fn direction(&self) -> TextDirection {
        match self.direction_override {
            Some(dir) => dir,
            None => rocx_i18n::catalog(self.locale).effective_direction(),
        }
    }

    /// Sets or clears an explicit UI chrome [`TextDirection`] override (`None` follows locale).
    pub fn set_direction_override(&mut self, direction: Option<TextDirection>) {
        self.direction_override = direction;
    }

    /// Returns the explicit UI chrome [`TextDirection`] override (`None` follows active locale).
    #[must_use]
    pub const fn direction_override(&self) -> Option<TextDirection> {
        self.direction_override
    }

    /// Returns the active [`PathSandbox`] policy controlling filesystem reads and writes.
    #[must_use]
    pub const fn sandbox(&self) -> &PathSandbox {
        &self.sandbox
    }

    /// Replaces the active [`PathSandbox`] policy for subsequent filesystem commands.
    pub fn set_sandbox(&mut self, sandbox: PathSandbox) {
        self.sandbox = sandbox;
    }

    /// Returns the active [`SessionPolicy`] controlling command and feature locks.
    #[must_use]
    pub const fn policy(&self) -> &SessionPolicy {
        &self.policy
    }

    /// Replaces the active [`SessionPolicy`] for this session and syncs managed compliance locks.
    pub fn set_policy(&mut self, policy: SessionPolicy) {
        let lock = policy.lock_managed_compliance;
        self.policy = policy;
        self.proof_mut().set_managed_compliance_locked(lock);
    }

    /// Records a `compliance_pack_changed` audit event (non-secret pack metadata only).
    /// Fails closed when [`SessionPolicy::require_audit_logging`] is active and no durable sink confirms it.
    pub(crate) fn record_compliance_audit_event(&self, detail: String) -> Result<(), CommandError> {
        let kind = AuditEventKind::Custom("compliance_pack_changed".to_owned());
        if !self.policy.require_audit_logging {
            self.emit_audit_event(kind, detail);
            return Ok(());
        }
        let failed = || {
            CommandError::Engine(EngineError::SecurityViolation(
                "required compliance audit could not be recorded".to_owned(),
            ))
        };
        self.audit_sink
            .as_ref()
            .ok_or_else(failed)?
            .record_required(&AuditEvent {
                kind,
                document_id: self.document_id.as_str().to_owned(),
                detail,
            })
            .map_err(|_| failed())
    }

    /// Attaches or clears an [`AuditSink`] for this session.
    pub fn set_audit_sink(&mut self, sink: Option<Arc<dyn AuditSink>>) {
        self.audit_sink = sink;
    }

    /// Emits an [`AuditEvent`] to the configured [`AuditSink`], if any.
    pub fn emit_audit_event(&self, kind: AuditEventKind, detail: impl Into<String>) {
        if let Some(sink) = &self.audit_sink {
            sink.record(&AuditEvent {
                kind,
                document_id: self.document_id.as_str().to_owned(),
                detail: detail.into(),
            });
        }
    }

    fn audit_review_change(&self, id: &str, data: &serde_json::Value) -> Result<(), CommandError> {
        let (kind, fields): (_, &[&str]) = match id {
            "redact.applyToDocument" => (AuditEventKind::RedactionApplied, &["appliedCount"]),
            "privacy.stripMetadata" => (
                AuditEventKind::PrivacyScrubApplied,
                &[
                    "clearedCoreFields",
                    "clearedAppFields",
                    "removedCustomProperties",
                    "removedComments",
                    "resolvedRevisions",
                    "strippedRsids",
                    "removedPrinterSettings",
                    "scrubbedImages",
                    "removedPeople",
                ],
            ),
            _ => return Ok(()),
        };
        let detail = fields
            .iter()
            .map(|key| format!("{key}={}", data[*key].as_u64().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join(",");
        if !self.policy.require_audit_logging {
            self.emit_audit_event(kind, detail);
            return Ok(());
        }
        let failed = || {
            CommandError::Engine(EngineError::SecurityViolation(
                "required review audit could not be recorded".to_owned(),
            ))
        };
        self.audit_sink
            .as_ref()
            .ok_or_else(failed)?
            .record_required(&AuditEvent {
                kind,
                document_id: self.document_id.as_str().to_owned(),
                detail,
            })
            .map_err(|_| failed())
    }

    /// Queries [`CanExecuteState`] for `id` using the built-in [`crate::commands::CommandRegistry`].
    #[must_use]
    pub fn can_execute(&self, id: &CommandId) -> CanExecuteState {
        if self.policy.is_command_blocked(id.as_str()) {
            return CanExecuteState {
                enabled: false,
                active: false,
                reason_key: None,
                reason: "disabled by policy".to_owned(),
            };
        }
        builtin_registry().can_execute(self, id)
    }

    /// Dispatches `req` through the built-in [`crate::commands::CommandRegistry`] with atomic panic rollback.
    pub fn execute_command(&mut self, req: CommandRequest) -> Result<CommandOutcome, CommandError> {
        if self.policy.is_command_blocked(req.command.as_str()) {
            self.emit_audit_event(AuditEventKind::PolicyBlockedCommand, req.command.as_str());
            return Err(CommandError::Engine(EngineError::SecurityViolation(
                format!(
                    "command `{}` blocked by session policy",
                    req.command.as_str()
                ),
            )));
        }
        builtin_registry().execute(self, req)
    }

    /// Executes `f` inside a `catch_unwind` atomic rollback boundary restoring store, selection,
    /// IME, lifecycle, format painter, and layout flags on panic or error.
    pub fn run_protected_mutation<F>(
        &mut self,
        command: CommandId,
        f: F,
    ) -> Result<CommandOutcome, CommandError>
    where
        F: FnOnce(&mut Self) -> Result<(bool, serde_json::Value), CommandError>,
    {
        let label = format!("command `{command}`");
        let (changed, data) = self.run_protected_op(&label, |session| {
            let result = f(session)?;
            if result.0 {
                session.audit_review_change(command.as_str(), &result.1)?;
            }
            Ok(result)
        })?;
        Ok(CommandOutcome {
            command,
            revision: self.store.revision(),
            changed,
            data,
            snapshot: self.snapshot(),
        })
    }

    /// Executes `f` inside a `catch_unwind` atomic rollback boundary restoring full session state
    /// on panic or error, and marks lifecycle dirty / notifies AutoRecover on commit.
    pub(crate) fn run_protected_op<T, F>(&mut self, op_label: &str, f: F) -> Result<T, CommandError>
    where
        F: FnOnce(&mut Self) -> Result<T, CommandError>,
    {
        let backup = self.capture_mutation_backup();
        let prev_suppress = self.suppress_recovery_notify;
        self.suppress_recovery_notify = true;
        let result = rocx_recovery::with_suppressed_crash_notice(|| {
            catch_unwind(AssertUnwindSafe(|| f(self)))
        });
        self.suppress_recovery_notify = prev_suppress;

        match result {
            Err(panic_payload) => {
                self.restore_mutation_backup(backup);
                let msg = format_panic_payload(&panic_payload);
                Err(CommandError::InternalError(format!(
                    "{op_label} panicked and rolled back atomically: {msg}"
                )))
            }
            Ok(Err(err)) => {
                self.restore_mutation_backup(backup);
                Err(err)
            }
            Ok(Ok(value)) => {
                let rev = self.store.revision();
                if self.lifecycle.dirty || rev != self.lifecycle.saved_revision {
                    self.lifecycle.dirty = true;
                    self.notify_recovery_if_dirty();
                }
                Ok(value)
            }
        }
    }

    pub(super) fn capture_mutation_backup(&self) -> SessionMutationBackup {
        SessionMutationBackup {
            store: self.store.clone(),
            layout: self.layout.clone(),
            layout_revision: self.layout_revision,
            layout_dirty: self.layout_dirty,
            pending_layout_change: self.pending_layout_change.clone(),
            locale: self.locale,
            direction_override: self.direction_override,
            chrome_mode: self.chrome_mode,
            view_mode: self.view_mode,
            viewport_width_pt: self.viewport_width_pt,
            page_spread_mode: self.page_spread_mode,
            hide_whitespace: self.hide_whitespace,
            full_screen: self.full_screen,
            split_view_mode: self.split_view_mode,
            split_view_ratio: self.split_view_ratio,
            print_preview_grid: self.print_preview_grid,
            ui_theme_preference: self.ui_theme_preference,
            dark_canvas: self.dark_canvas,
            show_gridlines: self.show_gridlines,
            snap_to_grid: self.snap_to_grid,
            show_baseline_grid: self.show_baseline_grid,
            show_boundaries: self.show_boundaries,
            grid_config: self.grid_config,
            ui_scale: self.ui_scale,
            show_style_spotlight: self.show_style_spotlight,
            show_language_tags: self.show_language_tags,
            form_design_mode: self.form_design_mode,
            ribbon_collapsed: self.ribbon_collapsed,
            zoom: self.zoom,
            author: self.author.clone(),
            date_override: self.date_override.clone(),
            markup_mode: self.markup_mode,
            markup_filter: self.markup_filter.clone(),
            active_change_id: self.active_change_id,
            active_comment_id: self.active_comment_id.clone(),
            viewing_mode: self.viewing_mode,
            reviewing_pane_open: self.reviewing_pane_open,
            comments_pane_open: self.comments_pane_open,
            version_history_pane_open: self.version_history_pane_open,
            redaction_pane_open: self.redaction_pane_open,
            pending_compare_package: self.pending_compare_package.clone(),
            last_versioning_warning: self.last_versioning_warning.clone(),
            last_signature_warning: self.last_signature_warning.clone(),
            selection: self.selection.clone(),
            hf_context: self.hf_context,
            ime: self.ime.clone(),
            format_painter: self.format_painter.clone(),
            pending_run_props: self.pending_run_props.clone(),
            pending_run_opentype: self.pending_run_opentype,
            pending_run_variations: self.pending_run_variations.clone(),
            last_clipboard: self.last_clipboard.clone(),
            lifecycle: self.lifecycle.clone(),
            redaction_marks: self.redaction_marks.clone(),
            suspended_redaction_marks: self.suspended_redaction_marks.clone(),
            next_redaction_id: self.next_redaction_id,
            text_summary_rev: self.text_summary_rev,
            text_summary: self.text_summary,
            proof_custom_dict: self.proof.custom_dictionary().clone(),
            proof_ignored_words: self.proof.ignored_words().clone(),
            proof_rule_config: self.proof.rule_config().clone(),
            proof_ignored_rules: self.proof.ignored_rules().clone(),
            proof_languagetool_config: self.proof.languagetool_config().clone(),
            sandbox: self.sandbox.clone(),
            master_expansion: self.master_expansion.clone(),
            master_expansion_undo: self.master_expansion_undo.clone(),
            master_expansion_redo: self.master_expansion_redo.clone(),
            last_master_history_group: self.last_master_history_group.clone(),
            mail_merge: self.mail_merge.clone(),
            zotero_config: self.zotero_config.clone(),
            zotero_api_key: self.zotero_api_key.clone(),
            zotero_profile_dir: self.zotero_profile_dir.clone(),
        }
    }

    pub(super) fn restore_mutation_backup(&mut self, backup: SessionMutationBackup) {
        self.store = backup.store;
        self.layout_cache.clear();
        self.layout = backup.layout;
        self.layout_revision = backup.layout_revision;
        self.layout_dirty = backup.layout_dirty;
        self.pending_layout_change = backup.pending_layout_change;
        self.locale = backup.locale;
        self.direction_override = backup.direction_override;
        self.chrome_mode = backup.chrome_mode;
        self.view_mode = backup.view_mode;
        self.viewport_width_pt = backup.viewport_width_pt;
        self.page_spread_mode = backup.page_spread_mode;
        self.hide_whitespace = backup.hide_whitespace;
        self.full_screen = backup.full_screen;
        self.split_view_mode = backup.split_view_mode;
        self.split_view_ratio = backup.split_view_ratio;
        self.print_preview_grid = backup.print_preview_grid;
        self.ui_theme_preference = backup.ui_theme_preference;
        self.dark_canvas = backup.dark_canvas;
        self.show_gridlines = backup.show_gridlines;
        self.snap_to_grid = backup.snap_to_grid;
        self.show_baseline_grid = backup.show_baseline_grid;
        self.show_boundaries = backup.show_boundaries;
        self.grid_config = backup.grid_config;
        self.ui_scale = backup.ui_scale;
        self.show_style_spotlight = backup.show_style_spotlight;
        self.show_language_tags = backup.show_language_tags;
        self.form_design_mode = backup.form_design_mode;
        self.ribbon_collapsed = backup.ribbon_collapsed;
        self.zoom = backup.zoom;
        self.author = backup.author;
        self.date_override = backup.date_override;
        self.markup_mode = backup.markup_mode;
        self.markup_filter = backup.markup_filter;
        self.active_change_id = backup.active_change_id;
        self.active_comment_id = backup.active_comment_id;
        self.viewing_mode = backup.viewing_mode;
        self.reviewing_pane_open = backup.reviewing_pane_open;
        self.comments_pane_open = backup.comments_pane_open;
        self.version_history_pane_open = backup.version_history_pane_open;
        self.redaction_pane_open = backup.redaction_pane_open;
        self.pending_compare_package = backup.pending_compare_package;
        self.last_versioning_warning = backup.last_versioning_warning;
        self.last_signature_warning = backup.last_signature_warning;
        self.selection = backup.selection;
        self.hf_context = backup.hf_context;
        self.ime = backup.ime;
        self.format_painter = backup.format_painter;
        self.pending_run_props = backup.pending_run_props;
        self.pending_run_opentype = backup.pending_run_opentype;
        self.pending_run_variations = backup.pending_run_variations;
        self.last_clipboard = backup.last_clipboard;
        self.lifecycle = backup.lifecycle;
        self.redaction_marks = backup.redaction_marks;
        self.suspended_redaction_marks = backup.suspended_redaction_marks;
        self.next_redaction_id = backup.next_redaction_id;
        self.text_summary_rev = backup.text_summary_rev;
        self.text_summary = backup.text_summary;
        *self.proof.custom_dictionary_mut() = backup.proof_custom_dict;
        *self.proof.ignored_words_mut() = backup.proof_ignored_words;
        self.proof.set_rule_config(backup.proof_rule_config);
        self.proof.clear_ignored_rules();
        for rule_id in backup.proof_ignored_rules {
            self.proof.ignore_rule(&rule_id);
        }
        let _ = self
            .proof
            .set_languagetool_config(backup.proof_languagetool_config);
        self.proof.clear_cache();
        self.cached_cascade = OnceLock::new();
        self.sandbox = backup.sandbox;
        self.master_expansion = backup.master_expansion;
        self.master_expansion_undo = backup.master_expansion_undo;
        self.master_expansion_redo = backup.master_expansion_redo;
        self.last_master_history_group = backup.last_master_history_group;
        self.mail_merge = backup.mail_merge;
        self.zotero_config = backup.zotero_config;
        self.zotero_api_key = backup.zotero_api_key;
        self.zotero_profile_dir = backup.zotero_profile_dir;
        self.sync_store_signature_provider();
    }

    pub(crate) fn last_clipboard_arc(&self) -> Option<Arc<ClipboardPayload>> {
        self.last_clipboard.clone()
    }

    pub(crate) fn style_cascade(&self) -> Arc<StyleCascade> {
        let entry = self.cached_cascade.get_or_init(|| {
            let pkg = self.store.package();
            let styles_root = styles_part_id(pkg)
                .and_then(|id| pkg.part(&id))
                .map(|p| Arc::clone(&p.root));
            let settings_root = settings_part_id(pkg)
                .and_then(|id| pkg.part(&id))
                .map(|p| Arc::clone(&p.root));
            let theme_root = theme_part_root(pkg).map(Arc::clone);
            let theme = ThemeCatalog::from_package(pkg);
            let compat = CompatibilityProfile::from_package(pkg);
            let cascade = Arc::new(StyleCascade::from_package(pkg, &theme, &compat));
            CachedStyleCascade {
                styles_root,
                settings_root,
                theme_root,
                cascade,
            }
        });
        Arc::clone(&entry.cascade)
    }

    pub(super) fn invalidate_cascade_if_stale(&mut self) {
        let Some(cached) = self.cached_cascade.get() else {
            return;
        };
        let pkg = self.store.package();
        let cur_styles = styles_part_id(pkg)
            .and_then(|id| pkg.part(&id))
            .map(|p| &p.root);
        let cur_settings = settings_part_id(pkg)
            .and_then(|id| pkg.part(&id))
            .map(|p| &p.root);
        let cur_theme = theme_part_root(pkg);
        if !opt_arc_ptr_eq(cached.styles_root.as_ref(), cur_styles)
            || !opt_arc_ptr_eq(cached.settings_root.as_ref(), cur_settings)
            || !opt_arc_ptr_eq(cached.theme_root.as_ref(), cur_theme)
        {
            self.cached_cascade = OnceLock::new();
        }
    }

    pub(crate) fn format_registry_arc(&self) -> Arc<FormatRegistry> {
        Arc::clone(&self.format_registry)
    }

    /// Returns pending collapsed-caret run properties queued for the next typed text, if any.
    #[must_use]
    pub fn pending_run_props(&self) -> Option<&[OoxmlProperty]> {
        self.pending_run_props.as_deref()
    }

    pub(crate) fn set_pending_run_props(&mut self, props: Option<Vec<OoxmlProperty>>) {
        if props.is_none() {
            self.clear_pending_run_formatting();
        } else {
            self.pending_run_props = props;
        }
    }

    /// Returns pending collapsed-caret `w14` OpenType feature settings queued for the next typed text, if any.
    #[must_use]
    pub const fn pending_run_opentype(&self) -> Option<&OpenTypeFeatureSettings> {
        self.pending_run_opentype.as_ref()
    }

    pub(crate) fn set_pending_run_opentype(&mut self, opentype: Option<OpenTypeFeatureSettings>) {
        self.pending_run_opentype = opentype;
    }

    /// Returns pending collapsed-caret variable font axis overrides queued for the next typed text, if any.
    #[must_use]
    pub fn pending_run_variations(&self) -> Option<&[FontVariationCoord]> {
        self.pending_run_variations.as_deref()
    }

    pub(crate) fn set_pending_run_variations(&mut self, vars: Option<Vec<FontVariationCoord>>) {
        self.pending_run_variations = vars;
    }

    pub(super) fn clear_pending_run_formatting(&mut self) {
        self.pending_run_props = None;
        self.pending_run_opentype = None;
        self.pending_run_variations = None;
    }

    pub(crate) fn with_atomic_package_undo<T, F>(
        &mut self,
        story: StoryScope,
        selection_before: Option<SelectionMark>,
        f: F,
    ) -> Result<T, CommandError>
    where
        F: FnOnce(&mut TreePackageStore) -> Result<(T, Option<SelectionMark>), CommandError>,
    {
        let is_expanded_body = self.master_expansion.expanded && matches!(story, StoryScope::Body);
        if is_expanded_body && self.selection_touches_locked_subdoc() {
            return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
        }
        let before_master = self.master_expansion.clone();
        let before_body_blocks =
            is_expanded_body.then(|| capture_body_top_blocks(self.store.package()));
        let hint_owner = before_body_blocks
            .as_ref()
            .and_then(|_| self.resolve_selection_hint_owner());
        let rev_before = self.store.revision();
        let mut reconciled_master: Option<MasterExpansionState> = None;

        let value =
            self.store
                .with_atomic_package_undo(story.clone(), selection_before, |store| {
                    let (val, mark) = f(store)?;
                    if let Some(ref before_blocks) = before_body_blocks {
                        let mut next_master = before_master.clone();
                        reconcile_master_expansion_after_body_edit(
                            &mut next_master,
                            before_blocks,
                            store.package(),
                            hint_owner,
                            true,
                        )?;
                        reconciled_master = Some(next_master);
                    }
                    Ok::<_, CommandError>((val, mark))
                })?;
        let mutated = self.store.revision() != rev_before;
        self.sync_ime_after_store_mutation(mutated.then_some(&story));
        if mutated {
            if let Some(next_master) = reconciled_master {
                self.master_expansion = next_master;
            }
            self.record_master_history_step(before_master, Some(&story), true, None, true, true);
            self.refresh_summary_and_layout(None);
            self.lifecycle.dirty = self.store.revision() != self.lifecycle.saved_revision;
            if self.lifecycle.dirty {
                self.notify_recovery_if_dirty();
            }
        }
        Ok(value)
    }

    pub(crate) fn selection_mut_direct(&mut self) -> &mut DocumentSelection {
        &mut self.selection
    }

    pub(crate) fn build_delete_selection_ops(
        &mut self,
        story: &StoryScope,
        ordered: &OrderedSelection,
    ) -> Result<Vec<TreeDocOp>, CommandError> {
        self.build_selection_delete_ops(story, ordered)
    }

    pub(crate) fn mark_explicit_save(
        &mut self,
        new_source: Option<(PathBuf, FormatId)>,
    ) -> Result<(), CommandError> {
        if let Some((path, format)) = new_source {
            self.lifecycle.display_name = extract_display_name(Some(&path));
            self.lifecycle.source_path = Some(path);
            self.lifecycle.opened_format = format;
            self.lifecycle.lossy_source = false;
            if let Some(handle) = &self.recovery {
                handle.set_source_name(&self.document_id, self.lifecycle.display_name.clone())?;
            }
        }
        self.lifecycle.dirty = false;
        self.lifecycle.saved_revision = self.store.revision();
        if let Some(handle) = &self.recovery {
            handle.mark_saved_and_clear(&self.document_id)?;
        }
        Ok(())
    }

    pub(crate) fn replace_loaded_document(
        &mut self,
        package: OoxmlPackage,
        source_path: Option<PathBuf>,
        display_name: Option<String>,
        opened_format: FormatId,
        lossy_source: bool,
        import_warnings: Vec<ImportWarning>,
    ) -> Result<(), CommandError> {
        let mut store = TreePackageStore::new(package);
        store.set_signature_provider(Some(Arc::clone(&self.security_providers.signature)));
        let initial_rev = store.revision();
        let main_part_id = store.package().main_part_id().clone();
        let first_para = store
            .body()
            .index()
            .paragraphs()
            .first()
            .copied()
            .unwrap_or(NodeId(0));
        let selection = DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: main_part_id,
                paragraph_id: first_para,
                utf16_offset: 0,
            },
        );
        let text_summary =
            compute_package_text_summary_with_method(store.package(), self.word_count_method);

        if let Some(handle) = &self.recovery {
            handle.set_source_name(&self.document_id, display_name.clone())?;
            handle.mark_saved_and_clear(&self.document_id)?;
        }
        if !self.lifecycle.dirty
            && let Some(backup_path) = self.sibling_original_backup.take()
        {
            let _ = std::fs::remove_file(backup_path);
        }
        self.original_source_bytes = None;
        self.original_preserved_for_edit = false;
        self.predecoded_media = None;
        self.preprobed_media = None;
        self.strict_sandbox_media = false;
        if let Ok(mut qc) = self.query_cache.lock() {
            *qc = SessionQueryCache::default();
        }

        self.store = store;
        if self.fonts.mode() == DiscoveryMode::BundledAndSystem {
            let doc_fonts = rocx_store::collect_document_font_families(self.store.package());
            let _ = self.fonts.prewarm_families(&doc_fonts);
        }
        self.proof.clear_ignored_words();
        self.proof.clear_cache();
        self.layout_cache.clear();
        self.layout = None;
        self.layout_revision = None;
        self.layout_dirty = true;
        self.pending_layout_change = None;
        self.selection = selection;
        self.ime = ImeCompositionState::inactive();
        self.format_painter = FormatPainterState::default();
        self.clear_pending_run_formatting();
        self.active_change_id = None;
        self.active_comment_id = None;
        self.viewing_mode = false;
        self.pending_compare_package = None;
        self.last_versioning_warning = None;
        self.last_signature_warning = None;
        self.lifecycle = DocumentLifecycleState {
            source_path,
            display_name,
            opened_format,
            lossy_source,
            allow_autorecover: self.lifecycle.allow_autorecover,
            dirty: false,
            saved_revision: initial_rev,
            import_warnings,
        };
        self.text_summary_rev = initial_rev;
        self.text_summary = text_summary;
        self.redaction_marks.clear();
        self.suspended_redaction_marks.clear();
        self.next_redaction_id = 1;
        self.cached_cascade = OnceLock::new();
        self.master_expansion = MasterExpansionState::default();
        self.master_expansion_undo.clear();
        self.master_expansion_redo.clear();
        self.last_master_history_group = None;
        self.mail_merge = SessionMailMergeState::default();
        Ok(())
    }

    pub(crate) fn restore_version_package(
        &mut self,
        package: OoxmlPackage,
    ) -> Result<(), CommandError> {
        let source_path = self.lifecycle.source_path.clone();
        let display_name = self.lifecycle.display_name.clone();
        let opened_format = self.lifecycle.opened_format.clone();
        let lossy_source = self.lifecycle.lossy_source;
        let saved_original_bytes = self.original_source_bytes.take();
        let saved_sibling_backup = self.sibling_original_backup.take();
        self.replace_loaded_document(
            package,
            source_path,
            display_name,
            opened_format,
            lossy_source,
            Vec::new(),
        )?;
        self.original_source_bytes = saved_original_bytes;
        self.sibling_original_backup = saved_sibling_backup;
        self.original_preserved_for_edit = self.sibling_original_backup.is_some();
        self.lifecycle.dirty = true;
        self.lifecycle.saved_revision = RevisionId(u64::MAX);
        self.notify_recovery_if_dirty();
        Ok(())
    }
}
