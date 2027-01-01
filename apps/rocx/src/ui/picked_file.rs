use super::*;

impl AppWorkspaceView {
    pub(crate) fn confirm_pending_export_loss(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.chrome.active_dialog = ActiveDialog::None;
        if let Some(pending) = self.state.pending_export_loss.take() {
            match pending.mode {
                ExportLossMode::DirectSave => self.commit_direct_save(window, cx),
                ExportLossMode::SaveAs => {
                    self.commit_save_as_file(&pending.path, false, window, cx);
                }
                ExportLossMode::Export => {
                    self.commit_exported_file(&pending.path, &pending.format, cx);
                }
            }
        } else {
            cx.notify();
        }
    }

    pub(crate) fn redirect_pending_export_loss_to_docx(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.cancel_pending_export_loss();
        self.open_native_save_dialog_with_mode(SaveDialogMode::ForceDocx, window, cx);
        cx.notify();
    }

    pub(crate) fn cancel_pending_export_loss(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let clears_lifecycle = self
            .state
            .pending_export_loss
            .as_ref()
            .is_some_and(|p| p.mode != ExportLossMode::Export);
        self.state.cancel_pending_export_loss();
        if clears_lifecycle {
            self.state.pending_lifecycle_action = None;
        }
        cx.notify();
    }

    /// Opens native `Save As Template (.dotx)` dialog in the profile Templates directory.
    pub fn trigger_save_as_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_native_save_dialog(true, window, cx);
    }

    /// Opens native `.dotx`/`.docx` template picker for `style.importFromTemplate`.
    pub fn trigger_import_styles_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !can_open_import_styles_picker(&mut self.state) {
            cx.notify();
            return;
        }
        self.open_native_file_dialog(FileDialogKind::ImportStyles, window, cx);
    }

    pub(super) fn apply_new_blank_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match execute_new_blank_document(&mut self.state) {
            Ok(()) => {
                let focus_target = dismiss_start_screen_state(&mut self.state.chrome);
                self.state.chrome.clear_status_banner();
                self.reset_document_switch_caches();
                self.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                self.apply_backstage_focus(focus_target, window, cx);
            }
            Err(err) => {
                self.state
                    .chrome
                    .set_status_banner(crate::state::StatusBannerKind::Error, err.to_string());
            }
        }
        cx.notify();
    }

    pub(super) fn finish_pending_after_save(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(action) = self.state.pending_lifecycle_action.take() else {
            return;
        };
        self.execute_pending_lifecycle_action(action, window, cx);
    }

    pub(crate) fn resolve_unsaved_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.chrome.active_dialog = ActiveDialog::None;
        self.trigger_save(window, cx);
    }

    pub(crate) fn resolve_unsaved_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.recovery_handle();
        let Some(action) = self.state.confirm_discard_for_pending(handle.as_ref()) else {
            cx.notify();
            return;
        };
        self.execute_pending_lifecycle_action(action, window, cx);
    }

    pub(super) fn execute_pending_lifecycle_action(
        &mut self,
        action: PendingLifecycleAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            PendingLifecycleAction::CloseWindow => {
                crate::ui::dialogs::persist_and_close_all_dialog_windows(self, window, cx);
                self.state.close_confirmed = true;
                window.remove_window();
            }
            PendingLifecycleAction::NewBlankDocument => self.apply_new_blank_now(window, cx),
            PendingLifecycleAction::OpenDocument { path: Some(path) } => {
                self.apply_picked_file(FileDialogKind::Open, &path, window, cx);
            }
            PendingLifecycleAction::OpenAsCopy { path } => {
                self.apply_open_as_copy(&path, window, cx);
            }
            PendingLifecycleAction::OpenDocument { path: None } => {
                self.open_native_multi_file_dialog(FileDialogKind::Open, window, cx);
            }
            PendingLifecycleAction::NewFromTemplate { path: Some(path) } => {
                self.apply_picked_file(FileDialogKind::NewFromTemplate, &path, window, cx);
            }
            PendingLifecycleAction::NewFromTemplate { path: None } => {
                self.open_native_file_dialog(FileDialogKind::NewFromTemplate, window, cx);
            }
            PendingLifecycleAction::CreateMasterDocument { paths } => {
                self.apply_create_master_from_library(&paths, window, cx);
            }
            PendingLifecycleAction::ShowStartScreen => {
                if self.state.is_dirty() {
                    let _ = execute_new_blank_document(&mut self.state);
                    self.reset_document_switch_caches();
                }
                self.open_start_screen_now(window, cx);
            }
            PendingLifecycleAction::LaunchDownloadedUpdate { installer_path } => {
                self.launch_update_and_close(
                    &installer_path,
                    crate::updater::GITHUB_RELEASES_WEB_URL,
                    window,
                    cx,
                );
            }
        }
    }

    pub(crate) fn restore_recovery_draft(
        &mut self,
        doc_id: &DocumentId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let recovery_dir = self.state.profile.recovery_dir();
        let handle = self.recovery_handle();
        match restore_draft_as_untitled_in_sandbox(
            &recovery_dir,
            doc_id,
            &self.state.session,
            handle,
        ) {
            Ok((mut restored, warnings)) => {
                let _ = sync_profile_custom_dictionary(&self.state.profile, &mut restored);
                let _ = sync_profile_user_dictionaries(&self.state.profile, &mut restored);
                sync_profile_proofing_settings(&self.state.settings, &mut restored);
                self.state.session = restored;
                self.state.template_update = rocx_store::TemplateUpdateOutcome::NoAttachedTemplate;
                self.state.dismissed_banners.reset();
                self.state.close_confirmed = false;
                self.state.last_master_offer_evaluated_doc_id = None;
                self.state
                    .chrome
                    .pending_recovery_drafts
                    .retain(|draft| &draft.doc_id != doc_id);
                if self.state.chrome.pending_recovery_drafts.is_empty() {
                    self.state.chrome.active_dialog = ActiveDialog::None;
                }
                if warnings.is_empty() {
                    self.state.chrome.set_status_banner(
                        crate::state::StatusBannerKind::Success,
                        "Recovered draft opened as Untitled. Save As to keep changes.",
                    );
                } else {
                    self.state.chrome.set_status_banner(
                        crate::state::StatusBannerKind::Warning,
                        warnings.join("; "),
                    );
                }
                self.reset_document_switch_caches();
                self.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
            }
            Err(err) => {
                self.dialog_host.recovery_error = Some(err.to_string());
                self.state
                    .chrome
                    .set_status_banner(crate::state::StatusBannerKind::Error, err.to_string());
            }
        }
        cx.notify();
    }

    pub(crate) fn discard_recovery_draft(&mut self, doc_id: &DocumentId, cx: &mut Context<Self>) {
        let recovery_dir = self.state.profile.recovery_dir();
        match discard_recoverable_draft_in_sandbox(
            &recovery_dir,
            doc_id,
            self.state.session.sandbox(),
        ) {
            Ok(()) => {
                self.state
                    .chrome
                    .pending_recovery_drafts
                    .retain(|draft| &draft.doc_id != doc_id);
                if self.state.chrome.pending_recovery_drafts.is_empty() {
                    self.state.chrome.active_dialog = ActiveDialog::None;
                }
            }
            Err(err) => {
                self.dialog_host.recovery_error = Some(err.to_string());
                self.state
                    .chrome
                    .set_status_banner(crate::state::StatusBannerKind::Error, err.to_string());
            }
        }
        cx.notify();
    }

    pub(crate) fn dismiss_recovery_prompt(&mut self, cx: &mut Context<Self>) {
        self.state.chrome.active_dialog = ActiveDialog::None;
        cx.notify();
    }

    pub(crate) fn open_native_file_dialog(
        &mut self,
        kind: FileDialogKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let default_dir =
            if kind == FileDialogKind::NewFromTemplate && self.state.chrome.start_screen.visible {
                crate::native_io::confined_templates_dir_for_language(
                    &self.state.profile,
                    self.state.session.sandbox(),
                    self.gallery_language(),
                )
            } else {
                default_open_dir_for_kind(&self.state, kind)
            };
        let cat = rocx_i18n::catalog(self.state.session.locale());
        let title = open_dialog_title(kind, cat);
        let dialog = build_async_file_dialog(
            self.state.session.locale(),
            kind,
            &title,
            default_dir.as_deref(),
            None,
            Some(window),
        );
        let fut = dialog.pick_file();
        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let picked = fut.await;
            cx.update(|app| {
                dispatch_picked_file_to_window(
                    &win_handle,
                    &weak,
                    kind,
                    picked.map(|h| h.path().to_path_buf()),
                    app,
                );
            });
        })
        .detach();
    }

    pub(crate) fn open_native_multi_file_dialog(
        &mut self,
        kind: FileDialogKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let default_dir = default_open_dir_for_kind(&self.state, kind);
        let cat = rocx_i18n::catalog(self.state.session.locale());
        let title = open_dialog_title(kind, cat);
        let dialog = build_async_file_dialog(
            self.state.session.locale(),
            kind,
            &title,
            default_dir.as_deref(),
            None,
            Some(window),
        );
        let fut = dialog.pick_files();
        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let picked = fut.await;
            let paths: Vec<PathBuf> = picked
                .map(|handles| {
                    handles
                        .into_iter()
                        .map(|h| h.path().to_path_buf())
                        .collect()
                })
                .unwrap_or_default();
            cx.update(|app| {
                dispatch_picked_files_to_window(&win_handle, &weak, kind, paths, app);
            });
        })
        .detach();
    }

    pub(crate) fn open_native_folder_dialog_for_batch_export(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let cat = rocx_i18n::catalog(self.state.session.locale());
        let title = cat.translate("dialogs.batchExport.targetFolder");
        let current_dir = self.dialog_host.batch_export.output_dir.trim();
        let initial_dir = if !current_dir.is_empty() && Path::new(current_dir).is_dir() {
            Some(PathBuf::from(current_dir))
        } else {
            crate::native_io::default_batch_export_dir(&self.state.session)
        };
        let mut dialog = rfd::AsyncFileDialog::new()
            .set_title(&title)
            .set_parent(window);
        if let Some(dir) = initial_dir.as_deref().filter(|p| p.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        let fut = dialog.pick_folder();
        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let picked = fut.await;
            cx.update(|app| {
                if let Some(view_entity) = weak.upgrade() {
                    view_entity.update(app, |view, _| {
                        view.async_file_dialog_active = false;
                    });
                }
                if let Some(path) = picked.map(|h| h.path().to_path_buf()) {
                    let _ = win_handle.update(app, |_, window, app| {
                        if let Some(view_entity) = weak.upgrade() {
                            view_entity.update(app, |view, cx| {
                                let dir_str = path.to_string_lossy().into_owned();
                                view.dialog_host.batch_export.output_dir = dir_str.clone();
                                view.dialog_host.batch_export.validation_error = None;
                                view.dialog_host.set_input_text(
                                    "batch_export.dir",
                                    &dir_str,
                                    window,
                                    cx,
                                );
                                cx.notify();
                            });
                        }
                    });
                }
            });
        })
        .detach();
    }

    pub(crate) fn open_native_folder_dialog_for_mail_merge(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let cat = rocx_i18n::catalog(self.state.session.locale());
        let title = cat.translate("dialogs.mailMerge.pickOutputFolder");
        let current_raw = self.dialog_host.mail_merge.output_path.trim();
        let current_path = (!current_raw.is_empty()).then(|| Path::new(current_raw));
        let initial_dir = current_path.and_then(|p| {
            if p.is_dir() {
                Some(p.to_path_buf())
            } else {
                p.parent()
                    .filter(|parent| parent.is_dir())
                    .map(Path::to_path_buf)
            }
        });
        let mut dialog = rfd::AsyncFileDialog::new()
            .set_title(&title)
            .set_parent(window);
        if let Some(dir) = initial_dir.as_deref().filter(|p| p.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        let fut = dialog.pick_folder();
        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let picked = fut.await;
            cx.update(|app| {
                if let Some(view_entity) = weak.upgrade() {
                    view_entity.update(app, |view, _| {
                        view.async_file_dialog_active = false;
                    });
                }
                if let Some(path) = picked.map(|h| h.path().to_path_buf()) {
                    let _ = win_handle.update(app, |_, window, app| {
                        if let Some(view_entity) = weak.upgrade() {
                            view_entity.update(app, |view, cx| {
                                let mode_id = view.dialog_host.mail_merge.output_mode_str();
                                let next_path =
                                    dialogs::mail_merge_dialog::apply_picked_output_folder(
                                        &view.dialog_host.mail_merge.output_path,
                                        mode_id,
                                        &path,
                                    );
                                view.dialog_host.mail_merge.output_path = next_path.clone();
                                view.dialog_host.mail_merge.error_message = None;
                                view.dialog_host.set_input_text(
                                    "mail_merge.output_path",
                                    &next_path,
                                    window,
                                    cx,
                                );
                                cx.notify();
                            });
                        }
                    });
                }
            });
        })
        .detach();
    }

    pub(super) fn open_native_save_dialog(
        &mut self,
        as_template: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mode = if as_template {
            SaveDialogMode::Template
        } else {
            SaveDialogMode::Default
        };
        self.open_native_save_dialog_with_mode(mode, window, cx);
    }

    pub(super) fn open_native_save_dialog_with_mode(
        &mut self,
        mode: SaveDialogMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let (as_template, mut target) = match mode {
            SaveDialogMode::ForceDocx => (false, default_docx_save_target(&self.state.session)),
            SaveDialogMode::Template => (
                true,
                default_save_target_for_session(&self.state.session, &self.state.profile, true),
            ),
            SaveDialogMode::Default => (
                false,
                default_save_target_for_session(&self.state.session, &self.state.profile, false),
            ),
        };
        if as_template {
            target.directory = target.directory.filter(|dir| {
                crate::native_io::prepare_template_directory(
                    &self.state.profile,
                    self.state.session.sandbox(),
                    dir,
                )
            });
        }
        let title = rocx_i18n::catalog(self.state.session.locale()).translate(if as_template {
            "desktop.saveAsTemplate"
        } else {
            "desktop.fileSaveAs"
        });
        let dialog = build_async_file_dialog(
            self.state.session.locale(),
            target.kind,
            &title,
            target.directory.as_deref(),
            Some(&target.file_name),
            Some(window),
        );
        let fut = dialog.save_file();
        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let picked = fut.await;
            cx.update(|app| {
                dispatch_save_path_to_window(
                    &win_handle,
                    &weak,
                    picked.map(|h| h.path().to_path_buf()),
                    as_template,
                    app,
                );
            });
        })
        .detach();
    }

    pub(super) fn open_native_export_dialog(
        &mut self,
        format: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let target = default_export_target(&self.state.session, format);
        let cat = rocx_i18n::catalog(self.state.session.locale());
        let title_key = match format {
            "pdf" => "nativeDialog.exportPdf",
            "odt" => "nativeDialog.exportOdt",
            "fodt" => "nativeDialog.exportFodt",
            "hwpx" => "nativeDialog.exportHwpx",
            "rtf" => "nativeDialog.exportRtf",
            "txt" => "nativeDialog.exportTxt",
            "html" | "htm" => "nativeDialog.exportHtml",
            "epub" => "nativeDialog.exportEpub",
            _ => "nativeDialog.exportMarkdown",
        };
        let title = cat.translate(title_key);
        let dialog = build_async_file_dialog(
            self.state.session.locale(),
            target.kind,
            &title,
            target.directory.as_deref(),
            Some(&target.file_name),
            Some(window),
        );
        let fut = dialog.save_file();
        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let picked = fut.await;
            cx.update(|app| {
                dispatch_export_path_to_window(
                    &win_handle,
                    &weak,
                    picked.map(|h| h.path().to_path_buf()),
                    format,
                    app,
                );
            });
        })
        .detach();
    }

    pub(crate) fn open_native_redacted_pdf_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let target = default_export_target(&self.state.session, "pdf");
        let stem_name = target
            .file_name
            .strip_suffix(".pdf")
            .map_or_else(|| target.file_name.clone(), |s| format!("{s}-redacted.pdf"));
        let cat = rocx_i18n::catalog(self.state.session.locale());
        let title = cat.translate("nativeDialog.exportRedactedPdf");
        let dialog = build_async_file_dialog(
            self.state.session.locale(),
            FileDialogKind::ExportRedactedPdf,
            &title,
            target.directory.as_deref(),
            Some(&stem_name),
            Some(window),
        );
        let fut = dialog.save_file();
        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let picked = fut.await;
            cx.update(|app| {
                dispatch_redacted_pdf_path_to_window(
                    &win_handle,
                    &weak,
                    picked.map(|h| h.path().to_path_buf()),
                    app,
                );
            });
        })
        .detach();
    }

    pub(crate) fn open_native_export_compliance_pack_dialog(
        &mut self,
        pack_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let dir = self.state.profile.compliance_dir();
        let start_dir = dir.is_dir().then_some(dir);
        let default_name = format!("{pack_id}.json");
        let cat = rocx_i18n::catalog(self.state.session.locale());
        let title = cat.translate("compliance.exportPack");
        let dialog = build_async_file_dialog(
            self.state.session.locale(),
            FileDialogKind::ExportCompliancePack,
            &title,
            start_dir.as_deref(),
            Some(&default_name),
            Some(window),
        );
        let fut = dialog.save_file();
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let picked = fut.await;
            cx.update(|app| {
                let _ = weak.update(app, |view, cx| {
                    view.async_file_dialog_active = false;
                    if let Some(handle) = picked {
                        dialogs::compliance_dialog::apply_exported_compliance_pack_file(
                            view,
                            &pack_id,
                            handle.path(),
                            cx,
                        );
                    } else {
                        cx.notify();
                    }
                });
            });
        })
        .detach();
    }

    pub(crate) fn open_native_extract_media_dialog(
        &mut self,
        node_id: u64,
        default_filename: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let default_dir = default_open_dir_for_kind(&self.state, FileDialogKind::ExtractMedia);
        let dialog = build_async_file_dialog(
            self.state.session.locale(),
            FileDialogKind::ExtractMedia,
            &rocx_i18n::catalog(self.state.session.locale())
                .translate("dialogs.mediaOle.extractButton"),
            default_dir.as_deref(),
            Some(default_filename),
            Some(window),
        );
        let fut = dialog.save_file();
        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let picked = fut.await;
            cx.update(|app| {
                dispatch_extract_media_path_to_window(
                    &win_handle,
                    &weak,
                    node_id,
                    picked.map(|h| h.path().to_path_buf()),
                    app,
                );
            });
        })
        .detach();
    }

    pub(super) fn apply_picked_file(
        &mut self,
        kind: FileDialogKind,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if kind == FileDialogKind::CompareDocx {
            if let Some(target) = self.dialog_host.compare_browse_target.take() {
                dialogs::compare_dialog::apply_picked_compare_file(self, target, path, window, cx);
            }
            return;
        }
        if kind == FileDialogKind::MailMergeData {
            dialogs::mail_merge_dialog::apply_picked_data_source_file(
                self,
                path.to_path_buf(),
                window,
                cx,
            );
            return;
        }
        if kind == FileDialogKind::MergeDocx {
            if let Some(target) = self.dialog_host.merge_browse_target.take() {
                dialogs::compare_dialog::apply_picked_merge_file(self, target, path, window, cx);
            }
            return;
        }
        if kind == FileDialogKind::WatermarkImage {
            dialogs::formatting_dialogs::apply_picked_watermark_image(self, path, window, cx);
            return;
        }
        if kind == FileDialogKind::MasterSubDoc {
            dialogs::formatting_dialogs::apply_picked_master_subdocs(
                self,
                &[path.to_path_buf()],
                window,
                cx,
            );
            return;
        }
        if kind == FileDialogKind::MasterTemplate {
            match self.state.session.sandbox().resolve_read_path(path) {
                Ok(resolved) => {
                    let text = resolved.to_string_lossy().into_owned();
                    self.dialog_host.master_apply_template.template_path = text.clone();
                    self.dialog_host.master_apply_template.validation_error = None;
                    self.dialog_host.master_apply_template.status_summary = None;
                    self.dialog_host
                        .set_input_text("master_template.path", &text, window, cx);
                }
                Err(err) => {
                    self.dialog_host.master_apply_template.validation_error = Some(err.to_string());
                }
            }
            cx.notify();
            return;
        }
        if matches!(
            kind,
            FileDialogKind::OleAttachment
                | FileDialogKind::EmbeddedMedia
                | FileDialogKind::MediaPoster
        ) {
            dialogs::formatting_dialogs::apply_picked_media_ole_file(self, kind, path, window, cx);
            return;
        }
        if matches!(
            kind,
            FileDialogKind::InstallDictionary | FileDialogKind::InstallDictionaryDic
        ) {
            dialogs::shell_dialogs::apply_picked_dictionary_file(self, kind, path, window, cx);
            return;
        }
        if kind == FileDialogKind::InstallCompliancePack {
            dialogs::compliance_dialog::apply_picked_compliance_pack_file(self, path, window, cx);
            return;
        }
        if kind == FileDialogKind::ImportEditionLicense {
            dialogs::proofing_templates::apply_picked_edition_license_file(self, path, window, cx);
            return;
        }
        if kind == FileDialogKind::Concordance {
            match execute_apply_concordance(&mut self.state, path) {
                Ok(()) => {
                    self.state.chrome.clear_status_banner();
                    self.invalidate_document_caches();
                    if self.state.chrome.active_dialog == ActiveDialog::InsertIndex {
                        self.dialog_host
                            .insert_index
                            .refresh_from_session(&mut self.state.session);
                    }
                    self.canvas_view
                        .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                }
                Err(err) => {
                    if self.state.chrome.active_dialog == ActiveDialog::InsertIndex {
                        self.dialog_host.insert_index.validation_error = Some(err.to_string());
                    } else {
                        self.state.chrome.set_status_banner(
                            crate::state::StatusBannerKind::Error,
                            err.to_string(),
                        );
                    }
                }
            }
            cx.notify();
            return;
        }
        let result = match kind {
            FileDialogKind::Open => execute_open_file(&mut self.state, path).map(|_| ()),
            FileDialogKind::NewFromTemplate => execute_new_from_template(&mut self.state, path),
            FileDialogKind::InsertImage => execute_insert_image(&mut self.state, path),
            FileDialogKind::ReplaceImage => {
                execute_replace_image(&mut self.state, path, self.replace_image_preserve_size)
            }
            FileDialogKind::ImportStyles => execute_import_styles(&mut self.state, path),
            _ => Ok(()),
        };
        match result {
            Ok(()) => {
                self.state.chrome.clear_status_banner();
                let focus_target = if is_document_switch_file_dialog(kind) {
                    let target = dismiss_start_screen_state(&mut self.state.chrome);
                    self.reset_document_switch_caches();
                    target
                } else {
                    self.invalidate_document_caches();
                    if matches!(
                        kind,
                        FileDialogKind::InsertImage | FileDialogKind::ReplaceImage
                    ) && self.state.chrome.active_dialog == ActiveDialog::None
                    {
                        Some(BackstageFocusTarget::Canvas)
                    } else {
                        None
                    }
                };
                self.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                self.apply_backstage_focus(focus_target, window, cx);
            }
            Err(err) => {
                self.state
                    .chrome
                    .set_status_banner(crate::state::StatusBannerKind::Error, err.to_string());
            }
        }
        cx.notify();
    }

    pub(super) fn launch_paths_in_new_editors(&mut self, paths: &[PathBuf]) {
        self.launch_paths_in_new_editors_with_mode(paths, false);
    }

    pub(super) fn launch_copy_paths_in_new_editors(&mut self, paths: &[PathBuf]) {
        self.launch_paths_in_new_editors_with_mode(paths, true);
    }

    pub(super) fn launch_paths_in_new_editors_with_mode(
        &mut self,
        paths: &[PathBuf],
        as_copy: bool,
    ) {
        let (opened, errors) = if as_copy {
            dialogs::multi_open_dialog::open_files_as_copy_in_new_editors(
                &self.state,
                paths,
                spawn_sdi_window,
            )
        } else {
            dialogs::multi_open_dialog::open_files_in_new_editors(
                &self.state,
                paths,
                spawn_sdi_window,
            )
        };
        let kind = if errors.is_empty() {
            crate::state::StatusBannerKind::Success
        } else if opened > 0 {
            crate::state::StatusBannerKind::Warning
        } else {
            crate::state::StatusBannerKind::Error
        };
        self.state.chrome.set_status_banner(
            kind,
            dialogs::multi_open_dialog::format_opened_editors_banner(
                self.state.session.locale(),
                opened,
                &errors,
            ),
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn open_native_edition_path_dialog(
        &mut self,
        panel_id: String,
        callback_cmd_id: String,
        title: String,
        filters: Vec<(String, Vec<String>)>,
        save_mode: bool,
        directory_only: bool,
        default_filename: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let mut dialog = rfd::AsyncFileDialog::new()
            .set_title(&title)
            .set_parent(window);
        if let Some(dir) = self
            .state
            .session
            .lifecycle()
            .source_path
            .as_deref()
            .and_then(Path::parent)
            .filter(|p| p.is_dir())
        {
            dialog = dialog.set_directory(dir);
        }
        if !directory_only {
            for (label, exts) in &filters {
                let refs: Vec<&str> = exts.iter().map(String::as_str).collect();
                dialog = dialog.add_filter(label, &refs);
            }
            if save_mode && let Some(name) = default_filename.as_deref() {
                dialog = dialog.set_file_name(name);
            }
        }
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let picked = if directory_only {
                dialog.pick_folder().await
            } else if save_mode {
                dialog.save_file().await
            } else {
                dialog.pick_file().await
            };
            let chosen = picked.map(|h| {
                let path = h.path().to_path_buf();
                if directory_only
                    && let Some(fname) = default_filename.as_deref()
                    && !fname.is_empty()
                {
                    path.join(fname)
                } else {
                    path
                }
            });
            cx.update(|app| {
                let _ = weak.update(app, |view, cx| {
                    view.async_file_dialog_active = false;
                    if let Some(path) = chosen {
                        let mut values = std::collections::BTreeMap::new();
                        values.insert("value".to_owned(), path.to_string_lossy().into_owned());
                        let outcome = {
                            let ctx = crate::launcher::EditionActionContext {
                                session: &mut view.state.session,
                                profile: &view.state.profile,
                                values: &values,
                            };
                            view.state.edition_hooks.execute_side_panel_command(
                                &panel_id,
                                &callback_cmd_id,
                                ctx,
                            )
                        };
                        match outcome {
                            Ok(out) => {
                                if let Some(msg) = out.status_message {
                                    view.state.chrome.set_status_banner(
                                        crate::state::StatusBannerKind::Success,
                                        msg,
                                    );
                                }
                                view.state.sync_chrome_from_session();
                            }
                            Err(err) => {
                                view.state
                                    .chrome
                                    .set_status_banner(crate::state::StatusBannerKind::Error, err);
                            }
                        }
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn open_native_edition_field_path_dialog(
        &mut self,
        field_id: String,
        input_key: &'static str,
        filters: Vec<(String, Vec<String>)>,
        save_mode: bool,
        directory_only: bool,
        default_filename: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let mut dialog = rfd::AsyncFileDialog::new().set_parent(window);
        let template_dir = if field_id == "template_path" && !save_mode && !directory_only {
            crate::native_io::confined_templates_dir_for_language(
                &self.state.profile,
                self.state.session.sandbox(),
                self.gallery_language(),
            )
        } else {
            None
        };
        let selected_dir = self
            .dialog_host
            .edition_action
            .values
            .get(&field_id)
            .filter(|value| !save_mode && !value.is_empty())
            .map(Path::new)
            .and_then(|p| if directory_only { Some(p) } else { p.parent() })
            .filter(|p| p.is_absolute())
            .and_then(|p| self.state.session.sandbox().resolve_read_dir(p).ok())
            .filter(|p| p.is_dir());
        if let Some(dir) = template_dir
            .as_deref()
            .filter(|p| p.is_dir())
            .or(selected_dir.as_deref())
            .or_else(|| {
                self.state
                    .session
                    .lifecycle()
                    .source_path
                    .as_deref()
                    .and_then(Path::parent)
                    .filter(|p| p.is_dir())
            })
        {
            dialog = dialog.set_directory(dir);
        }
        if !directory_only {
            for (label, exts) in &filters {
                let refs: Vec<&str> = exts.iter().map(String::as_str).collect();
                dialog = dialog.add_filter(label, &refs);
            }
            if save_mode && let Some(name) = default_filename.as_deref() {
                dialog = dialog.set_file_name(name);
            }
        }
        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let picked = if directory_only {
                dialog.pick_folder().await
            } else if save_mode {
                dialog.save_file().await
            } else {
                dialog.pick_file().await
            };
            let chosen = picked.map(|h| {
                let path = h.path().to_path_buf();
                if directory_only
                    && let Some(fname) = default_filename.as_deref()
                    && !fname.is_empty()
                {
                    path.join(fname)
                } else {
                    path
                }
            });
            cx.update(|app| {
                let mut input_update = None;
                let _ = weak.update(app, |view, cx| {
                    view.async_file_dialog_active = false;
                    if let Some(path) = chosen {
                        let value = path.to_string_lossy().into_owned();
                        view.dialog_host
                            .edition_action
                            .set_value(&field_id, value.clone());
                        if let Some(input) = view.dialog_host.inputs.get(input_key).cloned() {
                            let target_win =
                                view.dialog_host.dialog_window_handle.unwrap_or(win_handle);
                            input_update = Some((target_win, input, value));
                        }
                    }
                    cx.notify();
                });
                if let Some((target_win, input, value)) = input_update {
                    let _ = target_win.update(app, |_, w, cx| {
                        input.update(cx, |inp, cx| inp.set_value(value, w, cx));
                    });
                }
            });
        })
        .detach();
    }
}
