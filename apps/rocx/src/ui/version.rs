use super::*;

impl AppWorkspaceView {
    /// Opens an in-process untitled GPUI document window (`source_path: None`, zero temp files).
    pub fn open_untitled_package_window(
        &mut self,
        pkg: OoxmlPackage,
        display_name: String,
        initial_markup_mode: MarkupViewMode,
        cx: &mut Context<Self>,
    ) {
        let profile = self.state.profile.clone();
        let settings = self.state.settings.clone();
        let sandbox_active = self.state.sandbox_active;
        let fonts = Arc::clone(self.state.session.fonts_arc());
        let config = SessionConfig {
            document_id: None,
            font_registry: Some(fonts),
            discovery_mode: DiscoveryMode::BundledAndSystem,
            format_registry: None,
            locale: self.state.session.locale(),
            chrome_mode: self.state.session.chrome_mode(),
            view_mode: self.state.session.view_mode(),
            page_spread_mode: self.state.session.page_spread_mode(),
            hide_whitespace: self.state.session.hide_whitespace(),
            ui_theme_preference: self.state.session.ui_theme_preference(),
            dark_canvas: self.state.session.dark_canvas(),
            show_gridlines: self.state.session.show_gridlines(),
            snap_to_grid: self.state.session.snap_to_grid(),
            show_baseline_grid: self.state.session.show_baseline_grid(),
            show_boundaries: self.state.session.show_boundaries(),
            grid_config: self.state.session.grid_config(),
            zoom: self.state.session.zoom(),
            ui_scale: self.state.session.ui_scale(),
            show_style_spotlight: self.state.session.show_style_spotlight(),
            show_language_tags: self.state.session.show_language_tags(),
            ribbon_collapsed: self.state.session.ribbon_collapsed(),
            word_count_method: self.state.session.word_count_method(),
            allow_autorecover: self.state.session.lifecycle().allow_autorecover,
            recovery: self.recovery_handle(),
            reference_datetime: None,
            resource_limits: *self.state.session.resource_limits(),
            sandbox: self.state.session.sandbox().clone(),
            author: self.state.session.author().clone(),
            date_override: None,
            markup_mode: initial_markup_mode,
            markup_filter: self.state.session.markup_filter().clone(),
            version_store: self.state.session.version_store().cloned(),
            sandbox_loader: Some(Arc::clone(self.state.session.sandbox_loader())),
            security_providers: Some(self.state.session.security_providers().clone()),
            ..SessionConfig::default()
        };

        let mut new_session = match EditorSession::from_package(pkg, None, config) {
            Ok(session) => session,
            Err(err) => {
                self.state
                    .chrome
                    .set_status_banner(crate::state::StatusBannerKind::Error, err.to_string());
                cx.notify();
                return;
            }
        };
        new_session.lifecycle_mut().display_name = Some(display_name.clone());
        let _ = sync_profile_custom_dictionary(&profile, &mut new_session);
        let _ = sync_profile_user_dictionaries(&profile, &mut new_session);
        sync_profile_proofing_settings(&settings, &mut new_session);

        let new_state = DocumentWindowState::from_startup(
            new_session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            sandbox_active,
        );
        // Secondary windows share `RecoveryHandle` via `SessionConfig` and never own `ControlBridge`
        // or the primary `RecoveryCoordinator` (whose `Drop` shuts down the shared recovery worker).
        let new_runtime = WorkspaceRuntime {
            recovery: None,
            control: None,
        };
        let bounds = Bounds::centered(
            None,
            size(px(DEFAULT_WINDOW_WIDTH_PX), px(DEFAULT_WINDOW_HEIGHT_PX)),
            cx,
        );
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(display_name.into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let _ = self
            .dialog_host
            .suppress_workspace_reactivation_if_dialog_open();
        let smoke_ms = self.smoke_exit_ms;
        let weak = cx.entity().downgrade();
        // Defer secondary OS window creation so parent focus-out handlers cannot double-lease
        // `AppWorkspaceView` while `self` is still borrowed.
        cx.defer(move |app| {
            let open_task = gpui_kit::open_window(options, app, move |new_win, cx| {
                let view = cx.new(|cx| {
                    AppWorkspaceView::new_with_runtime(new_state, new_runtime, smoke_ms, cx)
                });
                let canvas_focus = view.read(cx).canvas_view.read(cx).focus_handle(cx);
                let new_weak = view.downgrade();
                // Defer activation/focus until after the initial draw so the focus handle is
                // registered, `DestroyWindow` on any closing modal dialog has already been
                // queued, and the Windows synthetic-Alt guard window starts right at activation.
                new_win.defer(cx, move |win, app| {
                    let _ = new_weak.update(app, |ws, _| {
                        #[cfg(target_os = "windows")]
                        ws.alt_tracker.ignore_synthetic_alt();
                    });
                    win.activate_window();
                    win.focus(&canvas_focus, app);
                });
                view
            });
            app.spawn(async move |cx| match open_task.await {
                Ok(_) => {
                    cx.update(|app| app.activate(true));
                }
                Err(err) => {
                    cx.update(|app| {
                        let _ = weak.update(app, |ws, ws_cx| {
                            ws.state.chrome.set_status_banner(
                                crate::state::StatusBannerKind::Error,
                                err.to_string(),
                            );
                            ws_cx.notify();
                        });
                    });
                }
            })
            .detach();
        });
    }

    pub(crate) fn bump_version_history_epoch(&mut self) {
        bump_version_history_epoch_fields(
            &mut self.version_refresh_epoch,
            &mut self.version_pane_key,
        );
    }

    pub(super) fn clear_version_pane_inline_state(&mut self) {
        clear_version_pane_inline_fields(
            &mut self.renaming_version_id,
            &mut self.version_focus_rename,
            &mut self.version_status_notice,
        );
    }

    pub(super) fn reset_document_switch_caches(&mut self) {
        self.clear_version_pane_inline_state();
        self.bump_version_history_epoch();
        self.image_pane_key = None;
        self.image_pane_model = None;
        self.last_selected_drawing = None;
        self.panel_before_image_selection = None;
        self.table_pane_key = None;
        self.table_pane_model = None;
        self.table_caret_tracker = TableCaretPanelTracker::default();
        self.state.chrome.image_crop_mode = false;
        self.state.chrome.toolbar_color_feedback.clear();
        self.opacity_drag_history_group = None;
        self.state.chrome.outline_view.clear_collapsed();
        self.outline_editing_node_id = None;
        self.outline_inline_last_synced_revision = None;
        self.outline_focus_inline = false;
        self.outline_edit_history_group = None;
        self.invalidate_document_caches();
        self.paint_cache.clear();
        self.preview_paint_cache.clear();
        self.tile_cache.clear();
    }

    pub(super) fn drain_pending_compare_into_window(&mut self, cx: &mut Context<Self>) {
        let Some(pkg) = self.state.session.take_pending_compare_package() else {
            return;
        };
        let cat = catalog(self.state.session.locale());
        let is_redline = read_tracking_settings(&pkg).track_revisions
            || RevisionInventory::scan(&pkg).is_ok_and(|inv| !inv.groups.is_empty());
        let (title, mode) = if is_redline {
            (cat.translate("compare.title"), MarkupViewMode::AllMarkup)
        } else {
            (
                cat.translate("versionHistory.restoreAsCopy"),
                MarkupViewMode::NoMarkup,
            )
        };
        self.open_untitled_package_window(pkg, title, mode, cx);
    }

    pub(super) fn sync_version_history_cache(&mut self) {
        if !self.state.chrome.is_panel_open(ActivePanel::VersionHistory) {
            self.clear_version_pane_inline_state();
            return;
        }
        let doc_id = self.state.session.document_id().clone();
        let source_path = self.state.session.lifecycle().source_path.clone();
        let locale = self.state.session.locale();
        let can_save_named =
            check_session_command_enabled(&self.state.session, "version.saveNamed");
        let can_restore =
            check_session_command_enabled(&self.state.session, "version.restoreIntoCurrent");
        let key = VersionPaneKey {
            doc_id,
            source_path,
            locale,
            can_save_named,
            can_restore,
            epoch: self.version_refresh_epoch,
        };
        if self.version_pane_key.as_ref() != Some(&key) {
            self.version_pane_model = VersionHistoryPaneModel::from_session(&self.state.session);
            if let Some(control) = self.runtime.control.as_mut()
                && let Ok(doc_key) = self.state.session.version_doc_key()
            {
                let digest = crate::control_bridge::digest_version_metadata(
                    doc_key.as_str(),
                    self.version_pane_model.items.iter().map(|item| {
                        crate::control_bridge::VersionDigestFields {
                            version_id: &item.version_id,
                            byte_len: item.byte_len,
                            kind: item.kind,
                            pinned: item.pinned,
                            label: item.label.as_deref(),
                            author: &item.author,
                            created_epoch_secs: item.created_epoch_secs,
                        }
                    }),
                );
                control.record_version_digest(doc_key.as_str().to_owned(), digest);
            }
            self.version_pane_key = Some(key);
        }
        if let Some(ref ren_id) = self.renaming_version_id
            && !self
                .version_pane_model
                .items
                .iter()
                .any(|item| item.version_id == *ren_id)
        {
            self.renaming_version_id = None;
            self.version_focus_rename = false;
        }
    }

    pub(super) fn ensure_version_rename_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(existing) = &self.version_rename_input {
            return existing.clone();
        }
        let placeholder =
            catalog(self.state.session.locale()).translate("versionHistory.labelPlaceholder");
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let sub = cx.subscribe_in(
            &input,
            window,
            |view, entity, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { shift: false, .. } = event
                    && let Some(version_id) = view.renaming_version_id.clone()
                {
                    let label = entity.read(cx).value().to_string();
                    view.submit_version_rename_with_label(version_id, label, window, cx);
                }
            },
        );
        self._chrome_subscriptions.push(sub);
        self.version_rename_input = Some(input.clone());
        input
    }

    pub(super) fn consume_version_rename_focus_request(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.state.chrome.is_panel_open(ActivePanel::VersionHistory) {
            self.version_focus_rename = false;
            return;
        }
        if self.version_focus_rename {
            self.version_focus_rename = false;
            if let Some(ref input) = self.version_rename_input {
                input.update(cx, |state, cx| state.focus(window, cx));
            }
        }
    }

    pub(super) fn build_version_pane_props<'a>(
        &'a self,
        inputs: &'a SidePaneRenderInputs<'a>,
        on_close: crate::ui::slot_widgets::CustomUiDispatcher,
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> VersionHistoryPaneProps<'a> {
        let cat = catalog(self.state.session.locale());
        let w_save = weak.clone();
        let w_start_ren = weak.clone();
        let w_sub_ren = weak.clone();
        let w_can_ren = weak.clone();
        let w_pin = weak.clone();
        let w_cmp = weak.clone();
        let w_copy = weak.clone();
        let w_restore = weak.clone();
        let w_del = weak.clone();

        VersionHistoryPaneProps {
            model: &self.version_pane_model,
            catalog: cat,
            tokens: inputs.tokens,
            renaming_version_id: self.renaming_version_id.as_deref(),
            rename_input: Some(inputs.version_rename),
            status_notice: self.version_status_notice.as_deref(),
            on_save_named: Rc::new(move |window, app| {
                let _ = w_save.update(app, |view, cx| {
                    view.activate_chrome_slot("version.save_named", None, window, cx);
                });
            }),
            on_start_rename: Rc::new(move |id, window, app| {
                let _ = w_start_ren.update(app, |view, cx| {
                    view.start_version_rename_from_pane(id, window, cx);
                });
            }),
            on_submit_rename: Rc::new(move |id, window, app| {
                let _ = w_sub_ren.update(app, |view, cx| {
                    view.submit_version_rename_from_pane(id, window, cx);
                });
            }),
            on_cancel_rename: Rc::new(move |_, app| {
                let _ = w_can_ren.update(app, |view, cx| {
                    view.renaming_version_id = None;
                    view.version_focus_rename = false;
                    cx.notify();
                });
            }),
            on_toggle_pin: Rc::new(move |id, next_pinned, _, app| {
                let _ = w_pin.update(app, |view, cx| {
                    view.toggle_version_pin_from_pane(id, next_pinned, cx);
                });
            }),
            on_compare_with_current: Rc::new(move |id, _, app| {
                let _ = w_cmp.update(app, |view, cx| {
                    view.compare_version_with_current_from_pane(id, cx);
                });
            }),
            on_restore_as_copy: Rc::new(move |id, _, app| {
                let _ = w_copy.update(app, |view, cx| {
                    view.restore_version_as_copy_from_pane(id, cx);
                });
            }),
            on_restore_into_current: Rc::new(move |id, window, app| {
                let _ = w_restore.update(app, |view, cx| {
                    view.restore_version_into_current_from_pane(id, window, cx);
                });
            }),
            on_delete: Rc::new(move |id, _, app| {
                let _ = w_del.update(app, |view, cx| {
                    view.delete_version_from_pane(id, cx);
                });
            }),
            on_close,
        }
    }

    pub(super) fn start_version_rename_from_pane(
        &mut self,
        version_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial = self
            .version_pane_model
            .items
            .iter()
            .find(|i| i.version_id == version_id)
            .and_then(|i| i.label.clone())
            .unwrap_or_default();
        self.renaming_version_id = Some(version_id);
        self.version_focus_rename = true;
        let input = self.ensure_version_rename_input(window, cx);
        input.update(cx, |state, cx| state.set_value(initial, window, cx));
        cx.notify();
    }

    pub(super) fn submit_version_rename_from_pane(
        &mut self,
        version_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = self
            .version_rename_input
            .as_ref()
            .map(|e| e.read(cx).value().to_string())
            .unwrap_or_default();
        self.submit_version_rename_with_label(version_id, label, window, cx);
    }

    pub(super) fn submit_version_rename_with_label(
        &mut self,
        version_id: String,
        label: String,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cat = catalog(self.state.session.locale());
        let trimmed = label.trim();
        if trimmed.is_empty()
            || label.len() > rocx_versioning::MAX_VERSION_LABEL_BYTES
            || trimmed.len() > rocx_versioning::MAX_VERSION_LABEL_BYTES
            || rocx_versioning::validate_version_label(&label).is_err()
        {
            self.state.chrome.set_status_banner(
                crate::state::StatusBannerKind::Error,
                cat.translate("versionHistory.labelInvalid"),
            );
            cx.notify();
            return;
        }
        let Ok(cmd_id) = CommandId::new("version.rename") else {
            return;
        };
        let req = CommandRequest::new(cmd_id, json!({ "versionId": version_id, "label": trimmed }));
        match self.state.session.execute_command(req) {
            Ok(_) => {
                self.renaming_version_id = None;
                self.version_focus_rename = false;
                self.state.chrome.clear_status_banner();
                self.bump_version_history_epoch();
            }
            Err(err) => {
                self.state.chrome.set_status_banner(
                    crate::state::StatusBannerKind::Error,
                    localized_command_error(self.state.session.locale(), &err),
                );
            }
        }
        cx.notify();
    }

    pub(super) fn toggle_version_pin_from_pane(
        &mut self,
        version_id: String,
        next_pinned: bool,
        cx: &mut Context<Self>,
    ) {
        let Ok(cmd_id) = CommandId::new("version.setPinned") else {
            return;
        };
        let req = CommandRequest::new(
            cmd_id,
            json!({ "versionId": version_id, "pinned": next_pinned }),
        );
        match self.state.session.execute_command(req) {
            Ok(_) => {
                self.state.chrome.clear_status_banner();
                self.bump_version_history_epoch();
            }
            Err(err) => {
                self.state.chrome.set_status_banner(
                    crate::state::StatusBannerKind::Error,
                    localized_command_error(self.state.session.locale(), &err),
                );
            }
        }
        cx.notify();
    }

    pub(super) fn compare_version_with_current_from_pane(
        &mut self,
        version_id: String,
        cx: &mut Context<Self>,
    ) {
        let Ok(cmd_id) = CommandId::new("version.compareWithCurrent") else {
            return;
        };
        let req = CommandRequest::new(cmd_id, json!({ "versionId": version_id }));
        match self.state.session.execute_command(req) {
            Ok(out) => {
                self.state.chrome.clear_status_banner();
                let cat = catalog(self.state.session.locale());
                if out.data.get("identical").and_then(Value::as_bool) == Some(true) {
                    let _ = self.state.session.take_pending_compare_package();
                    self.version_status_notice = Some(cat.translate("compare.identicalDocuments"));
                } else if let Some(pkg) = self.state.session.take_pending_compare_package() {
                    self.version_status_notice = None;
                    let title = format!(
                        "{} — {}",
                        cat.translate("compare.title"),
                        cat.translate("versionHistory.title")
                    );
                    self.open_untitled_package_window(pkg, title, MarkupViewMode::AllMarkup, cx);
                }
            }
            Err(err) => {
                self.state.chrome.set_status_banner(
                    crate::state::StatusBannerKind::Error,
                    localized_command_error(self.state.session.locale(), &err),
                );
            }
        }
        cx.notify();
    }

    pub(super) fn restore_version_as_copy_from_pane(
        &mut self,
        version_id: String,
        cx: &mut Context<Self>,
    ) {
        let Ok(cmd_id) = CommandId::new("version.restoreAsCopy") else {
            return;
        };
        let req = CommandRequest::new(cmd_id, json!({ "versionId": version_id }));
        match self.state.session.execute_command(req) {
            Ok(_) => {
                self.state.chrome.clear_status_banner();
                let cat = catalog(self.state.session.locale());
                if let Some(pkg) = self.state.session.take_pending_compare_package() {
                    self.open_untitled_package_window(
                        pkg,
                        cat.translate("versionHistory.restoreAsCopy"),
                        MarkupViewMode::NoMarkup,
                        cx,
                    );
                }
            }
            Err(err) => {
                self.state.chrome.set_status_banner(
                    crate::state::StatusBannerKind::Error,
                    localized_command_error(self.state.session.locale(), &err),
                );
            }
        }
        cx.notify();
    }

    pub(super) fn restore_version_into_current_from_pane(
        &mut self,
        version_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(cmd_id) = CommandId::new("version.restoreIntoCurrent") else {
            return;
        };
        let req = CommandRequest::new(cmd_id, json!({ "versionId": version_id }));
        match self.state.session.execute_command(req) {
            Ok(_) => {
                self.renaming_version_id = None;
                self.version_focus_rename = false;
                self.state.chrome.clear_status_banner();
                self.version_status_notice = Some(
                    catalog(self.state.session.locale()).translate("versionHistory.restoredNotice"),
                );
                self.bump_version_history_epoch();
                self.invalidate_document_caches();
                self.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
            }
            Err(err) => {
                self.state.chrome.set_status_banner(
                    crate::state::StatusBannerKind::Error,
                    localized_command_error(self.state.session.locale(), &err),
                );
            }
        }
        cx.notify();
    }

    pub(super) fn delete_version_from_pane(&mut self, version_id: String, cx: &mut Context<Self>) {
        let Ok(cmd_id) = CommandId::new("version.delete") else {
            return;
        };
        let req = CommandRequest::new(cmd_id, json!({ "versionId": version_id.clone() }));
        match self.state.session.execute_command(req) {
            Ok(_) => {
                if self.renaming_version_id.as_deref() == Some(version_id.as_str()) {
                    self.renaming_version_id = None;
                    self.version_focus_rename = false;
                }
                self.state.chrome.clear_status_banner();
                self.bump_version_history_epoch();
            }
            Err(err) => {
                self.state.chrome.set_status_banner(
                    crate::state::StatusBannerKind::Error,
                    localized_command_error(self.state.session.locale(), &err),
                );
            }
        }
        cx.notify();
    }

    pub(super) fn ensure_outline_inline_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(existing) = &self.outline_inline_input {
            return existing.clone();
        }
        let placeholder = catalog(self.state.session.locale()).translate("outline.emptyParagraph");
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let sub = cx.subscribe_in(
            &input,
            window,
            |view, entity, event: &InputEvent, window, cx| match event {
                InputEvent::Change
                    if !view.syncing_outline_input
                        && view.state.session.view_mode() == DocumentViewMode::Outline =>
                {
                    let text = entity.read(cx).value().to_string();
                    view.apply_outline_inline_text_edit(text, cx);
                }
                InputEvent::PressEnter { shift: false, .. }
                    if view.state.session.view_mode() == DocumentViewMode::Outline =>
                {
                    view.split_outline_paragraph_on_enter(window, cx);
                }
                _ => {}
            },
        );
        self._chrome_subscriptions.push(sub);
        self.outline_inline_input = Some(input.clone());
        input
    }

    pub(super) fn sync_outline_inline_input(
        &mut self,
        rows: &[crate::ui::outline_view::OutlineRow],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Option<NodeId>, Entity<InputState>) {
        let input = self.ensure_outline_inline_input(window, cx);
        let selected_id = resolve_selected_outline_row_id(&self.state.session, rows);
        let rev = self.state.session.snapshot().revision;
        let needs_sync = self.outline_editing_node_id != selected_id
            || self.outline_inline_last_synced_revision != Some(rev);

        if needs_sync {
            let text = selected_id
                .and_then(|nid| find_element_in_part(self.state.session.package().main_part(), nid))
                .filter(|elem| elem.kind == NodeKind::Paragraph)
                .map(project_final_paragraph_text)
                .unwrap_or_default();
            self.syncing_outline_input = true;
            input.update(cx, |state, cx| state.set_value(text, window, cx));
            self.syncing_outline_input = false;
            self.outline_editing_node_id = selected_id;
            self.outline_inline_last_synced_revision = Some(rev);
            self.outline_edit_history_group = None;
        }
        if self.outline_focus_inline {
            self.outline_focus_inline = false;
            input.update(cx, |state, cx| state.focus(window, cx));
        }
        (selected_id, input)
    }

    pub(super) fn apply_outline_inline_text_edit(
        &mut self,
        new_text: String,
        cx: &mut Context<Self>,
    ) {
        let Some(para_id) = self.outline_editing_node_id else {
            return;
        };
        let Some(para) = find_element_in_part(self.state.session.package().main_part(), para_id)
        else {
            return;
        };
        if para.kind != NodeKind::Paragraph {
            return;
        }
        let old_text = project_final_paragraph_text(para);
        let (del_start, del_end, ins_text) = compute_utf16_text_diff(&old_text, &new_text);
        if del_start == del_end && ins_text.is_empty() {
            return;
        }
        let mut ops = Vec::new();
        if del_start < del_end {
            ops.push(TreeDocOp::DeleteText {
                paragraph_id: para_id,
                start: del_start,
                end: del_end,
            });
        }
        if !ins_text.is_empty() {
            ops.push(TreeDocOp::InsertText {
                paragraph_id: para_id,
                offset: del_start,
                text: ins_text.clone(),
            });
        }
        let group = *self
            .outline_edit_history_group
            .get_or_insert_with(|| HistoryGroup::fresh().0);
        let mut opts = TransactionOptions::interactive();
        opts.history_group = Some(HistoryGroup(group));
        let next_caret_utf16 =
            u32::try_from(del_start.saturating_add(ins_text.encode_utf16().count())).unwrap_or(0);
        match self
            .state
            .session
            .transact_story(StoryScope::Body, ops, opts)
        {
            Ok(_) => {
                let part_id = self.state.session.package().main_part_id().clone();
                let pos = CaretPosition {
                    part_id,
                    paragraph_id: para_id,
                    utf16_offset: next_caret_utf16,
                };
                let _ = self
                    .state
                    .session
                    .set_selection(DocumentSelection::collapsed(StoryScope::Body, pos));
                self.outline_inline_last_synced_revision =
                    Some(self.state.session.snapshot().revision);
                self.invalidate_document_caches();
            }
            Err(err) => {
                self.state.chrome.set_status_banner(
                    crate::state::StatusBannerKind::Error,
                    localized_session_command_error(&self.state.session, "edit", &err),
                );
                self.outline_inline_last_synced_revision = None;
            }
        }
        cx.notify();
    }

    pub(super) fn split_outline_paragraph_on_enter(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(cmd_id) = CommandId::new("edit.splitParagraph") else {
            return;
        };
        self.outline_edit_history_group = None;
        let req = CommandRequest::new(cmd_id, json!({}));
        match self.state.session.execute_command(req) {
            Ok(_) => {
                self.outline_editing_node_id = None;
                self.outline_inline_last_synced_revision = None;
                self.outline_focus_inline = true;
                self.invalidate_document_caches();
                window.refresh();
            }
            Err(err) => {
                self.state.chrome.set_status_banner(
                    crate::state::StatusBannerKind::Error,
                    localized_session_command_error(
                        &self.state.session,
                        "edit.splitParagraph",
                        &err,
                    ),
                );
            }
        }
        cx.notify();
    }

    pub(super) fn select_outline_row(
        &mut self,
        node_id: NodeId,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_para_row = find_element_in_part(self.state.session.package().main_part(), node_id)
            .is_some_and(|elem| elem.kind == NodeKind::Paragraph || elem.is_wml("p"));
        let _ = select_outline_row_in_session(&mut self.state.session, node_id);
        self.outline_editing_node_id = None;
        self.outline_inline_last_synced_revision = None;
        self.outline_focus_inline = is_para_row;
        self.outline_edit_history_group = None;
        cx.notify();
    }

    pub(super) fn close_outline_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let slot_id = view_mode_slot_id(self.state.chrome.previous_non_outline_view);
        self.activate_chrome_slot(slot_id, None, window, cx);
    }

    pub(super) fn render_outline_view_area(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = build_outline_rows_localized(
            self.state.session.package(),
            &self.state.chrome.outline_view,
            self.state.session.locale(),
        );
        let (selected_node_id, inline_input) = self.sync_outline_inline_input(&rows, window, cx);
        let can_edit_inline = check_session_command_enabled(&self.state.session, "edit.insertText");
        let chrome_tokens = ChromeUiTokens::for_dark_mode(cx.theme().is_dark());
        let dispatch_slot = self.make_slot_dispatcher(cx);
        let weak = cx.entity().downgrade();

        let w_toggle = weak.clone();
        let w_expand = weak.clone();
        let w_collapse = weak.clone();
        let w_select = weak.clone();
        let w_level = weak.clone();
        let w_first_line = weak.clone();
        let w_fmt = weak.clone();
        let w_sub_sel = weak.clone();
        let w_sub_open = weak.clone();
        let w_close = weak;

        let help_reg = self.help_registry_if_active();
        let outline_el = render_outline_workspace(
            &OutlineWorkspaceProps {
                session: &self.state.session,
                state: &self.state.chrome.outline_view,
                rows: &rows,
                selected_node_id,
                can_edit_inline,
                inline_input: Some(&inline_input),
                tokens: chrome_tokens,
                on_slot: dispatch_slot,
                on_toggle_collapse: Rc::new(move |node_id, _, app| {
                    let _ = w_toggle.update(app, |view, cx| {
                        view.state.chrome.outline_view.toggle_collapsed(node_id);
                        cx.notify();
                    });
                }),
                on_expand_selected: Rc::new(move |_, app| {
                    let _ = w_expand.update(app, |view, cx| {
                        if let Some(id) = view.outline_editing_node_id {
                            view.state.chrome.outline_view.expand_heading(id);
                            cx.notify();
                        }
                    });
                }),
                on_collapse_selected: Rc::new(move |_, app| {
                    let _ = w_collapse.update(app, |view, cx| {
                        if let Some(id) = view.outline_editing_node_id {
                            view.state.chrome.outline_view.collapse_heading(id);
                            cx.notify();
                        }
                    });
                }),
                on_select_row: Rc::new(move |node_id, window, app| {
                    let _ = w_select.update(app, |view, cx| {
                        view.select_outline_row(node_id, window, cx);
                    });
                }),
                on_set_show_level: Rc::new(move |lvl, _, app| {
                    let _ = w_level.update(app, |view, cx| {
                        view.state.chrome.outline_view.set_show_level(lvl);
                        cx.notify();
                    });
                }),
                on_toggle_first_line_only: Rc::new(move |_, app| {
                    let _ = w_first_line.update(app, |view, cx| {
                        let flag = &mut view.state.chrome.outline_view.show_first_line_only;
                        *flag = !*flag;
                        cx.notify();
                    });
                }),
                on_toggle_text_formatting: Rc::new(move |_, app| {
                    let _ = w_fmt.update(app, |view, cx| {
                        let flag = &mut view.state.chrome.outline_view.show_text_formatting;
                        *flag = !*flag;
                        cx.notify();
                    });
                }),
                on_close_outline: Rc::new(move |window, app| {
                    let _ = w_close.update(app, |view, cx| {
                        view.close_outline_view(window, cx);
                    });
                }),
                on_select_subdoc: Rc::new(move |rel_id, multi, shift, _, app| {
                    let _ = w_sub_sel.update(app, |view, cx| {
                        let ordered: Vec<String> = if view.state.session.is_master_expanded() {
                            view.state
                                .session
                                .master_expansion_state()
                                .entries
                                .iter()
                                .map(|e| e.rel_id.clone())
                                .collect()
                        } else {
                            rocx_store::list_master_subdocs(view.state.session.package())
                                .into_iter()
                                .map(|e| e.rel_id)
                                .collect()
                        };
                        view.state
                            .chrome
                            .outline_view
                            .select_subdoc(&rel_id, multi, shift, &ordered);
                        cx.notify();
                    });
                }),
                on_open_subdoc: Rc::new(move |target_path, _, app| {
                    let _ = w_sub_open.update(app, |view, cx| {
                        let _ = launch_master_subdoc_sdi_with(
                            &mut view.state,
                            &target_path,
                            spawn_sdi_window,
                        );
                        cx.notify();
                    });
                }),
            },
            cx,
        );
        wrap_help_flex_region(
            outline_el,
            help_reg.as_ref(),
            HelpTarget::Workspace(WorkspaceHelpRegion::OutlineView),
            HELP_PRIORITY_REGION,
            catalog(self.state.session.locale()).translate("view.outline"),
        )
    }
}
