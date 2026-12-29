use super::*;

impl AppWorkspaceView {
    pub(crate) fn handle_multi_open_selection(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = dialogs::multi_open_dialog::dedup_paths_preserving_order(paths);
        if paths.is_empty() {
            cx.notify();
            return;
        }
        if paths.len() == 1 {
            self.apply_picked_file(FileDialogKind::Open, &paths[0], window, cx);
            return;
        }
        if self
            .state
            .chrome
            .feature_visibility
            .is_enabled(crate::feature_groups::FeatureGroup::LargeDocuments)
        {
            self.dialog_host.multi_open_prompt =
                dialogs::multi_open_dialog::MultiOpenPromptDialogState::from_paths(paths);
            self.state.chrome.active_dialog = ActiveDialog::MultiOpenPrompt;
            self.sync_active_dialog_to_window(window, cx);
            cx.notify();
        } else {
            self.launch_paths_in_new_editors(&paths);
            if self.state.chrome.backstage_open {
                self.close_backstage(window, cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn confirm_multi_open_create_master(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = self.dialog_host.multi_open_prompt.paths.clone();
        match dialogs::multi_open_dialog::create_master_document_from_files(&mut self.state, &paths)
        {
            Ok((count, master_state)) => {
                self.dialog_host.master_document = master_state;
                self.state.chrome.backstage_open = false;
                let focus_target = dismiss_start_screen_state(&mut self.state.chrome);
                self.reset_document_switch_caches();
                self.state.sync_chrome_from_session();
                self.state.chrome.active_dialog = ActiveDialog::None;
                self.sync_active_dialog_to_window(window, cx);
                if let Some(ws_handle) = self
                    .dialog_host
                    .workspace_window_handle
                    .filter(|h| *h != window.window_handle())
                {
                    let weak = cx.entity().downgrade();
                    cx.defer(move |app| {
                        let _ = ws_handle.update(app, |_, ws_win, app| {
                            let _ = weak.update(app, |view, ws_cx| {
                                view.canvas_view.update(ws_cx, |cv, cv_cx| {
                                    cv.notify_ime_and_selection(ws_win, cv_cx);
                                });
                                view.apply_backstage_focus(focus_target, ws_win, ws_cx);
                            });
                        });
                    });
                } else {
                    self.canvas_view
                        .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                    self.apply_backstage_focus(focus_target, window, cx);
                }
                self.state.chrome.set_status_banner(
                    crate::state::StatusBannerKind::Success,
                    dialogs::multi_open_dialog::format_created_master_banner(
                        self.state.session.locale(),
                        count,
                    ),
                );
                cx.notify();
            }
            Err(err) => {
                self.dialog_host.multi_open_prompt.validation_error = Some(err);
                cx.notify();
            }
        }
    }

    pub(crate) fn confirm_multi_open_in_new_editors(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = self.dialog_host.multi_open_prompt.paths.clone();
        self.launch_paths_in_new_editors(&paths);
        self.state.chrome.active_dialog = ActiveDialog::None;
        self.sync_active_dialog_to_window(window, cx);
        cx.notify();
    }

    pub(crate) fn retry_pending_sandbox_open(
        &mut self,
        tier: rocx_sandbox::RetryTier,
        skip_embedded_media: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self
            .state
            .pending_sandbox_retry
            .as_ref()
            .map(|pending| pending.path.clone())
        else {
            return;
        };
        match execute_open_file_with_retry(&mut self.state, &path, tier, skip_embedded_media) {
            Ok(_) => {
                self.state.chrome.clear_status_banner();
                self.state.chrome.backstage_open = false;
                let focus_target = dismiss_start_screen_state(&mut self.state.chrome);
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

    pub(super) fn apply_saved_file(
        &mut self,
        path: &Path,
        as_template: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !as_template {
            let staged = if is_markdown_path(path) {
                self.state
                    .stage_markdown_save_if_lossy(MarkdownSaveMode::SaveAs {
                        path: path.to_path_buf(),
                    })
            } else if is_odt_path(path) || crate::native_io::is_fodt_path(path) {
                self.state.stage_odt_save_if_lossy(OdtSaveMode::SaveAs {
                    path: path.to_path_buf(),
                })
            } else if is_hwpx_path(path) {
                self.state
                    .stage_lossy_export_with_mode(Some(path), "hwpx", ExportLossMode::SaveAs)
            } else {
                false
            };
            if staged {
                self.schedule_dialog_sync(window, cx);
                return;
            }
        }
        if self.state.stage_languages_overview_if_multilingual(
            crate::state::LanguageSaveMode::SaveAs {
                path: path.to_path_buf(),
                as_template,
            },
        ) {
            self.schedule_dialog_sync(window, cx);
            return;
        }
        self.commit_save_as_file(path, as_template, window, cx);
    }

    pub(super) fn commit_save_as_file(
        &mut self,
        path: &Path,
        as_template: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match execute_save_as_detailed(&mut self.state, path, as_template) {
            Ok(outcome) => self.finish_committed_save(&outcome, window, cx),
            Err(err) => {
                self.state
                    .chrome
                    .set_status_banner(crate::state::StatusBannerKind::Error, err.to_string());
                self.state.pending_lifecycle_action = None;
            }
        }
        cx.notify();
    }

    pub(super) fn apply_exported_file(
        &mut self,
        path: &Path,
        format: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_md_export =
            format.eq_ignore_ascii_case("md") || format.eq_ignore_ascii_case("markdown");
        let is_odt_export = format.eq_ignore_ascii_case("odt");
        let staged = if is_md_export {
            self.state
                .stage_markdown_save_if_lossy(MarkdownSaveMode::Export {
                    path: path.to_path_buf(),
                })
        } else if is_odt_export {
            self.state.stage_odt_save_if_lossy(OdtSaveMode::Export {
                path: path.to_path_buf(),
            })
        } else {
            self.state.stage_export_loss_if_lossy(path, format)
        };
        if staged {
            self.schedule_dialog_sync(window, cx);
            return;
        }
        self.commit_exported_file(path, format, cx);
    }

    pub(super) fn commit_exported_file(
        &mut self,
        path: &Path,
        format: &str,
        cx: &mut Context<Self>,
    ) {
        match execute_export(&mut self.state, path, format) {
            Ok(written) => {
                self.state.chrome.set_status_banner(
                    crate::state::StatusBannerKind::Success,
                    format!("Exported to {}", written.display()),
                );
            }
            Err(err) => {
                self.state
                    .chrome
                    .set_status_banner(crate::state::StatusBannerKind::Error, err.to_string());
            }
        }
        cx.notify();
    }

    pub(super) fn maybe_start_background_tasks(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.restart_auto_save_task(cx);
        self.ensure_edition_scheduler_task(cx);
        if !self.recovery_scan_started {
            self.recovery_scan_started = true;
            let recovery_dir = self.state.profile.recovery_dir();
            let sandbox = self.state.session.sandbox().clone();
            if recovery_dir_allowed_by_sandbox(&sandbox, &recovery_dir) {
                let win_handle = window.window_handle();
                let weak = cx.entity().downgrade();
                cx.spawn(async move |_, cx| {
                    let drafts = cx
                        .background_executor()
                        .spawn(async move {
                            scan_recoverable_drafts_in_sandbox(&recovery_dir, &sandbox)
                        })
                        .await;
                    if let Ok(found) = drafts
                        && !found.is_empty()
                    {
                        cx.update(|app| {
                            let _ = win_handle.update(app, |_, win, app| {
                                let _ = weak.update(app, |view, cx| {
                                    if view.state.chrome.active_dialog == ActiveDialog::None {
                                        view.state.chrome.pending_recovery_drafts = found;
                                        view.open_dialog_for_kind(
                                            ActiveDialog::RecoveryPrompt,
                                            win,
                                            cx,
                                        );
                                    }
                                });
                            });
                        });
                    }
                })
                .detach();
            }
        }

        if !self.control_poller_started && self.runtime.control.is_some() {
            self.control_poller_started = true;
            let weak = cx.entity().downgrade();
            cx.spawn(async move |_, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(16))
                        .await;
                    let keep_running = cx.update(|app| {
                        weak.update(app, |view, cx| view.poll_control_bridge(cx))
                            .unwrap_or(false)
                    });
                    if !keep_running {
                        break;
                    }
                }
            })
            .detach();
        }
        self.maybe_start_startup_update_check(window, cx);
    }

    pub(super) fn maybe_start_startup_update_check(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.startup_update_check_started || !self.state.check_updates_on_startup {
            return;
        }
        self.startup_update_check_started = true;
        let Some(os) = crate::updater::TargetOs::current() else {
            return;
        };
        let generation = self.dialog_host.update.check_generation;
        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let client = crate::updater::UreqUpdateClient::new();
                    crate::updater::check_for_updates(
                        &client,
                        env!("CARGO_PKG_VERSION"),
                        os,
                        std::env::consts::ARCH,
                    )
                })
                .await;
            cx.update(|app| {
                let _ = win_handle.update(app, |_, win, app| {
                    let _ = weak.update(app, |view, cx| {
                        let dismissed = view.state.settings.dismissed_update_version.clone();
                        if let Some(update) = view.dialog_host.update.evaluate_startup_check_result(
                            generation,
                            res,
                            dismissed.as_deref(),
                        ) {
                            if view.state.chrome.active_dialog == ActiveDialog::None {
                                view.dialog_host.update.phase =
                                    dialogs::update_dialog::UpdateDialogPhase::Available(update);
                                view.dialog_host.update.triggered_manually = false;
                                view.open_dialog_for_kind(ActiveDialog::UpdateCheck, win, cx);
                            } else {
                                view.dialog_host.update.pending_startup_update = Some(update);
                            }
                        }
                    });
                });
            });
        })
        .detach();
    }

    pub(crate) fn start_manual_update_check(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.state.chrome.updates_enabled {
            return;
        }
        if self.state.chrome.backstage_open {
            self.close_backstage(window, cx);
        }
        let Some(os) = crate::updater::TargetOs::current() else {
            return;
        };
        let generation = self.dialog_host.update.begin_manual_check();
        self.open_dialog_for_kind(ActiveDialog::UpdateCheck, window, cx);

        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let client = crate::updater::UreqUpdateClient::new();
                    crate::updater::check_for_updates(
                        &client,
                        env!("CARGO_PKG_VERSION"),
                        os,
                        std::env::consts::ARCH,
                    )
                })
                .await;
            cx.update(|app| {
                let _ = win_handle.update(app, |_, _win, app| {
                    let _ = weak.update(app, |view, cx| {
                        let cat = catalog(view.state.session.locale());
                        if view
                            .dialog_host
                            .update
                            .apply_manual_check_result(generation, res, cat)
                        {
                            cx.notify();
                        }
                    });
                });
            });
        })
        .detach();
    }

    pub(crate) fn skip_available_update(
        &mut self,
        version: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.settings.dismissed_update_version =
            crate::profile::sanitize_dismissed_update_version(Some(version));
        self.dialog_host.update.pending_startup_update = None;
        self.dialog_host.update.phase = dialogs::update_dialog::UpdateDialogPhase::Idle;
        let _ = self.state.sync_and_persist_settings();
        dialogs::close_active_modal(self, window, cx);
    }

    pub(crate) fn start_update_download(
        &mut self,
        update: crate::updater::AvailableUpdate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let updates_dir = match self.state.profile.ensure_updates_dir() {
            Ok(dir) => dir,
            Err(err) => {
                let cat = catalog(self.state.session.locale());
                let msg = cat
                    .format("update.downloadError", &[("reason", &err.to_string())])
                    .unwrap_or_else(|_| err.to_string());
                self.dialog_host.update.phase = dialogs::update_dialog::UpdateDialogPhase::Error {
                    message: msg,
                    release_url: update.html_url,
                };
                cx.notify();
                return;
            }
        };
        let total_bytes = update.installer_asset.as_ref().map_or(0, |a| a.size_bytes);
        let progress = crate::updater::DownloadProgress::new(total_bytes);
        self.dialog_host.update.active_download = Some(progress.clone());
        self.dialog_host.update.phase = dialogs::update_dialog::UpdateDialogPhase::Downloading {
            update: update.clone(),
            downloaded_bytes: 0,
            total_bytes,
        };
        cx.notify();

        let weak_poll = cx.entity().downgrade();
        let poll_progress = progress.clone();
        cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let keep = cx.update(|app| {
                    weak_poll
                        .update(app, |view, cx| {
                            if view.dialog_host.update.active_download.is_none()
                                || poll_progress.is_cancelled()
                            {
                                return false;
                            }
                            if let dialogs::update_dialog::UpdateDialogPhase::Downloading {
                                downloaded_bytes,
                                total_bytes,
                                ..
                            } = &mut view.dialog_host.update.phase
                            {
                                let (dl, tot) = poll_progress.snapshot();
                                *downloaded_bytes = dl;
                                if tot > 0 {
                                    *total_bytes = tot;
                                }
                                cx.notify();
                            }
                            true
                        })
                        .unwrap_or(false)
                });
                if !keep {
                    break;
                }
            }
        })
        .detach();

        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();
        let dl_update = update.clone();
        cx.spawn(async move |_, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let client = crate::updater::UreqUpdateClient::new();
                    crate::updater::download_and_verify_update(
                        &client,
                        &updates_dir,
                        &dl_update,
                        &progress,
                    )
                })
                .await;
            cx.update(|app| {
                let _ = win_handle.update(app, |_, win, app| {
                    let _ = weak.update(app, |view, cx| {
                        view.dialog_host.update.active_download = None;
                        match res {
                            Ok(installer_path) => {
                                view.proceed_with_downloaded_update(
                                    update,
                                    installer_path,
                                    win,
                                    cx,
                                );
                            }
                            Err(crate::updater::UpdateError::Cancelled) => {
                                view.dialog_host.update.phase =
                                    dialogs::update_dialog::UpdateDialogPhase::Available(update);
                                cx.notify();
                            }
                            Err(err) => {
                                let cat = catalog(view.state.session.locale());
                                let msg = cat
                                    .format("update.downloadError", &[("reason", &err.to_string())])
                                    .unwrap_or_else(|_| err.to_string());
                                view.dialog_host.update.phase =
                                    dialogs::update_dialog::UpdateDialogPhase::Error {
                                        message: msg,
                                        release_url: update.html_url,
                                    };
                                cx.notify();
                            }
                        }
                    });
                });
            });
        })
        .detach();
    }

    pub(crate) fn proceed_with_downloaded_update(
        &mut self,
        update: crate::updater::AvailableUpdate,
        installer_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .state
            .request_dirty_guard(PendingLifecycleAction::LaunchDownloadedUpdate {
                installer_path: installer_path.clone(),
            })
        {
            self.launch_update_and_close(&installer_path, &update.html_url, window, cx);
        } else {
            self.dialog_host.update.phase =
                dialogs::update_dialog::UpdateDialogPhase::ReadyToInstall {
                    update,
                    installer_path,
                };
            self.sync_active_dialog_to_window(window, cx);
            cx.notify();
        }
    }

    pub(crate) fn launch_update_and_close(
        &mut self,
        installer_path: &Path,
        release_url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match crate::updater::launch_downloaded_update(installer_path) {
            Ok(()) => {
                dialogs::persist_and_close_all_dialog_windows(self, window, cx);
                self.state.close_confirmed = true;
                window.remove_window();
            }
            Err(err) => {
                let cat = catalog(self.state.session.locale());
                let msg = cat
                    .format("update.launchError", &[("reason", &err.to_string())])
                    .unwrap_or_else(|_| err.to_string());
                self.dialog_host.update.phase = dialogs::update_dialog::UpdateDialogPhase::Error {
                    message: msg,
                    release_url: release_url.to_owned(),
                };
                self.open_dialog_for_kind(ActiveDialog::UpdateCheck, window, cx);
                cx.notify();
            }
        }
    }

    pub(crate) fn restart_auto_save_task(&mut self, cx: &mut Context<Self>) {
        let interval = self.state.settings.auto_save_interval;
        if self.auto_save_interval_active == Some(interval) {
            return;
        }
        self.auto_save_interval_active = Some(interval);
        self.auto_save_task = None;
        let Some(period) = interval.duration() else {
            return;
        };
        let weak = cx.entity().downgrade();
        self.auto_save_task = Some(cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor().timer(period).await;
                let keep_running = cx.update(|app| {
                    weak.update(app, |view, cx| {
                        view.run_auto_save_tick(cx);
                        true
                    })
                    .unwrap_or(false)
                });
                if !keep_running {
                    break;
                }
            }
        }));
    }

    pub(super) fn run_auto_save_tick(&mut self, cx: &mut Context<Self>) {
        let lc = self.state.session.lifecycle();
        if !should_auto_save_docx(
            self.state.settings.auto_save_interval,
            lc.dirty,
            lc.requires_save_as(),
            lc.opened_format.clone(),
            is_canvas_read_only(&self.state.session),
            self.async_file_dialog_active,
        ) {
            return;
        }
        match execute_save_direct_detailed(&mut self.state) {
            Ok(_) => {
                self.bump_version_history_epoch();
                cx.notify();
            }
            Err(err) => {
                self.state
                    .chrome
                    .set_status_banner(crate::state::StatusBannerKind::Error, err.to_string());
                cx.notify();
            }
        }
    }

    pub(crate) fn ensure_edition_scheduler_task(&mut self, cx: &mut Context<Self>) {
        if self.edition_scheduler_task.is_some() {
            return;
        }
        let weak = cx.entity().downgrade();
        self.edition_scheduler_task = Some(cx.spawn(async move |_, cx| {
            let mut delay = Duration::from_secs(5);
            loop {
                cx.background_executor().timer(delay).await;
                delay = Duration::from_secs(30);
                let keep_running = cx.update(|app| {
                    weak.update(app, |view, cx| {
                        view.run_edition_scheduler_tick(cx);
                        true
                    })
                    .unwrap_or(false)
                });
                if !keep_running {
                    break;
                }
            }
        }));
    }

    pub(super) fn run_edition_scheduler_tick(&mut self, cx: &mut Context<Self>) {
        if self.edition_background_in_flight {
            return;
        }
        let Some(job) = self
            .state
            .edition_hooks
            .scheduled_background_task(&self.state.session, &self.state.profile)
        else {
            return;
        };
        let lifetime = Arc::new(());
        let token = Arc::downgrade(&lifetime);
        self.edition_background_in_flight = true;
        self.edition_background_lifetime = Some(lifetime);
        let weak = cx.entity().downgrade();
        let task = cx
            .background_executor()
            .spawn(async move { (job.execute)(token) });
        cx.spawn(async move |_, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.edition_background_in_flight = false;
                view.edition_background_lifetime = None;
                if let Ok(res) = result
                    && !res.outcome.status_message.trim().is_empty()
                {
                    view.state.chrome.set_status_banner(
                        crate::state::StatusBannerKind::Success,
                        res.outcome.status_message,
                    );
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn poll_control_bridge(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(control) = self.runtime.control.as_mut() else {
            return false;
        };
        let effects = drain_control_bridge_into_state(control, &mut self.state);
        apply_version_pane_control_effects(
            effects,
            &mut self.version_refresh_epoch,
            &mut self.version_pane_key,
            &mut self.renaming_version_id,
            &mut self.version_focus_rename,
            &mut self.version_status_notice,
        );
        if effects.processed_change {
            if !self.state.chrome.is_panel_open(ActivePanel::Comments) {
                self.clear_comment_focus_and_inline_state();
            }
            self.drain_pending_compare_into_window(cx);
            if effects.clear_classic_popup {
                self.classic_menu.clear_popup();
            }
            if effects.direction_changed {
                self.sync_layout_direction(cx);
            }
            if effects.invalidate_caches {
                self.invalidate_document_caches();
            }
        }
        if effects.processed_change || effects.version_history_changed {
            cx.notify();
        }
        true
    }
}
