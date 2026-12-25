use super::*;

impl AppWorkspaceView {
    pub(super) fn spawn_workspace_window(&mut self, ws_path: PathBuf) {
        let mut spec = crate::native_io::sdi_spec_from_state(&self.state);
        spec.workspace = Some(ws_path);
        spec.open_path = None;
        spec.open_as_copy = None;
        spec.new_from_template = None;
        spec.edit_template = false;
        if let Err(err) = crate::native_io::spawn_sdi_window(&spec) {
            self.state.chrome.last_status_banner =
                Some(format!("Unable to open workspace window: {err}"));
        }
    }

    /// Routes host dialog triggers cleanly through `AppWorkspaceView` and persistent `WindowExt` hosts.
    pub(crate) fn open_dialog_for_kind(
        &mut self,
        dialog: ActiveDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if dialog != ActiveDialog::None
            && !self
                .state
                .chrome
                .feature_visibility
                .is_dialog_visible(dialog)
        {
            return;
        }
        self.dismiss_keyboard_chrome_mode(window, cx);
        self.classic_menu.clear_popup();
        self.state.chrome.ribbon_flyout_tab = None;
        self.mini_toolbar.dismiss();
        self.pending_mini_toolbar_show = false;
        if dialog == (ActiveDialog::FindReplace { replace: false }) {
            self.open_workspace_panel_preserving_slot(ActivePanel::Navigation);
            self.nav_tab = NavigationTabKind::Find;
            self.state.chrome.active_dialog = ActiveDialog::None;
            let find_entity = self.ensure_find_input(window, cx);
            find_entity.update(cx, |input, cx| input.focus(window, cx));
            cx.notify();
            return;
        }
        self.dialog_host
            .clear_restore_modeless_edition_on_modal_close();
        self.state.chrome.active_dialog = dialog;
        self.mount_active_dialog(dialog, window, cx);
        cx.notify();
    }

    /// Opens a modal dialog requested by the modeless edition window, remembering to bring the
    /// modeless window back to the foreground once the modal dialog closes.
    pub(crate) fn open_dialog_from_modeless_edition(
        &mut self,
        dialog: ActiveDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_dialog_for_kind(dialog, window, cx);
        if self.state.chrome.active_dialog != ActiveDialog::None {
            self.dialog_host
                .mark_restore_modeless_edition_on_modal_close();
        }
    }

    pub(super) fn maybe_evaluate_master_conversion_offer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(assessment) =
            crate::ui::dialogs::convert_master_dialog::evaluate_master_conversion_offer(
                &mut self.state,
            )
        else {
            return;
        };
        self.dialog_host.convert_master_prompt =
            crate::ui::dialogs::convert_master_dialog::ConvertToMasterPromptDialogState::from_assessment(
                &assessment,
            );
        self.open_dialog_for_kind(ActiveDialog::ConvertToMasterPrompt, window, cx);
    }

    /// Opens an interactive modal dialog or side panel for the edition action matching `action_id`.
    pub(crate) fn open_edition_action(
        &mut self,
        action_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(file_action) = self
            .state
            .edition_hooks
            .immediate_file_action(&self.state.session, action_id)
        {
            let ctx = crate::launcher::EditionActionContext {
                session: &mut self.state.session,
                profile: &self.state.profile,
                values: &std::collections::BTreeMap::new(),
            };
            match self
                .state
                .edition_hooks
                .execute_ui_action(&file_action.id, ctx)
            {
                Ok(out) => {
                    if !out.status_message.is_empty() {
                        self.state.chrome.last_status_banner = Some(out.status_message);
                    }
                    self.state.sync_chrome_from_session();
                    if self
                        .state
                        .edition_hooks
                        .action_opens_side_panel(&self.state.session, action_id)
                    {
                        self.open_edition_side_panel(window, cx);
                        return;
                    }
                }
                Err(err) => {
                    self.state.chrome.last_status_banner = Some(err);
                }
            }
            cx.notify();
            return;
        }
        if self
            .state
            .edition_hooks
            .action_opens_side_panel(&self.state.session, action_id)
        {
            self.open_edition_side_panel(window, cx);
            return;
        }
        let Some(mut descriptor) = self
            .state
            .edition_hooks
            .ui_actions(&self.state.session, &self.state.profile)
            .into_iter()
            .find(|a| a.id == action_id)
            .or_else(|| {
                self.state
                    .edition_hooks
                    .tools_menu_actions(&self.state.session)
                    .into_iter()
                    .find(|a| a.id == action_id)
            })
        else {
            self.state.chrome.last_status_banner =
                Some(format!("Action '{action_id}' is not available."));
            cx.notify();
            return;
        };
        if !self.state.chrome.document_library.visible
            && self
                .state
                .edition_hooks
                .library_action(&self.state.session)
                .is_some_and(|action| action.id == action_id)
        {
            self.open_document_library(window, cx);
        } else {
            self.close_backstage(window, cx);
        }
        let is_modeless = self
            .state
            .edition_hooks
            .action_uses_modeless_window(&self.state.session, action_id);
        let slot = if is_modeless {
            crate::ui::dialogs::EditionActionSlot::Modeless
        } else {
            crate::ui::dialogs::EditionActionSlot::Modal
        };
        self.state
            .edition_hooks
            .prepare_ui_action(&self.state.session, &mut descriptor);
        let history = self.state.edition_hooks.ui_action_history(
            &self.state.session,
            &self.state.profile,
            &descriptor.id,
        );
        let dialog = self.dialog_host.edition_action_state_mut(slot);
        dialog.open(descriptor);
        dialog.update_history(history, true);
        if self
            .state
            .edition_hooks
            .auto_run_ui_action(&self.state.session, action_id)
        {
            let mut dialog_state = self.dialog_host.edition_action_state(slot).clone();
            let _ = crate::ui::dialogs::edition_action_dialog::execute_edition_action_state(
                &mut self.state,
                &mut dialog_state,
            );
            *self.dialog_host.edition_action_state_mut(slot) = dialog_state;
        }
        if is_modeless {
            self.mount_modeless_edition_dialog(window, cx);
        } else {
            self.open_dialog_for_kind(ActiveDialog::EditionAction, window, cx);
        }
    }

    /// Routes a generic [`crate::launcher::EditionHostTarget`] onto the workspace window for `slot`.
    pub(crate) fn apply_edition_host_target_for_slot(
        &mut self,
        slot: crate::ui::dialogs::EditionActionSlot,
        target: crate::launcher::EditionHostTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::launcher::{EditionHostDialog, EditionHostPanel, EditionHostTarget};
        let on_other_window = self
            .dialog_host
            .workspace_window_handle
            .is_some_and(|h| h != window.window_handle());
        match target {
            EditionHostTarget::Panel(panel) => {
                let active_panel = match panel {
                    EditionHostPanel::Comments => ActivePanel::Comments,
                    EditionHostPanel::Styles => ActivePanel::Styles,
                    EditionHostPanel::StyleInspector => ActivePanel::StyleInspector,
                    EditionHostPanel::ImageSettings => ActivePanel::ImageSettings,
                    EditionHostPanel::TableSettings => ActivePanel::TableSettings,
                    EditionHostPanel::Reviewing => ActivePanel::Reviewing,
                    EditionHostPanel::Navigation => ActivePanel::Navigation,
                };
                if on_other_window {
                    crate::ui::dialogs::run_on_workspace_window(
                        self,
                        cx,
                        move |ws, ws_win, ws_cx| {
                            ws.open_workspace_panel_preserving_slot(active_panel);
                            ws_win.refresh();
                            ws_cx.notify();
                        },
                    );
                } else {
                    self.open_workspace_panel_preserving_slot(active_panel);
                    window.refresh();
                }
            }
            EditionHostTarget::Dialog(dlg) => {
                let active_dialog = match dlg {
                    EditionHostDialog::PageSetup => ActiveDialog::PageSetup,
                    EditionHostDialog::PrivacyInspector => ActiveDialog::PrivacyInspector,
                    EditionHostDialog::DocumentProperties => ActiveDialog::DocumentProperties,
                    EditionHostDialog::Language => ActiveDialog::Language,
                    EditionHostDialog::ManageSources => ActiveDialog::ManageSources,
                    EditionHostDialog::ImageProperties => ActiveDialog::ImageProperties,
                    EditionHostDialog::ShapeProperties => ActiveDialog::ShapeProperties,
                    EditionHostDialog::ContentControl => ActiveDialog::ContentControl,
                    EditionHostDialog::Bookmark => ActiveDialog::Bookmark,
                    EditionHostDialog::CrossReference => ActiveDialog::CrossReference,
                    EditionHostDialog::Hyperlink => ActiveDialog::Hyperlink,
                    EditionHostDialog::ManageStyles => ActiveDialog::ManageStyles,
                    EditionHostDialog::Paragraph => ActiveDialog::Paragraph,
                    EditionHostDialog::TableProperties => ActiveDialog::TableProperties,
                };
                let from_modeless = slot == crate::ui::dialogs::EditionActionSlot::Modeless;
                if on_other_window {
                    crate::ui::dialogs::run_on_workspace_window(
                        self,
                        cx,
                        move |ws, ws_win, ws_cx| {
                            if from_modeless {
                                ws.open_dialog_from_modeless_edition(active_dialog, ws_win, ws_cx);
                            } else {
                                ws.open_dialog_for_kind(active_dialog, ws_win, ws_cx);
                            }
                        },
                    );
                } else if from_modeless {
                    self.open_dialog_from_modeless_edition(active_dialog, window, cx);
                } else {
                    self.open_dialog_for_kind(active_dialog, window, cx);
                }
            }
        }
    }

    fn save_edition_result_as(
        &mut self,
        slot: crate::ui::dialogs::EditionActionSlot,
        item_id: &str,
        action: &crate::launcher::EditionResultAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        let mut next = action.clone();
        let Some(suggestion) = next.save_as.take() else {
            return;
        };
        let Some(ext) = suggestion.extension().and_then(|e| e.to_str()) else {
            return;
        };
        let mut picker = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .add_filter(ext.to_ascii_uppercase(), &[ext]);
        if let Some(name) = suggestion.file_name() {
            picker = picker.set_file_name(name.to_string_lossy());
        }
        if let Some(parent) = suggestion.parent().filter(|p| p.is_dir()) {
            picker = picker.set_directory(parent);
        }
        self.async_file_dialog_active = true;
        let item_id = item_id.to_owned();
        let original = action.clone();
        let handle = window.window_handle();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let picked = picker.save_file().await;
            let _ = handle.update(cx, |_, win, app| {
                let _ = weak.update(app, |view, view_cx| {
                    view.async_file_dialog_active = false;
                    let Some(file) = picked else { return };
                    let dialog = view.dialog_host.edition_action_state(slot);
                    if !dialog
                        .result_items
                        .iter()
                        .any(|row| row.id == item_id && row.actions.contains(&original))
                    {
                        return;
                    }
                    let mut path = file.path().to_path_buf();
                    if path.extension().is_none()
                        && let Some(ext) = suggestion.extension()
                    {
                        path.set_extension(ext);
                    }
                    let Some(path) = path.to_str() else { return };
                    next.values.insert("save_path".into(), path.to_owned());
                    view.execute_edition_result_action_for_slot(
                        slot, &item_id, &next, win, view_cx,
                    );
                });
            });
        })
        .detach();
    }

    /// Executes a row-level action button on an edition action result item inside `slot`.
    pub(crate) fn execute_edition_result_action_for_slot(
        &mut self,
        slot: crate::ui::dialogs::EditionActionSlot,
        item_id: &str,
        action: &crate::launcher::EditionResultAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !action.fill_form
            && action.save_as.is_none()
            && self.start_background_action(slot, Some(action), cx)
        {
            return;
        }
        if action.fill_form {
            let dialog = self.dialog_host.edition_action_state_mut(slot);
            if dialog.fill_from_result(item_id, action) {
                for (key, field, value, _) in self
                    .dialog_host
                    .edition_action_state(slot)
                    .text_slot_bindings()
                {
                    if action.values.contains_key(field) {
                        self.dialog_host.set_input_text(key, value, window, cx);
                    }
                }
                cx.notify();
            }
            return;
        }
        if action.save_as.is_some() {
            self.save_edition_result_as(slot, item_id, action, window, cx);
            return;
        }
        let mut dialog_state = self.dialog_host.edition_action_state(slot).clone();
        let res = crate::ui::dialogs::edition_action_dialog::execute_edition_result_action_state(
            &mut self.state,
            &mut dialog_state,
            item_id,
            &action.values,
        );
        *self.dialog_host.edition_action_state_mut(slot) = dialog_state;
        if let Ok(result) = res {
            self.state.sync_chrome_from_session();
            self.set_inspector_highlights(result.highlights);
            let on_other_window = self
                .dialog_host
                .workspace_window_handle
                .is_some_and(|h| h != window.window_handle());
            if let Some(page) = action.jump_to_page {
                crate::ui::dialogs::edition_action_dialog::jump_to_result_page_in_workspace(
                    self, page, window, cx,
                );
            } else if action.reveal_selection {
                crate::ui::dialogs::edition_action_dialog::reveal_result_selection_in_workspace(
                    self, window, cx,
                );
            } else if result.outcome.updated_docx_bytes.is_none() {
                self.invalidate_document_caches();
                if on_other_window {
                    crate::ui::dialogs::run_on_workspace_window(self, cx, |_, ws_win, ws_cx| {
                        ws_win.refresh();
                        ws_cx.notify();
                    });
                }
            } else if on_other_window {
                crate::ui::dialogs::run_on_workspace_window(self, cx, |_, ws_win, ws_cx| {
                    ws_win.refresh();
                    ws_cx.notify();
                });
            }
            if let Some(target) = result.open_host_target {
                self.apply_edition_host_target_for_slot(slot, target, window, cx);
            }
        }
        cx.notify();
    }

    /// Executes an inline field action button inside an open side-panel prompt without closing it.
    pub(crate) fn execute_edition_field_action(
        &mut self,
        callback_cmd_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some((panel_id, _)) = self.pending_edition_panel_callback.clone() else {
            return;
        };
        let values = self.dialog_host.edition_action.values.clone();
        let outcome = {
            let ctx = crate::launcher::EditionActionContext {
                session: &mut self.state.session,
                profile: &self.state.profile,
                values: &values,
            };
            self.state
                .edition_hooks
                .execute_side_panel_command(&panel_id, callback_cmd_id, ctx)
        };
        match outcome {
            Ok(out) => {
                self.dialog_host.edition_action.validation_error = None;
                self.dialog_host.edition_action.result_message =
                    out.status_message.or_else(|| Some("OK".to_owned()));
            }
            Err(err) => {
                self.dialog_host.edition_action.result_message = None;
                self.dialog_host.edition_action.validation_error = Some(err);
            }
        }
        cx.notify();
    }

    /// Executes the active modal [`ActiveDialog::EditionAction`] form against [`EditionHooks`].
    pub(crate) fn execute_active_edition_action(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.execute_edition_action_for_slot(
            crate::ui::dialogs::EditionActionSlot::Modal,
            window,
            cx,
        );
    }

    /// Executes the edition action form hosted in `slot` against [`EditionHooks`].
    pub(crate) fn execute_edition_action_for_slot(
        &mut self,
        slot: crate::ui::dialogs::EditionActionSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if slot == crate::ui::dialogs::EditionActionSlot::Modal
            && let Some((panel_id, callback_cmd_id)) = self.pending_edition_panel_callback.clone()
        {
            let values = self.dialog_host.edition_action.values.clone();
            let outcome = {
                let ctx = crate::launcher::EditionActionContext {
                    session: &mut self.state.session,
                    profile: &self.state.profile,
                    values: &values,
                };
                self.state.edition_hooks.execute_side_panel_command(
                    &panel_id,
                    &callback_cmd_id,
                    ctx,
                )
            };
            match outcome {
                Ok(out) => {
                    self.pending_edition_panel_callback = None;
                    self.state.chrome.active_dialog = ActiveDialog::None;
                    if let Some(msg) = out.status_message {
                        self.state.chrome.last_status_banner = Some(msg);
                    }
                    if let Some(effect) = out.effect {
                        self.apply_edition_side_panel_effect(&panel_id, effect, window, cx);
                    }
                    self.state.sync_chrome_from_session();
                    self.canvas_view
                        .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                }
                Err(err) => {
                    self.dialog_host.edition_action.validation_error = Some(err);
                }
            }
            cx.notify();
            return;
        }
        if self.start_background_action(slot, None, cx) {
            return;
        }
        if let Some((id, button)) = self
            .dialog_host
            .edition_action_state(slot)
            .sequence_action()
        {
            let (id, button) = (id.to_owned(), button.clone());
            self.execute_edition_result_action_for_slot(slot, &id, &button, window, cx);
            return;
        }
        let mut dialog_state = self.dialog_host.edition_action_state(slot).clone();
        let res = crate::ui::dialogs::edition_action_dialog::execute_edition_action_state(
            &mut self.state,
            &mut dialog_state,
        );
        *self.dialog_host.edition_action_state_mut(slot) = dialog_state;
        if res.is_ok()
            && let Some(action_id) = self
                .dialog_host
                .edition_action_state(slot)
                .action
                .as_ref()
                .map(|a| a.id.clone())
            && let Some(mut refreshed) = self
                .state
                .edition_hooks
                .ui_actions(&self.state.session, &self.state.profile)
                .into_iter()
                .find(|a| a.id == action_id)
        {
            self.state
                .edition_hooks
                .prepare_ui_action(&self.state.session, &mut refreshed);
            self.dialog_host
                .edition_action_state_mut(slot)
                .refresh_descriptor(refreshed);
        }
        if res.is_ok() && self.state.chrome.document_library.visible {
            self.refresh_library_edition_metadata();
            self.library_model = None;
            let model = self.build_projected_library_model();
            self.state
                .chrome
                .document_library
                .prune_selection_to_visible(&model.visible_paths_order);
        }
        if let Ok(outcome) = res {
            if let Some(ws_path) = outcome.spawn_workspace_path.as_ref() {
                self.spawn_workspace_window(ws_path.clone());
            }
            if let Some(bytes) = outcome.updated_docx_bytes {
                match OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT) {
                    Ok((pkg, _warnings)) => {
                        let source_path = self.state.session.lifecycle().source_path.clone();
                        let locale = self.state.session.locale();
                        let chrome_mode = self.state.session.chrome_mode();
                        let view_mode = self.state.session.view_mode();
                        let page_spread_mode = self.state.session.page_spread_mode();
                        let cfg = SessionConfig {
                            font_registry: Some(Arc::clone(self.state.session.fonts_arc())),
                            format_registry: Some(
                                crate::launcher::build_format_registry_with_hooks(
                                    self.state.edition_hooks.as_ref(),
                                ),
                            ),
                            locale,
                            chrome_mode,
                            view_mode,
                            page_spread_mode,
                            sandbox: self.state.session.sandbox().clone(),
                            ..SessionConfig::default()
                        };
                        match EditorSession::from_package(pkg, source_path, cfg) {
                            Ok(mut refreshed) => {
                                let _ = sync_profile_custom_dictionary(
                                    &self.state.profile,
                                    &mut refreshed,
                                );
                                let _ = sync_profile_user_dictionaries(
                                    &self.state.profile,
                                    &mut refreshed,
                                );
                                sync_profile_proofing_settings(
                                    &self.state.settings,
                                    &mut refreshed,
                                );
                                self.state.edition_hooks.configure_session(&mut refreshed);
                                self.state.session = refreshed;
                                self.state.sync_chrome_from_session();
                                self.reset_document_switch_caches();
                                self.canvas_view.update(cx, |cv, cv_cx| {
                                    cv.notify_ime_and_selection(window, cv_cx)
                                });
                            }
                            Err(err) => {
                                self.dialog_host
                                    .edition_action_state_mut(slot)
                                    .validation_error = Some(format!(
                                    "Updated document applied, but session reload failed: {err}"
                                ));
                            }
                        }
                    }
                    Err(err) => {
                        self.dialog_host
                            .edition_action_state_mut(slot)
                            .validation_error =
                            Some(format!("Updated document bytes invalid: {err}"));
                    }
                }
            }
        }
        cx.notify();
    }

    pub(super) fn select_ribbon_tab(
        &mut self,
        tab_id: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus_target = select_ribbon_tab_state(
            &mut self.state.chrome,
            tab_id,
            &mut self.backstage_templates_loaded,
        );
        self.apply_backstage_focus(focus_target, window, cx);
        cx.notify();
    }

    pub(super) fn toggle_styles_pane(&mut self, cx: &mut Context<Self>) {
        self.toggle_workspace_panel_in_default_dock(ActivePanel::Styles);
        cx.notify();
    }

    pub(super) fn open_document_path(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            self.state.chrome.last_status_banner =
                Some(catalog(self.state.session.locale()).translate("canvas.dropReasonSymlink"));
            cx.notify();
            return;
        }
        if let Err(err) = self.state.session.sandbox().resolve_read_path(&path) {
            self.state.chrome.last_status_banner = Some(err.to_string());
            cx.notify();
            return;
        }
        self.close_backstage(window, cx);
        let action = PendingLifecycleAction::OpenDocument { path: Some(path) };
        if self.state.request_dirty_guard(action.clone()) {
            self.execute_pending_lifecycle_action(action, window, cx);
        } else {
            self.sync_active_dialog_to_window(window, cx);
            cx.notify();
        }
    }

    pub(super) fn open_recent_path(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if confirmed_missing(&path, self.state.session.sandbox()) {
            self.remove_recent_file(&path, cx);
            return;
        }
        self.open_document_path(path, window, cx);
    }

    pub(crate) fn open_document_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_backstage(window, cx);
        self.keytips.reset();
        self.alt_tracker.cancel();
        self.classic_menu.clear_popup();
        let from_start = self.state.chrome.start_screen.visible;
        self.state.chrome.start_screen.visible = false;
        self.state.chrome.document_library.visible = true;
        self.state.chrome.document_library.return_to_start_screen = from_start;
        if self
            .state
            .chrome
            .document_library
            .edition_filter
            .take()
            .is_some()
        {
            self.library_model = None;
        }
        self.state.chrome.document_library.selected_paths.clear();
        self.state.chrome.document_library.anchor_path = None;
        if !self.state.chrome.document_library.scanning {
            self.trigger_library_folder_scan(cx);
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn close_document_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.library_preview_cache.drain_gpu_drops(window);
        let return_to_start = self.state.chrome.document_library.return_to_start_screen;
        self.state.chrome.document_library.visible = false;
        self.state.chrome.document_library.return_to_start_screen = false;
        self.state.chrome.document_library.selected_paths.clear();
        self.state.chrome.document_library.anchor_path = None;
        if return_to_start {
            self.state.chrome.start_screen.visible = true;
            window.focus(&self.focus_handle, cx);
        } else {
            self.apply_backstage_focus(Some(BackstageFocusTarget::Canvas), window, cx);
        }
        cx.notify();
    }

    pub(super) fn ensure_document_library_search_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(ref existing) = self.document_library_search_input {
            return existing.clone();
        }
        let placeholder =
            catalog(self.state.session.locale()).translate("documentLibrary.searchPlaceholder");
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let initial_query = self.state.chrome.document_library.search_query.clone();
        if !initial_query.is_empty() {
            input.update(cx, |inp, cx| inp.set_value(initial_query, window, cx));
        }
        let sub = cx.subscribe_in(&input, window, |view, entity, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                let query = entity.read(cx).value().to_string();
                view.schedule_library_search(query, cx);
            }
        });
        self._chrome_subscriptions.push(sub);
        self.document_library_search_input = Some(input.clone());
        input
    }

    pub(super) fn schedule_library_search(&mut self, query: String, cx: &mut Context<Self>) {
        // Dropping the previous GPUI task cancels its timer. Invalidate in-flight
        // content batches immediately, even while the old results are still visible.
        self.library_search_debounce_task = None;
        self.library_search_generation = self.library_search_generation.wrapping_add(1);
        let lib = &mut self.state.chrome.document_library;
        if let Some(delay) = lib.stage_search_query(query) {
            self.library_search_debounce_task = Some(cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(delay).await;
                cx.update(|app| {
                    let _ = weak.update(app, |view, cx| {
                        view.library_search_debounce_task = None;
                        if view
                            .state
                            .chrome
                            .document_library
                            .apply_pending_search_query()
                        {
                            view.update_library_search_filter(cx);
                            cx.notify();
                        }
                    });
                });
            }));
        } else {
            self.update_library_search_filter(cx);
        }
        cx.notify();
    }

    pub(super) fn trigger_library_folder_scan(&mut self, cx: &mut Context<Self>) {
        use std::sync::atomic::Ordering;
        self.library_scan_progress
            .cancelled
            .store(true, Ordering::Relaxed);
        self.library_scan_generation = self.library_scan_generation.wrapping_add(1);
        let generation = self.library_scan_generation;
        let folders = self.state.settings.document_library.folders.clone();
        let excluded = self
            .state
            .settings
            .document_library
            .excluded_subfolders
            .clone();
        let lib = &mut self.state.chrome.document_library;
        lib.scan_folders = 0;
        lib.scan_documents = 0;
        lib.scanning = !folders.is_empty();
        let before = self.library_scanned_roots.len();
        self.library_scanned_roots
            .retain(|root| folders.contains(&root.root_path));
        if self.library_scanned_roots.len() != before {
            self.library_search_paths = None;
            self.library_model = None;
        }
        if folders.is_empty() {
            self.library_preview_keys.clear();
            self.library_search_generation = self.library_search_generation.wrapping_add(1);
            self.library_content_matches = None;
            lib.edition_metadata.clear();
            lib.reset_content_search_progress();
            return;
        }

        let progress = Arc::new(LibraryScanProgress::default());
        self.library_scan_progress = progress.clone();
        let weak = cx.entity().downgrade();
        let counter = progress.clone();
        cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let active = cx.update(|app| {
                    weak.update(app, |view, cx| {
                        let lib = &mut view.state.chrome.document_library;
                        if generation != view.library_scan_generation || !lib.scanning {
                            return false;
                        }
                        lib.scan_documents = counter.documents.load(Ordering::Relaxed);
                        lib.scan_folders = counter.folders.load(Ordering::Relaxed);
                        if lib.visible {
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false)
                });
                if !active {
                    counter.cancelled.store(true, Ordering::Relaxed);
                    break;
                }
            }
        })
        .detach();

        let sandbox = self.state.session.sandbox().clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let (scanned, missing, search_paths) = cx
                .background_executor()
                .spawn(async move {
                    let mut scanned =
                        scan_library_with_exclusions(&folders, &excluded, &sandbox, &progress);
                    let mut missing = Vec::new();
                    scanned.retain(|root| {
                        if root.unavailable && confirmed_missing(&root.root_path, &sandbox) {
                            missing.push(root.root_path.clone());
                            return false;
                        }
                        true
                    });
                    let search_paths =
                        (scanned.len() > 1).then(|| Arc::new(collect_all_scanned_paths(&scanned)));
                    (scanned, missing, search_paths)
                })
                .await;
            cx.update(|app| {
                let _ = weak.update(app, |view, cx| {
                    if view.library_scan_generation != generation {
                        return;
                    }
                    if !missing.is_empty() {
                        for path in missing {
                            remove_library_folder(&mut view.state.settings.document_library, &path);
                        }
                        let _ = view.state.sync_and_persist_settings();
                    }
                    view.state.chrome.document_library.scanning = false;
                    view.library_scanned_roots = scanned;
                    view.library_search_paths = search_paths;
                    view.refresh_library_edition_metadata();
                    view.library_model = None;
                    view.update_library_search_filter(cx);
                    if !view.state.chrome.document_library.selected_paths.is_empty() {
                        let model = view.build_projected_library_model();
                        view.state
                            .chrome
                            .document_library
                            .prune_selection_to_visible(&model.visible_paths_order);
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    pub(super) fn update_library_search_filter(&mut self, cx: &mut Context<Self>) {
        // A scan completion or scope change must not bypass the typing pause.
        if self
            .state
            .chrome
            .document_library
            .pending_search_query
            .is_some()
        {
            return;
        }
        self.library_model = None;
        let lib = &mut self.state.chrome.document_library;
        let query = lib.search_query.clone();
        let use_regex = lib.use_regex;
        match compile_library_matcher(&query, use_regex) {
            Ok(Some(_)) => {
                lib.regex_error = None;
                if lib.search_scope == DocumentLibrarySearchScope::Contents {
                    self.spawn_library_content_search(cx);
                } else {
                    self.library_search_generation = self.library_search_generation.wrapping_add(1);
                    self.state
                        .chrome
                        .document_library
                        .reset_content_search_progress();
                    self.library_content_matches = None;
                }
            }
            Ok(None) => {
                lib.regex_error = None;
                lib.reset_content_search_progress();
                self.library_search_generation = self.library_search_generation.wrapping_add(1);
                self.library_content_matches = None;
            }
            Err(err) => {
                lib.regex_error = Some(err);
                lib.reset_content_search_progress();
                self.library_search_generation = self.library_search_generation.wrapping_add(1);
                self.library_content_matches = None;
            }
        }
    }

    pub(super) fn spawn_library_content_search(&mut self, cx: &mut Context<Self>) {
        const LIBRARY_CONTENT_SEARCH_BATCH_BUDGET: Duration = Duration::from_millis(40);

        self.library_search_generation = self.library_search_generation.wrapping_add(1);
        let generation = self.library_search_generation;
        let query = self.state.chrome.document_library.search_query.clone();
        let use_regex = self.state.chrome.document_library.use_regex;
        let Ok(Some(mut matcher)) = compile_library_matcher(&query, use_regex) else {
            self.state
                .chrome
                .document_library
                .reset_content_search_progress();
            self.library_content_matches = None;
            return;
        };
        let mut paths = self
            .library_search_paths
            .clone()
            .unwrap_or_else(|| Arc::new(collect_all_scanned_paths(&self.library_scanned_roots)));
        if paths.is_empty() {
            self.state
                .chrome
                .document_library
                .reset_content_search_progress();
            self.library_content_matches = Some(BTreeSet::new());
            return;
        }
        let total = paths.len();
        self.state
            .chrome
            .document_library
            .begin_content_search(total);
        self.library_content_matches = Some(BTreeSet::new());
        cx.notify();

        let mut sandbox = self.state.session.sandbox().clone();
        let mut text_cache = Arc::clone(&self.library_text_cache);
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let mut cursor = 0usize;
            while cursor < total {
                let (ret_paths, next_cursor, batch_matches, ret_matcher, ret_sandbox, ret_cache) =
                    cx.background_executor()
                        .spawn(async move {
                            let (next_cursor, batch_matches) = search_library_content_batch(
                                &paths,
                                cursor,
                                &matcher,
                                &sandbox,
                                &text_cache,
                                LIBRARY_CONTENT_SEARCH_BATCH_BUDGET,
                            );
                            (
                                paths,
                                next_cursor,
                                batch_matches,
                                matcher,
                                sandbox,
                                text_cache,
                            )
                        })
                        .await;
                paths = ret_paths;
                matcher = ret_matcher;
                sandbox = ret_sandbox;
                text_cache = ret_cache;
                let finished = next_cursor >= total;

                let keep_going = cx.update(|app| {
                    weak.update(app, |view, cx| {
                        if view.library_search_generation != generation {
                            return false;
                        }
                        view.state
                            .chrome
                            .document_library
                            .update_content_search_progress(next_cursor, total);
                        if !batch_matches.is_empty() {
                            view.library_model = None;
                        }
                        view.library_content_matches
                            .get_or_insert_with(BTreeSet::new)
                            .extend(batch_matches);
                        if finished {
                            view.state
                                .chrome
                                .document_library
                                .reset_content_search_progress();
                        }
                        cx.notify();
                        !finished
                    })
                    .unwrap_or(false)
                });
                if !keep_going {
                    break;
                }
                cursor = next_cursor;
            }
        })
        .detach();
    }

    pub(super) fn refresh_library_edition_metadata(&mut self) {
        if !self
            .state
            .edition_hooks
            .supports_library_status_tags_sort(&self.state.session)
        {
            self.state.chrome.document_library.edition_metadata.clear();
            return;
        }
        let collected;
        let paths: &[PathBuf] = if let Some(ref cached) = self.library_search_paths {
            cached.as_slice()
        } else {
            collected = collect_all_scanned_paths(&self.library_scanned_roots);
            &collected
        };
        self.state.chrome.document_library.edition_metadata = if paths.is_empty() {
            std::collections::BTreeMap::new()
        } else {
            self.state.edition_hooks.library_document_metadata(
                &self.state.session,
                &self.state.profile,
                paths,
            )
        };
    }

    pub(super) fn set_document_library_sort_field(
        &mut self,
        field: crate::profile::DocumentLibrarySortField,
        cx: &mut Context<Self>,
    ) {
        if self.state.settings.document_library.sort_field != field {
            self.state.settings.document_library.sort_field = field;
            self.library_model = None;
            let _ = self.state.sync_and_persist_settings();
            if !self.state.chrome.document_library.selected_paths.is_empty() {
                let model = self.build_projected_library_model();
                self.state
                    .chrome
                    .document_library
                    .prune_selection_to_visible(&model.visible_paths_order);
            }
            cx.notify();
        }
    }

    pub(super) fn toggle_document_library_sort_direction(&mut self, cx: &mut Context<Self>) {
        self.state.settings.document_library.sort_direction =
            self.state.settings.document_library.sort_direction.toggle();
        self.library_model = None;
        let _ = self.state.sync_and_persist_settings();
        cx.notify();
    }

    pub(super) fn build_projected_library_model(&mut self) -> Rc<DocumentLibraryModel> {
        let supports_status_tags = self
            .state
            .edition_hooks
            .supports_library_status_tags_sort(&self.state.session);
        self.library_model
            .get_or_insert_with(|| {
                Rc::new(
                    crate::document_library::build_document_library_model_with_sort(
                        &self.library_scanned_roots,
                        &self.state.settings.document_library,
                        &self.state.chrome.document_library,
                        self.library_content_matches.as_ref(),
                        supports_status_tags,
                    ),
                )
            })
            .clone()
    }

    // Only the virtual list's current range requests images. Each completion triggers
    // another paint, so scrolling never leaves a queue of obsolete offscreen jobs.
    pub(super) fn library_preview(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Option<TemplatePreviewEntry> {
        let generation = self.library_scan_generation;
        let mut previous = None;
        if let Some((checked, key)) = self.library_preview_keys.get(path) {
            let entry = key
                .as_ref()
                .and_then(|k| self.library_preview_cache.get_and_touch(k));
            if *checked == generation && (entry.is_some() || key.is_none()) {
                return entry.or(Some(TemplatePreviewEntry::Failed));
            }
            // Keep the last good image on screen while the next scan checks its version.
            previous = entry;
        }
        if self.library_preview_in_flight.len() >= 4
            || !self.library_preview_in_flight.insert(path.to_owned())
        {
            return previous;
        }
        let sandbox = self.state.session.sandbox().clone();
        let fonts = self.state.session.fonts_arc().clone();
        let cache_dir = self.state.effective_library_thumbnails_dir();
        let path = path.to_owned();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let bg_path = path.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let key = probe_template_preview_key(&bg_path, &sandbox)?;
                    let (fresh_key, rgba) = load_or_render_recent_thumbnail(
                        &bg_path, &key, &cache_dir, &sandbox, &fonts,
                    )?;
                    Ok::<_, String>((fresh_key, template_thumbnail_into_render_image(rgba)?))
                })
                .await;
            cx.update(|app| {
                let _ = weak.update(app, |view, cx| {
                    view.library_preview_in_flight.remove(&path);
                    if generation == view.library_scan_generation {
                        let key = result
                            .ok()
                            .map(|(key, img)| {
                                view.library_preview_cache
                                    .insert(key.clone(), TemplatePreviewEntry::Ready(img));
                                key
                            })
                            .or_else(|| {
                                let (_, key) = view.library_preview_keys.get(&path)?;
                                key.as_ref()
                                    .filter(|k| view.library_preview_cache.contains(k))
                                    .cloned()
                            });
                        view.library_preview_keys.insert(path, (generation, key));
                    }
                    cx.notify();
                });
            });
        })
        .detach();
        previous
    }

    pub(super) fn pick_and_add_library_folder(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let title =
            catalog(self.state.session.locale()).translate("documentLibrary.pickFolderTitle");
        let dialog = rfd::AsyncFileDialog::new()
            .set_title(&title)
            .set_parent(window);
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
                    let _ = win_handle.update(app, |_, _, app| {
                        if let Some(view_entity) = weak.upgrade() {
                            view_entity.update(app, |view, cx| {
                                view.add_library_folder_path(path, cx);
                            });
                        }
                    });
                }
            });
        })
        .detach();
    }

    pub(super) fn add_library_folder_path(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        if std::fs::symlink_metadata(&folder).is_ok_and(|meta| meta.file_type().is_symlink()) {
            self.state.chrome.last_status_banner =
                Some(catalog(self.state.session.locale()).translate("canvas.dropReasonSymlink"));
            cx.notify();
            return;
        }
        if let Err(err) = self.state.session.sandbox().resolve_read_dir(&folder) {
            self.state.chrome.last_status_banner = Some(err.to_string());
            cx.notify();
            return;
        }
        if add_library_folder(&mut self.state.settings.document_library, folder) {
            self.state.chrome.last_status_banner = None;
            let _ = self.state.sync_and_persist_settings();
            self.trigger_library_folder_scan(cx);
            cx.notify();
        }
    }

    pub(super) fn remove_library_folder_path(
        &mut self,
        root: &Path,
        folder: &Path,
        cx: &mut Context<Self>,
    ) {
        if remove_library_section(&mut self.state.settings.document_library, root, folder) {
            let _ = self.state.sync_and_persist_settings();
            if let Some(snapshot) = self
                .library_scanned_roots
                .iter_mut()
                .find(|r| r.root_path == root)
            {
                snapshot.exclude_subtree(folder);
                self.library_search_paths = None;
                self.library_model = None;
            }
            self.trigger_library_folder_scan(cx);
            let model = self.build_projected_library_model();
            self.state
                .chrome
                .document_library
                .prune_selection_to_visible(&model.visible_paths_order);
            cx.notify();
        }
    }

    pub(super) fn toggle_library_show_hidden(&mut self, folder: &Path, cx: &mut Context<Self>) {
        let _ = toggle_folder_show_hidden(&mut self.state.settings.document_library, folder);
        let _ = self.state.sync_and_persist_settings();
        self.library_model = None;
        let model = self.build_projected_library_model();
        self.state
            .chrome
            .document_library
            .prune_selection_to_visible(&model.visible_paths_order);
        cx.notify();
    }

    pub(super) fn toggle_library_section_collapsed(
        &mut self,
        folder: &Path,
        cx: &mut Context<Self>,
    ) {
        let _ = toggle_folder_collapsed(&mut self.state.settings.document_library, folder);
        let _ = self.state.sync_and_persist_settings();
        self.library_model = None;
        let model = self.build_projected_library_model();
        self.state
            .chrome
            .document_library
            .prune_selection_to_visible(&model.visible_paths_order);
        cx.notify();
    }

    pub(super) fn toggle_recent_section_collapsed(&mut self, cx: &mut Context<Self>) {
        self.state.settings.recent_section_collapsed =
            !self.state.settings.recent_section_collapsed;
        let _ = self.state.sync_and_persist_settings();
        cx.notify();
    }

    pub(super) fn toggle_templates_section_collapsed(&mut self, cx: &mut Context<Self>) {
        self.state.settings.templates_section_collapsed =
            !self.state.settings.templates_section_collapsed;
        let _ = self.state.sync_and_persist_settings();
        cx.notify();
    }
}
