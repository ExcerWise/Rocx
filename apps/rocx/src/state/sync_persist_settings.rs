use super::{
    ActiveDialog, ActivePanel, Arc, BannerDismissals, CommandId, CommandRequest,
    DesktopChromeState, DesktopSettings, DocumentViewMode, DocumentWindowState, EditorMode,
    EditorSession, ExportLossMode, FeatureGroup, LanguageSaveMode, MarkdownSaveMode,
    MeasurementSystem, OdtSaveMode, PageSpreadMode, PaneDockSide, Path, PathBuf, PendingExportLoss,
    PendingLanguageSave, PendingLifecycleAction, PendingMarkdownSave, PendingOdtSave,
    PrintPreviewGrid, ProfileError, ProfilePaths, QAT_CUSTOMIZABLE_SLOTS, RecoveryHandle,
    SplitPaneFocus, TemplateUpdateOutcome, candidate_toolbar_slots, catalog,
    clear_active_recovery_on_discard, close_detached, close_dock, close_panel_in_layout,
    default_dock_for_panel, default_qat_slots, detach_panel_with_bounds, is_known_toolbar_id, json,
    move_panel_to_dock, open_panel_in_dock, open_panel_preserving_existing_slot, redock_panel,
    redock_panel_to, reorder_slot_vec, resolve_toolbar_slots, sanitize_qat_slots,
    sanitize_toolbar_layouts, save_target_display_name, sync_qat_into_toolbar_layouts,
    sync_session_review_panes_to_docks, toggle_panel_in_dock, toggle_slot_vec,
};

impl DocumentWindowState {
    /// Wraps startup session, profile paths, settings, and template update status.
    #[must_use]
    pub fn from_startup(
        session: EditorSession,
        profile: ProfilePaths,
        settings: DesktopSettings,
        template_update: TemplateUpdateOutcome,
        sandbox_active: bool,
    ) -> Self {
        let mut chrome = DesktopChromeState::from_settings(&settings);
        chrome.chrome_mode = session.chrome_mode();
        let measurement_system = settings
            .measurement_system
            .unwrap_or_else(MeasurementSystem::detect_system);
        let mut state = Self {
            session,
            profile,
            settings,
            active_workspace: None,
            chrome,
            template_update,
            dismissed_banners: BannerDismissals::default(),
            close_confirmed: false,
            sandbox_active,
            edition_display_name: rocx_contracts::EditionInfo::COMMUNITY.display_name,
            edition_hooks: Arc::new(crate::launcher::CommunityHooks),
            measurement_system,
            pending_lifecycle_action: None,
            pending_markdown_save: None,
            pending_odt_save: None,
            pending_export_loss: None,
            pending_language_save: None,
            pending_sandbox_retry: None,
            last_master_offer_evaluated_doc_id: None,
            check_updates_on_startup: false,
        };
        state.sync_chrome_from_session();
        sync_session_review_panes_to_docks(&mut state.session, &state.chrome.pane_layout);
        state
    }

    /// Returns the active `.workspace` file path, if this window is bound to a workspace.
    #[must_use]
    pub fn active_workspace_path(&self) -> Option<&Path> {
        self.active_workspace.as_ref().map(|ws| ws.path.as_path())
    }

    /// Returns the display name of the active workspace, if any.
    #[must_use]
    pub fn active_workspace_name(&self) -> Option<&str> {
        self.active_workspace
            .as_ref()
            .map(|ws| ws.display_name.as_str())
    }

    /// Returns the disk thumbnail cache directory for Document Library cards, isolated per active
    /// workspace when bound to one.
    #[must_use]
    pub fn effective_library_thumbnails_dir(&self) -> PathBuf {
        self.active_workspace.as_ref().map_or_else(
            || self.profile.recent_thumbnails_dir(),
            |ws| ws.thumbnails_dir.clone(),
        )
    }

    /// Attaches an active workspace context and its global baseline settings to this window.
    #[must_use]
    pub fn with_active_workspace(mut self, ws: super::ActiveWorkspaceState) -> Self {
        self.active_workspace = Some(ws);
        self
    }

    /// Resets all workspace-specific settings overrides back to the global baseline while
    /// preserving the workspace's own Document Library configuration.
    pub fn reset_active_workspace_overrides(&mut self) -> Result<(), String> {
        let Some(ws) = self.active_workspace.as_mut() else {
            return Ok(());
        };
        self.edition_hooks
            .reset_workspace_settings(&self.profile, &ws.path)?;
        ws.current_overrides.clear();
        let doc_library = self.settings.document_library.clone();
        self.settings = ws.global_baseline.clone();
        self.settings.document_library = doc_library;
        self.apply_profile_settings();
        Ok(())
    }

    /// Keep the current document open while returning to the latest global settings.
    pub fn close_workspace(&mut self) -> Result<(), String> {
        if self.active_workspace.is_none() {
            return Ok(());
        }
        let global = crate::profile::DesktopSettings::load(&self.profile.settings_path())
            .map_err(|err| err.to_string())?;
        self.edition_hooks.close_workspace(&self.session)?;
        self.active_workspace = None;
        self.settings = global;
        let chrome = DesktopChromeState::from_settings(&self.settings);
        self.chrome.document_library = Default::default();
        self.chrome.pane_layout = chrome.pane_layout;
        self.chrome.last_detached_bounds = chrome.last_detached_bounds;
        self.measurement_system = self
            .settings
            .measurement_system
            .unwrap_or_else(MeasurementSystem::detect_system);
        sync_session_review_panes_to_docks(&mut self.session, &self.chrome.pane_layout);
        self.apply_profile_settings();
        Ok(())
    }

    /// Renames the active workspace profile, returning the persisted trimmed name.
    pub fn rename_active_workspace(&mut self, new_name: &str) -> Result<String, String> {
        let Some(ws_path) = self.active_workspace.as_ref().map(|ws| ws.path.clone()) else {
            return Err(String::new());
        };
        let updated = self.edition_hooks.rename_workspace(
            &self.session,
            &self.profile,
            &ws_path,
            new_name,
        )?;
        if let Some(ws) = self.active_workspace.as_mut() {
            ws.display_name = updated.clone();
        }
        Ok(updated)
    }

    fn apply_profile_settings(&mut self) {
        self.session.set_chrome_mode(self.settings.chrome_mode);
        self.session.set_locale(self.settings.locale);
        self.session.set_view_mode(self.settings.view_mode);
        self.session
            .set_page_spread_mode(self.settings.page_spread_mode);
        self.session
            .set_hide_whitespace(self.settings.hide_whitespace);
        self.session
            .set_ui_theme_preference(self.settings.ui_theme_preference);
        self.session.set_dark_canvas(self.settings.dark_canvas);
        self.session
            .set_show_gridlines(self.settings.show_gridlines);
        self.session.set_snap_to_grid(self.settings.snap_to_grid);
        self.session
            .set_show_baseline_grid(self.settings.show_baseline_grid);
        self.session
            .set_show_boundaries(self.settings.show_boundaries);
        let _ = self.session.set_grid_config(self.settings.grid_config);
        let _ = self.session.set_ui_scale(self.settings.ui_scale);
        self.session
            .set_show_style_spotlight(self.settings.show_style_spotlight);
        self.session
            .set_show_language_tags(self.settings.show_language_tags);
        self.session
            .set_ribbon_collapsed(self.settings.ribbon_collapsed);
        self.session
            .set_word_count_method(self.settings.word_count_method);
        crate::profile::sync_profile_proofing_settings(&self.settings, &mut self.session);
        crate::profile::sync_profile_zotero_settings(
            &self.settings,
            self.profile.root(),
            &mut self.session,
        );
        self.chrome.show_ruler = self.settings.show_ruler;
        self.chrome.show_paragraph_marks = self.settings.show_paragraph_marks;
        self.chrome.qat_slots = sanitize_qat_slots(&self.settings.qat_slots);
        self.chrome.toolbar_layouts = sanitize_toolbar_layouts(&self.settings.toolbar_layouts);
        self.chrome.classic_toolbar_rows =
            crate::ui::classic::sanitize_classic_toolbar_rows(&self.settings.classic_toolbar_rows);
        self.chrome.show_classic_standard_toolbar = self.settings.show_classic_standard_toolbar;
        self.chrome.show_classic_formatting_toolbar = self.settings.show_classic_formatting_toolbar;
        self.chrome.show_classic_reviewing_toolbar = self.settings.show_classic_reviewing_toolbar;
        self.chrome.show_classic_redaction_toolbar = self.settings.show_classic_redaction_toolbar;
        self.chrome.feature_visibility = self.settings.feature_visibility;
        self.sync_chrome_from_session();
    }

    /// Resolves the active UI language subfolder tag (`"en-GB"`, `"en"`, `"de"`, ...) for templates.
    #[must_use]
    pub fn effective_template_lang_tag(&self) -> &'static str {
        crate::profile::resolve_startup_template_lang_tag(
            None,
            self.session.locale(),
            self.settings.measurement_system,
        )
    }

    /// Synchronizes [`DesktopChromeState`] mode and view flags from the active [`EditorSession`].
    pub fn sync_chrome_from_session(&mut self) {
        self.chrome.chrome_mode = self.session.chrome_mode();
        let prev_view = self.chrome.view_mode;
        let next_view = self.session.view_mode();
        if !matches!(
            next_view,
            DocumentViewMode::Outline | DocumentViewMode::PrintPreview | DocumentViewMode::ReadMode
        ) {
            self.chrome.previous_non_outline_view = next_view;
        }
        if matches!(
            next_view,
            DocumentViewMode::ReadMode | DocumentViewMode::PrintPreview
        ) {
            if !matches!(
                prev_view,
                DocumentViewMode::ReadMode | DocumentViewMode::PrintPreview
            ) {
                self.chrome.pre_read_view_mode = prev_view;
            }
        } else {
            self.chrome.pre_read_view_mode = next_view;
        }
        if next_view == DocumentViewMode::PrintPreview {
            if prev_view != DocumentViewMode::PrintPreview {
                self.chrome.print_preview.previous_view_mode = prev_view;
            }
        } else {
            self.chrome.print_preview.previous_view_mode = next_view;
        }
        self.chrome.print_preview.grid = self.session.print_preview_grid();
        self.chrome.print_preview.zoom = self.session.zoom();
        self.chrome.view_mode = next_view;
        self.chrome.page_spread_mode = self.session.page_spread_mode();
        self.chrome.hide_whitespace = self.session.hide_whitespace();
        self.chrome.ui_theme_preference = self.session.ui_theme_preference();
        self.chrome.dark_canvas = self.session.dark_canvas();
        self.chrome.show_gridlines = self.session.show_gridlines();
        self.chrome.snap_to_grid = self.session.snap_to_grid();
        self.chrome.show_baseline_grid = self.session.show_baseline_grid();
        self.chrome.show_boundaries = self.session.show_boundaries();
        self.chrome.grid_config = self.session.grid_config();
        self.chrome.ui_scale = self.session.ui_scale();
        self.chrome.show_style_spotlight = self.session.show_style_spotlight();
        self.chrome.show_language_tags = self.session.show_language_tags();
        self.chrome.ribbon_collapsed = self.session.ribbon_collapsed();
        if !self.chrome.ribbon_collapsed {
            self.chrome.ribbon_flyout_tab = None;
        }
        self.chrome.full_screen = self.session.full_screen();
        self.chrome.split_view_mode = self.session.split_view_mode();
        self.chrome.split_view = self.session.split_view();
        if !self.chrome.split_view {
            self.chrome.active_split_pane = SplitPaneFocus::Top;
        }
        let raw_ratio = self.session.split_view_ratio();
        self.chrome.split_ratio = if raw_ratio.is_finite() && raw_ratio > 0.0 {
            (raw_ratio as f32).clamp(0.20, 0.80)
        } else {
            0.50
        };
    }

    /// Returns `true` when unsaved edits exist in the active session.
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.session.snapshot().dirty
    }

    /// Evaluates whether the OS window may close immediately, prompting if unsaved edits exist.
    pub fn request_window_close(&mut self) -> bool {
        if self.close_confirmed || !self.is_dirty() {
            return true;
        }
        self.pending_lifecycle_action = Some(PendingLifecycleAction::CloseWindow);
        self.chrome.active_dialog = ActiveDialog::UnsavedChangesPrompt;
        false
    }

    /// Gates a document-replacing action (`New`, `Open`, `NewFromTemplate`) when dirty.
    pub fn request_dirty_guard(&mut self, action: PendingLifecycleAction) -> bool {
        if !self.is_dirty() {
            self.pending_lifecycle_action = None;
            return true;
        }
        self.pending_lifecycle_action = Some(action);
        self.chrome.active_dialog = ActiveDialog::UnsavedChangesPrompt;
        false
    }

    /// Marks unsaved changes as explicitly discarded so the next close attempt proceeds.
    pub fn confirm_discard_and_close(&mut self) {
        self.close_confirmed = true;
        self.chrome.active_dialog = ActiveDialog::None;
        self.pending_lifecycle_action = None;
        self.pending_markdown_save = None;
        self.pending_odt_save = None;
        self.pending_export_loss = None;
    }

    /// Explicitly discards unsaved edits, clears active recovery snapshots, and returns the
    /// deferred action to proceed with.
    pub fn confirm_discard_for_pending(
        &mut self,
        recovery: Option<&RecoveryHandle>,
    ) -> Option<PendingLifecycleAction> {
        clear_active_recovery_on_discard(&self.session, recovery);
        self.chrome.active_dialog = ActiveDialog::None;
        self.pending_markdown_save = None;
        self.pending_odt_save = None;
        self.pending_export_loss = None;
        let action = self.pending_lifecycle_action.take();
        if matches!(action, Some(PendingLifecycleAction::CloseWindow)) {
            self.close_confirmed = true;
        }
        action
    }

    /// Cancels any pending dirty-prompted open/new/close transition.
    pub fn cancel_pending_lifecycle_action(&mut self) {
        self.pending_lifecycle_action = None;
        self.pending_markdown_save = None;
        self.pending_odt_save = None;
        self.pending_export_loss = None;
        self.close_confirmed = false;
        self.chrome.active_dialog = ActiveDialog::None;
    }

    /// Inspects the active document and stages [`ActiveDialog::LanguagesOverview`] when
    /// multiple languages (foreign spans outside document main language) are detected.
    pub fn stage_languages_overview_if_multilingual(&mut self, mode: LanguageSaveMode) -> bool {
        let Ok(out) = self
            .session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("proof.listLanguageSpans")
                    .expect("valid listLanguageSpans id"),
                serde_json::json!({}),
            ))
        else {
            return false;
        };
        if out
            .data
            .get("hasMultipleLanguages")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
        {
            return false;
        }
        let (explicit_path, fallback) = match &mode {
            LanguageSaveMode::SaveAs { path, as_template } => (
                Some(path.as_path()),
                if *as_template {
                    "template.dotx"
                } else {
                    "document.docx"
                },
            ),
            LanguageSaveMode::DirectSave => (None, "document.docx"),
        };
        let target_display_name = save_target_display_name(&self.session, explicit_path, fallback);
        self.pending_language_save = Some(PendingLanguageSave {
            mode,
            target_display_name,
        });
        self.chrome.active_dialog = ActiveDialog::LanguagesOverview;
        true
    }

    /// Clears staged multi-language save prompt state without clearing outer lifecycle state.
    pub fn cancel_pending_language_save(&mut self) {
        self.pending_language_save = None;
        if self.chrome.active_dialog == ActiveDialog::LanguagesOverview {
            self.chrome.active_dialog = ActiveDialog::None;
        }
    }

    /// Inspects the active document and stages `ActiveDialog::MarkdownSaveLossPrompt` when
    /// saving to Markdown will strip unsupported styles or formatting.
    pub fn stage_markdown_save_if_lossy(&mut self, mode: MarkdownSaveMode) -> bool {
        let inspection = self.session.inspect_markdown_save_loss();
        if !inspection.has_unsupported_formatting() {
            return false;
        }
        let explicit_path = match &mode {
            MarkdownSaveMode::SaveAs { path } | MarkdownSaveMode::Export { path } => {
                Some(path.as_path())
            }
            MarkdownSaveMode::DirectSave => None,
        };
        let target_display_name =
            save_target_display_name(&self.session, explicit_path, "document.md");
        self.pending_odt_save = None;
        self.pending_markdown_save = Some(PendingMarkdownSave {
            mode,
            target_display_name,
            categories: inspection.categories,
        });
        self.chrome.active_dialog = ActiveDialog::MarkdownSaveLossPrompt;
        true
    }

    /// Clears staged Markdown save state without clearing any outer pending lifecycle action.
    pub fn cancel_pending_markdown_save(&mut self) {
        self.pending_markdown_save = None;
        if self.chrome.active_dialog == ActiveDialog::MarkdownSaveLossPrompt {
            self.chrome.active_dialog = ActiveDialog::None;
        }
    }

    /// Inspects the active document and stages [`ActiveDialog::OdtSaveLossPrompt`] when
    /// saving to OpenDocument Text will remove or degrade unsupported features.
    pub fn stage_odt_save_if_lossy(&mut self, mode: OdtSaveMode) -> bool {
        let inspection = self.session.inspect_odt_save_loss();
        if !inspection.has_unsupported_formatting() {
            return false;
        }
        let explicit_path = match &mode {
            OdtSaveMode::SaveAs { path } | OdtSaveMode::Export { path } => Some(path.as_path()),
            OdtSaveMode::DirectSave => None,
        };
        let target_display_name =
            save_target_display_name(&self.session, explicit_path, "document.odt");
        self.pending_markdown_save = None;
        self.pending_odt_save = Some(PendingOdtSave {
            mode,
            categories: inspection.categories,
            target_display_name,
        });
        self.chrome.active_dialog = ActiveDialog::OdtSaveLossPrompt;
        true
    }

    /// Clears staged ODT save state without clearing any outer pending lifecycle action.
    pub fn cancel_pending_odt_save(&mut self) {
        self.pending_odt_save = None;
        if self.chrome.active_dialog == ActiveDialog::OdtSaveLossPrompt {
            self.chrome.active_dialog = ActiveDialog::None;
        }
    }

    /// Inspects the active document against `format` and stages `ActiveDialog::ExportLossPrompt`
    /// when exporting to `.fodt`, `.hwpx`, `.rtf`, `.txt`, `.html`, or `.epub` would strip or degrade features.
    pub fn stage_export_loss_if_lossy(&mut self, path: &Path, format: &str) -> bool {
        self.stage_lossy_export_with_mode(Some(path), format, ExportLossMode::Export)
    }

    /// Inspects the active document against `format` and stages `ActiveDialog::ExportLossPrompt`
    /// for direct save, save-as, or export when unsupported features will be stripped or simplified.
    pub fn stage_lossy_export_with_mode(
        &mut self,
        path: Option<&Path>,
        format: &str,
        mode: ExportLossMode,
    ) -> bool {
        let normalized = format.to_ascii_lowercase();
        let cat = rocx_i18n::catalog(self.session.locale());
        let (fmt_id, format_key, fallback_name) = match normalized.as_str() {
            "fodt" => (
                rocx_io::FormatId::Fodt,
                "exportLoss.format.fodt",
                "document.fodt",
            ),
            "hwpx" => (
                rocx_io::FormatId::Hwpx,
                "exportLoss.format.hwpx",
                "document.hwpx",
            ),
            "rtf" => (
                rocx_io::FormatId::Rtf,
                "exportLoss.format.rtf",
                "document.rtf",
            ),
            "txt" => (
                rocx_io::FormatId::PlainText,
                "exportLoss.format.txt",
                "document.txt",
            ),
            "html" | "htm" => (
                rocx_io::FormatId::Html,
                "exportLoss.format.html",
                "document.html",
            ),
            "epub" => (
                rocx_io::FormatId::Epub,
                "exportLoss.format.epub",
                "document.epub",
            ),
            _ => return false,
        };
        let format_label = cat.translate(format_key);
        let report = self.session.inspect_export_loss(&fmt_id);
        if !report.has_loss() {
            return false;
        }
        let target_display_name = save_target_display_name(&self.session, path, fallback_name);
        self.pending_markdown_save = None;
        self.pending_odt_save = None;
        self.pending_export_loss = Some(PendingExportLoss {
            path: path.map_or_else(PathBuf::new, Path::to_path_buf),
            format: normalized,
            format_label,
            i18n_keys: report.i18n_keys,
            target_display_name,
            mode,
        });
        self.chrome.active_dialog = ActiveDialog::ExportLossPrompt;
        true
    }

    /// Clears staged generic export loss state without clearing any outer lifecycle action.
    pub fn cancel_pending_export_loss(&mut self) {
        self.pending_export_loss = None;
        if self.chrome.active_dialog == ActiveDialog::ExportLossPrompt {
            self.chrome.active_dialog = ActiveDialog::None;
        }
    }

    /// Updates `chrome.pane_layout`, keeps `chrome.active_panel` synchronized, and reconciles
    /// `EditorSession` review/comments/version-history pane flags across all docks.
    pub(crate) fn set_active_panel(&mut self, panel: ActivePanel) {
        if panel == ActivePanel::None {
            self.chrome.pane_layout.left = ActivePanel::None;
            self.chrome.pane_layout.right = ActivePanel::None;
            self.chrome.pane_layout.detached = None;
        } else {
            open_panel_in_dock(
                &mut self.chrome.pane_layout,
                panel,
                default_dock_for_panel(panel),
            );
        }
        self.reconcile_pane_docks();
    }

    /// Reconciles `chrome.active_panel` and `EditorSession` review/comments/version-history flags
    /// against `chrome.pane_layout`.
    pub(crate) fn reconcile_pane_docks(&mut self) {
        self.chrome.sync_primary_active_panel();
        sync_session_review_panes_to_docks(&mut self.session, &self.chrome.pane_layout);
    }

    /// Toggles `panel` inside `preferred_dock` (or its default dock) without disturbing the
    /// opposite dock, and returns `true` if opened.
    pub fn toggle_panel_in_dock(
        &mut self,
        panel: ActivePanel,
        preferred_dock: Option<PaneDockSide>,
    ) -> bool {
        self.chrome.sync_from_legacy_active_panel_if_diverged();
        let opened = toggle_panel_in_dock(&mut self.chrome.pane_layout, panel, preferred_dock);
        self.reconcile_pane_docks();
        opened
    }

    /// Opens `panel` in `dock` without disturbing the opposite dock.
    pub fn open_panel_in_dock(&mut self, panel: ActivePanel, dock: PaneDockSide) {
        self.chrome.sync_from_legacy_active_panel_if_diverged();
        open_panel_in_dock(&mut self.chrome.pane_layout, panel, dock);
        self.reconcile_pane_docks();
    }

    /// Ensures `panel` is open in its existing dock/detached slot or default dock.
    pub fn open_panel_preserving_existing_slot(&mut self, panel: ActivePanel) {
        self.chrome.sync_from_legacy_active_panel_if_diverged();
        open_panel_preserving_existing_slot(&mut self.chrome.pane_layout, panel);
        self.reconcile_pane_docks();
    }

    /// Closes `panel` from whichever dock or floating window currently hosts it.
    pub fn close_panel(&mut self, panel: ActivePanel) -> bool {
        self.chrome.sync_from_legacy_active_panel_if_diverged();
        let closed = close_panel_in_layout(&mut self.chrome.pane_layout, panel);
        self.reconcile_pane_docks();
        closed
    }

    /// Closes the pane occupying `dock`, preserving the opposite dock and detached pane.
    pub fn close_dock(&mut self, dock: PaneDockSide) -> ActivePanel {
        self.chrome.sync_from_legacy_active_panel_if_diverged();
        let closed = close_dock(&mut self.chrome.pane_layout, dock);
        self.reconcile_pane_docks();
        closed
    }

    /// Closes the floating detached pane (preserving its bounds for next detach) and returns the
    /// closed panel if one was open.
    pub fn close_detached_pane(&mut self) -> Option<ActivePanel> {
        self.chrome.sync_from_legacy_active_panel_if_diverged();
        let closed = close_detached(&mut self.chrome.pane_layout);
        if let Some(det) = closed {
            self.chrome.last_detached_bounds = Some(det.bounds);
        }
        self.reconcile_pane_docks();
        closed.map(|d| d.panel).filter(|p| *p != ActivePanel::None)
    }

    /// Moves `panel` (whether docked or detached) to `target_dock` without creating duplicates.
    pub fn move_panel_to_dock(&mut self, panel: ActivePanel, target_dock: PaneDockSide) -> bool {
        self.chrome.sync_from_legacy_active_panel_if_diverged();
        if let Some(det) = self.chrome.pane_layout.detached
            && det.panel == panel
        {
            self.chrome.last_detached_bounds = Some(det.bounds);
        }
        let moved = move_panel_to_dock(&mut self.chrome.pane_layout, panel, target_dock);
        self.reconcile_pane_docks();
        moved
    }

    /// Detaches the pane occupying `dock` into the floating detached pane clamped inside `viewport_size`.
    pub fn detach_dock_panel(&mut self, dock: PaneDockSide, viewport_size: (f32, f32)) -> bool {
        self.chrome.sync_from_legacy_active_panel_if_diverged();
        let ok = detach_panel_with_bounds(
            &mut self.chrome.pane_layout,
            dock,
            self.chrome.last_detached_bounds,
            viewport_size,
        );
        self.reconcile_pane_docks();
        ok
    }

    /// Redocks the floating detached pane into `target_dock` (or `previous_dock` when `None`).
    pub fn redock_detached_pane(&mut self, target_dock: Option<PaneDockSide>) -> bool {
        self.chrome.sync_from_legacy_active_panel_if_diverged();
        if let Some(det) = self.chrome.pane_layout.detached {
            self.chrome.last_detached_bounds = Some(det.bounds);
        }
        let ok = match target_dock {
            Some(dock) => redock_panel_to(&mut self.chrome.pane_layout, dock),
            None => redock_panel(&mut self.chrome.pane_layout).is_some(),
        };
        self.reconcile_pane_docks();
        ok
    }

    /// Applies the active edition branding descriptor (for example `"Rocx Pro"`) to the window state.
    #[must_use]
    pub fn with_edition(mut self, edition: rocx_contracts::EditionInfo) -> Self {
        self.edition_display_name = edition.display_name;
        self.chrome.updates_enabled = edition.is_community();
        self
    }

    /// Attaches active [`crate::launcher::EditionHooks`] to the window state and updates the edition name.
    #[must_use]
    pub fn with_edition_hooks(mut self, hooks: Arc<dyn crate::launcher::EditionHooks>) -> Self {
        let edition = hooks.edition();
        self.edition_display_name = edition.display_name;
        self.chrome.updates_enabled = edition.is_community();
        self.edition_hooks = hooks;
        self
    }

    /// Builds the SDI window title reflecting display name, template/edition badge, and dirty indicator.
    #[must_use]
    pub fn window_title(&self) -> String {
        let doc_name = self
            .session
            .lifecycle()
            .display_name
            .as_deref()
            .unwrap_or("Untitled");
        let workspace = self
            .active_workspace_name()
            .map(|name| format!("{name} - "))
            .unwrap_or_default();
        let separator = if workspace.is_empty() { " — " } else { " - " };
        let dirty_mark = if self.is_dirty() { "*" } else { "" };
        let hint = self
            .edition_hooks
            .window_title_hint(&self.session)
            .map(|h| format!(" [{h}]"))
            .unwrap_or_default();
        if self.session.package().package_kind().is_template() {
            let badge = catalog(self.session.locale()).translate("desktop.templateBadge");
            format!(
                "{workspace}{doc_name}{dirty_mark}{hint} {badge}{separator}{}",
                self.edition_display_name
            )
        } else {
            format!(
                "{workspace}{doc_name}{dirty_mark}{hint}{separator}{}",
                self.edition_display_name
            )
        }
    }

    /// Toggles `slot_id` inside `chrome.qat_slots` (validated against `QAT_CUSTOMIZABLE_SLOTS`)
    /// and persists `settings.json`.
    pub fn toggle_qat_slot(&mut self, slot_id: &str) -> bool {
        let Some(&canonical) = QAT_CUSTOMIZABLE_SLOTS.iter().find(|&&s| s == slot_id) else {
            return false;
        };
        if let Some(pos) = self.chrome.qat_slots.iter().position(|s| s == canonical) {
            self.chrome.qat_slots.remove(pos);
        } else {
            self.chrome.qat_slots.push(canonical.to_owned());
        }
        self.chrome.qat_slots = sanitize_qat_slots(&self.chrome.qat_slots);
        sync_qat_into_toolbar_layouts(&self.chrome.qat_slots, &mut self.chrome.toolbar_layouts);
        let _ = self.sync_and_persist_settings();
        true
    }

    /// Restores `chrome.qat_slots` to the default 5 core slots and persists `settings.json`.
    pub fn reset_qat_slots(&mut self) {
        self.chrome.qat_slots = default_qat_slots();
        self.chrome.toolbar_layouts.remove("qat");
        let _ = self.sync_and_persist_settings();
    }

    /// Toggles `slot_id` on `toolbar_id` (`standard`, `formatting`, `reviewing`, `qat`, or
    /// contextual toolbars) and persists the updated layout to `settings.json`.
    pub fn toggle_toolbar_slot(&mut self, toolbar_id: &str, slot_id: &str) -> bool {
        if toolbar_id == "qat" {
            return self.toggle_qat_slot(slot_id);
        }
        if !is_known_toolbar_id(toolbar_id) {
            return false;
        }
        let candidates = candidate_toolbar_slots(toolbar_id);
        let current: Vec<String> = resolve_toolbar_slots(toolbar_id, &self.chrome.toolbar_layouts)
            .into_iter()
            .map(str::to_owned)
            .collect();
        let next = toggle_slot_vec(&current, &candidates, slot_id);
        if next == current {
            return false;
        }
        self.chrome
            .toolbar_layouts
            .insert(toolbar_id.to_owned(), next);
        let _ = self.sync_and_persist_settings();
        true
    }

    /// Reorders the slot at `from_idx` to insertion index `to_idx` on `toolbar_id` and persists.
    pub fn reorder_toolbar_slot(
        &mut self,
        toolbar_id: &str,
        from_idx: usize,
        to_idx: usize,
    ) -> bool {
        if !is_known_toolbar_id(toolbar_id) {
            return false;
        }
        let mut current: Vec<String> = if toolbar_id == "qat" {
            self.chrome.qat_slots.clone()
        } else {
            resolve_toolbar_slots(toolbar_id, &self.chrome.toolbar_layouts)
                .into_iter()
                .map(str::to_owned)
                .collect()
        };
        if !reorder_slot_vec(&mut current, from_idx, to_idx) {
            return false;
        }
        if toolbar_id == "qat" {
            self.chrome.qat_slots = sanitize_qat_slots(&current);
            sync_qat_into_toolbar_layouts(&self.chrome.qat_slots, &mut self.chrome.toolbar_layouts);
        } else {
            self.chrome
                .toolbar_layouts
                .insert(toolbar_id.to_owned(), current);
        }
        let _ = self.sync_and_persist_settings();
        true
    }

    /// Reorders the slot at `visible_from_idx` to insertion index `visible_to_idx` among slots
    /// currently visible under `chrome.feature_visibility`, then persists.
    pub fn reorder_visible_toolbar_slot(
        &mut self,
        toolbar_id: &str,
        visible_from_idx: usize,
        visible_to_idx: usize,
    ) -> bool {
        if !is_known_toolbar_id(toolbar_id) {
            return false;
        }
        let current: Vec<String> = if toolbar_id == "qat" {
            self.chrome.qat_slots.clone()
        } else {
            resolve_toolbar_slots(toolbar_id, &self.chrome.toolbar_layouts)
                .into_iter()
                .map(str::to_owned)
                .collect()
        };
        let visible_indices: Vec<usize> = current
            .iter()
            .enumerate()
            .filter_map(|(idx, slot_id)| {
                self.chrome
                    .feature_visibility
                    .is_slot_visible(slot_id)
                    .then_some(idx)
            })
            .collect();
        if visible_from_idx >= visible_indices.len()
            || visible_to_idx > visible_indices.len()
            || visible_to_idx == visible_from_idx
            || visible_to_idx == visible_from_idx + 1
        {
            return false;
        }
        let raw_from = visible_indices[visible_from_idx];
        let raw_to = if visible_to_idx < visible_indices.len() {
            visible_indices[visible_to_idx]
        } else {
            current.len()
        };
        self.reorder_toolbar_slot(toolbar_id, raw_from, raw_to)
    }

    /// Resets `toolbar_id` back to its built-in default slot list and persists `settings.json`.
    pub fn reset_toolbar_layout(&mut self, toolbar_id: &str) {
        if toolbar_id == "qat" {
            self.reset_qat_slots();
            return;
        }
        if is_known_toolbar_id(toolbar_id) {
            self.chrome.toolbar_layouts.remove(toolbar_id);
            let _ = self.sync_and_persist_settings();
        }
    }

    /// Mirrors live chrome and locale flags into `settings` and persists `settings.json` if permitted.
    ///
    /// # Errors
    ///
    /// Returns [`ProfileError`] if writing the settings file fails.
    pub fn sync_and_persist_settings(&mut self) -> Result<(), ProfileError> {
        self.settings.chrome_mode = self.session.chrome_mode();
        self.settings.locale = self.session.locale();
        let active_view = self.session.view_mode();
        self.settings.view_mode = if active_view == DocumentViewMode::PrintPreview {
            let prior = self.chrome.print_preview.close_target_view_mode();
            if matches!(
                prior,
                DocumentViewMode::PrintPreview
                    | DocumentViewMode::ReadMode
                    | DocumentViewMode::Outline
            ) {
                self.chrome.previous_non_outline_view
            } else {
                prior
            }
        } else {
            active_view
        };
        self.settings.page_spread_mode = self.session.page_spread_mode();
        self.settings.hide_whitespace = self.session.hide_whitespace();
        self.settings.ui_theme_preference = self.session.ui_theme_preference();
        self.settings.dark_canvas = self.session.dark_canvas();
        self.settings.show_gridlines = self.session.show_gridlines();
        self.settings.snap_to_grid = self.session.snap_to_grid();
        self.settings.show_baseline_grid = self.session.show_baseline_grid();
        self.settings.show_boundaries = self.session.show_boundaries();
        self.settings.grid_config = self.session.grid_config();
        self.settings.ui_scale = self.session.ui_scale();
        self.settings.show_style_spotlight = self.session.show_style_spotlight();
        self.settings.show_language_tags = self.session.show_language_tags();
        self.settings.ribbon_collapsed = self.session.ribbon_collapsed();
        self.settings.word_count_method = self.session.word_count_method();
        self.chrome.qat_slots = sanitize_qat_slots(&self.chrome.qat_slots);
        self.settings.qat_slots = self.chrome.qat_slots.clone();
        self.settings.recent_symbols =
            crate::profile::sanitize_recent_symbols(&self.settings.recent_symbols);
        self.settings.custom_shortcuts = self.settings.custom_shortcuts.sanitized();
        self.settings.proofing_rules = self.session.proof().rule_config().clone();
        self.settings.compliance = self.session.proof().compliance_config().clone();
        self.settings.languagetool = self.session.proof().languagetool_config().clone();
        self.settings.sanitize_proofing_settings();
        self.settings.zotero = self.session.zotero_config().clone();
        self.settings.sanitize_zotero_settings();
        self.settings.show_ruler = self.chrome.show_ruler;
        self.settings.show_paragraph_marks = self.chrome.show_paragraph_marks;
        self.chrome.sync_from_legacy_active_panel_if_diverged();
        let layout = &self.chrome.pane_layout;
        self.settings.show_navigation_pane = layout.contains(ActivePanel::Navigation);
        self.settings.show_styles_pane = layout.contains(ActivePanel::Styles);
        self.settings.show_style_inspector = layout.contains(ActivePanel::StyleInspector);
        let is_ephemeral =
            |p: ActivePanel| matches!(p, ActivePanel::ImageSettings | ActivePanel::TableSettings);
        self.settings.left_panel = if is_ephemeral(layout.left) {
            ActivePanel::None
        } else {
            layout.left
        };
        self.settings.right_panel = if is_ephemeral(layout.right) {
            ActivePanel::None
        } else {
            layout.right
        };
        self.settings.left_panel_width_px = layout.left_width_px;
        self.settings.right_panel_width_px = layout.right_width_px;
        if let Some(detached) = layout.detached
            && !is_ephemeral(detached.panel)
        {
            self.settings.detached_panel = detached.panel;
            self.settings.detached_previous_dock = detached.previous_dock;
            self.settings.detached_bounds = Some(detached.bounds);
        } else {
            self.settings.detached_panel = ActivePanel::None;
            self.settings.detached_bounds = self.chrome.last_detached_bounds;
        }
        self.settings.sanitize_pane_fields();
        self.settings.show_classic_standard_toolbar = self.chrome.show_classic_standard_toolbar;
        self.settings.show_classic_formatting_toolbar = self.chrome.show_classic_formatting_toolbar;
        self.settings.show_classic_reviewing_toolbar = self.chrome.show_classic_reviewing_toolbar;
        self.settings.show_classic_redaction_toolbar = self.chrome.show_classic_redaction_toolbar;
        self.chrome.classic_toolbar_rows =
            crate::ui::classic::sanitize_classic_toolbar_rows(&self.chrome.classic_toolbar_rows);
        self.settings.classic_toolbar_rows = self.chrome.classic_toolbar_rows.clone();
        self.chrome.toolbar_layouts = sanitize_toolbar_layouts(&self.chrome.toolbar_layouts);
        sync_qat_into_toolbar_layouts(&self.chrome.qat_slots, &mut self.chrome.toolbar_layouts);
        self.settings.qat_slots = self.chrome.qat_slots.clone();
        self.settings.toolbar_layouts = self.chrome.toolbar_layouts.clone();
        self.settings.feature_visibility = self.chrome.feature_visibility;

        if let Some(ws) = self.active_workspace.as_mut() {
            let overrides = crate::profile::diff_workspace_settings(
                &ws.global_baseline,
                &self.settings,
                &ws.current_overrides,
            );
            let doc_lib = serde_json::to_value(&self.settings.document_library).ok();
            self.edition_hooks
                .persist_workspace_settings(&self.profile, &ws.path, &overrides, doc_lib.as_ref())
                .map_err(|err| ProfileError::Io(std::io::Error::other(err)))?;
            ws.current_overrides = overrides;
            return Ok(());
        }

        let settings_path = self.profile.settings_path();
        let sandbox = self.session.sandbox();
        if !sandbox.is_confined() || sandbox.resolve_write_path(&settings_path).is_ok() {
            self.settings.save(&settings_path)?;
        }
        Ok(())
    }

    /// Closes or resets any open side panes, views, toolbars, ribbon tabs, or dialogs whose
    /// owning [`FeatureGroup`] was disabled in `chrome.feature_visibility`.
    pub fn reconcile_hidden_features(&mut self) {
        let vis = self.chrome.feature_visibility;

        let open_panels = [
            self.chrome.pane_layout.left,
            self.chrome.pane_layout.right,
            self.chrome
                .pane_layout
                .detached
                .map_or(ActivePanel::None, |d| d.panel),
        ];
        for panel in open_panels {
            if panel != ActivePanel::None && !vis.is_panel_visible(panel) {
                close_panel_in_layout(&mut self.chrome.pane_layout, panel);
            }
        }
        self.reconcile_pane_docks();

        if !vis.is_enabled(FeatureGroup::SecurityPrivacy) {
            self.chrome.show_classic_redaction_toolbar = false;
        }
        if !vis.is_enabled(FeatureGroup::Reviewing) {
            self.chrome.show_classic_reviewing_toolbar = false;
            if self.session.editor_mode() == EditorMode::Reviewing
                && let Ok(cmd) = CommandId::new("view.setEditorMode")
            {
                let _ = self
                    .session
                    .execute_command(CommandRequest::new(cmd, json!({ "mode": "editing" })));
            }
        }

        if !vis.is_enabled(FeatureGroup::LargeDocuments) {
            if self.session.view_mode() == DocumentViewMode::Outline
                && let Ok(cmd) = CommandId::new("view.setMode")
            {
                let _ = self
                    .session
                    .execute_command(CommandRequest::new(cmd, json!({ "mode": "printLayout" })));
            }
            if self.session.page_spread_mode() == PageSpreadMode::BookView
                && let Ok(cmd) = CommandId::new("view.setPageSpread")
            {
                let _ = self
                    .session
                    .execute_command(CommandRequest::new(cmd, json!({ "mode": "singlePage" })));
            }
            if self.chrome.print_preview.grid == PrintPreviewGrid::BookSpread {
                self.chrome.print_preview.grid = PrintPreviewGrid::Single;
                if let Ok(cmd) = CommandId::new("view.setPrintPreviewGrid") {
                    let _ = self
                        .session
                        .execute_command(CommandRequest::new(cmd, json!({ "grid": "single" })));
                }
            }
        }

        if !vis.is_enabled(FeatureGroup::DesktopPublishing)
            && self.session.split_view()
            && let Ok(cmd) = CommandId::new("view.toggleSplitView")
        {
            let _ = self
                .session
                .execute_command(CommandRequest::new(cmd, json!({ "split": false })));
        }

        if self.chrome.active_dialog != ActiveDialog::None
            && !vis.is_dialog_visible(self.chrome.active_dialog)
        {
            self.chrome.active_dialog = ActiveDialog::None;
        }

        self.sync_chrome_from_session();

        let visible_tabs =
            crate::chrome_router::HostChromeRouter::visible_ribbon_tab_ids_for_chrome(
                &self.session,
                &self.chrome,
            );
        if !visible_tabs.contains(&self.chrome.active_ribbon_tab) {
            self.chrome.active_ribbon_tab = "home";
        }
        if let Some(flyout) = self.chrome.ribbon_flyout_tab
            && !visible_tabs.contains(&flyout)
        {
            self.chrome.ribbon_flyout_tab = None;
        }
    }
}
