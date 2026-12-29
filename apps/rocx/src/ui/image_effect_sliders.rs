use super::*;

impl AppWorkspaceView {
    /// Opens the contextual Image Settings sidebar on the Right dock when a drawing is selected,
    /// preserving any open Left dock pane (such as `Navigation`).
    pub(crate) fn open_image_sidebar_for_selection(&mut self) {
        if selected_picture_node_for_sidebar(&self.state.session).is_none()
            || self.state.chrome.is_panel_open(ActivePanel::ImageSettings)
        {
            return;
        }
        if self.panel_before_image_selection.is_none() {
            self.panel_before_image_selection = Some(self.state.chrome.pane_layout.right);
        }
        self.open_workspace_panel_in_dock(ActivePanel::ImageSettings, PaneDockSide::Right);
    }

    pub(super) fn create_image_pane_input(
        &mut self,
        role: ImagePaneInputRole,
        initial: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let input = cx.new(|cx| InputState::new(window, cx));
        self.syncing_image_controls = true;
        input.update(cx, |inp, cx| inp.set_value(initial, window, cx));
        self.syncing_image_controls = false;
        let sub = cx.subscribe_in(
            &input,
            window,
            move |view, entity, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    if view.syncing_image_controls {
                        return;
                    }
                    let raw = entity.read(cx).value().to_string();
                    view.commit_image_pane_input(role, entity, &raw, window, cx);
                }
                _ => {}
            },
        );
        self._chrome_subscriptions.push(sub);
        input
    }

    pub(super) fn ensure_image_pane_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ImagePaneInputEntities {
        let model = self.image_pane_model.clone();
        let w = match self.image_width_input.clone() {
            Some(existing) => existing,
            None => {
                let init = model
                    .as_ref()
                    .map_or_else(String::new, ImageSidebarModel::formatted_width);
                let created =
                    self.create_image_pane_input(ImagePaneInputRole::Width, init, window, cx);
                self.image_width_input = Some(created.clone());
                created
            }
        };
        let h = match self.image_height_input.clone() {
            Some(existing) => existing,
            None => {
                let init = model
                    .as_ref()
                    .map_or_else(String::new, ImageSidebarModel::formatted_height);
                let created =
                    self.create_image_pane_input(ImagePaneInputRole::Height, init, window, cx);
                self.image_height_input = Some(created.clone());
                created
            }
        };
        let op = match self.image_opacity_input.clone() {
            Some(existing) => existing,
            None => {
                let init = model
                    .as_ref()
                    .map_or_else(String::new, ImageSidebarModel::formatted_opacity);
                let created =
                    self.create_image_pane_input(ImagePaneInputRole::Opacity, init, window, cx);
                self.image_opacity_input = Some(created.clone());
                created
            }
        };
        let rot = match self.image_rotation_input.clone() {
            Some(existing) => existing,
            None => {
                let init = model
                    .as_ref()
                    .map_or_else(String::new, ImageSidebarModel::formatted_rotation);
                let created =
                    self.create_image_pane_input(ImagePaneInputRole::Rotation, init, window, cx);
                self.image_rotation_input = Some(created.clone());
                created
            }
        };
        let alt = match self.image_alt_text_input.clone() {
            Some(existing) => existing,
            None => {
                let init = model
                    .as_ref()
                    .map_or_else(String::new, |m| m.alt_text.clone());
                let created =
                    self.create_image_pane_input(ImagePaneInputRole::AltText, init, window, cx);
                let placeholder = catalog(self.state.session.locale())
                    .translate("dialogs.imageProperties.altTextPlaceholder");
                created.update(cx, |inp, cx| inp.set_placeholder(placeholder, window, cx));
                self.image_alt_text_input = Some(created.clone());
                created
            }
        };
        ImagePaneInputEntities {
            width: w,
            height: h,
            opacity: op,
            rotation: rot,
            alt_text: alt,
        }
    }

    pub(super) fn commit_image_pane_input(
        &mut self,
        role: ImagePaneInputRole,
        entity: &Entity<InputState>,
        raw: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(model) = self.image_pane_model.clone() else {
            return;
        };
        let cmd = match role {
            ImagePaneInputRole::Width => {
                model.dimension_change_command(true, raw, self.image_lock_aspect)
            }
            ImagePaneInputRole::Height => {
                model.dimension_change_command(false, raw, self.image_lock_aspect)
            }
            ImagePaneInputRole::Opacity => ImageSidebarModel::parse_opacity_input(raw)
                .map(|pct| model.opacity_command(pct, None)),
            ImagePaneInputRole::Rotation => ImageSidebarModel::parse_rotation_input(raw)
                .map(|deg| model.rotation_command(deg, None)),
            ImagePaneInputRole::AltText => {
                if raw.trim() == model.alt_text.trim() {
                    return;
                }
                Some(model.alt_text_command(raw))
            }
        };
        if let Some(req) = cmd {
            match self.state.session.execute_command(req) {
                Ok(_) => {
                    self.invalidate_document_caches();
                    cx.notify();
                    return;
                }
                Err(err) => {
                    self.state.chrome.set_status_banner(
                        crate::state::StatusBannerKind::Error,
                        localized_command_error(self.state.session.locale(), &err),
                    );
                }
            }
        }
        let revert = match role {
            ImagePaneInputRole::Width => model.formatted_width(),
            ImagePaneInputRole::Height => model.formatted_height(),
            ImagePaneInputRole::Opacity => model.formatted_opacity(),
            ImagePaneInputRole::Rotation => model.formatted_rotation(),
            ImagePaneInputRole::AltText => model.alt_text,
        };
        self.syncing_image_controls = true;
        entity.update(cx, |inp, cx| inp.set_value(revert, window, cx));
        self.syncing_image_controls = false;
        cx.notify();
    }

    pub(super) fn sync_image_input_if_unfocused(
        &mut self,
        entity_opt: Option<&Entity<InputState>>,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entity) = entity_opt else {
            return;
        };
        if entity.read(cx).focus_handle(cx).is_focused(window) {
            return;
        }
        if entity.read(cx).value().as_ref() != value {
            entity.update(cx, |inp, cx| inp.set_value(value, window, cx));
        }
    }

    pub(super) fn sync_image_sidebar_for_selection(
        &mut self,
        doc_id: DocumentId,
        rev: RevisionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current_selected = selected_picture_node_for_sidebar(&self.state.session);
        reconcile_image_crop_mode(
            &mut self.state.chrome.image_crop_mode,
            self.last_selected_drawing,
            current_selected,
            &self.state.session,
        );
        let was_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        if reconcile_image_selection_layout(
            &mut self.state.chrome.pane_layout,
            &mut self.last_selected_drawing,
            &mut self.panel_before_image_selection,
            current_selected,
        ) {
            self.state.reconcile_pane_docks();
            self.reconcile_pane_ephemeral_ui_state(was_version);
        }

        let next_key = (doc_id, rev, current_selected, self.state.measurement_system);
        if self.image_pane_key.as_ref() == Some(&next_key) {
            return;
        }
        self.image_pane_key = Some(next_key);
        self.image_pane_model = current_selected.and_then(|_| {
            ImageSidebarModel::from_session(&self.state.session, self.state.measurement_system)
        });

        let Some(model) = self.image_pane_model.clone() else {
            return;
        };
        let w_ent = self.image_width_input.clone();
        let h_ent = self.image_height_input.clone();
        let op_ent = self.image_opacity_input.clone();
        let rot_ent = self.image_rotation_input.clone();
        let alt_ent = self.image_alt_text_input.clone();
        self.syncing_image_controls = true;
        self.sync_image_input_if_unfocused(w_ent.as_ref(), model.formatted_width(), window, cx);
        self.sync_image_input_if_unfocused(h_ent.as_ref(), model.formatted_height(), window, cx);
        self.sync_image_input_if_unfocused(op_ent.as_ref(), model.formatted_opacity(), window, cx);
        self.sync_image_input_if_unfocused(
            rot_ent.as_ref(),
            model.formatted_rotation(),
            window,
            cx,
        );
        self.sync_image_input_if_unfocused(alt_ent.as_ref(), model.alt_text.clone(), window, cx);
        let slider_val = model.opacity_pct as f32;
        if (self.image_opacity_slider.read(cx).value().end() - slider_val).abs() >= 1.0 {
            self.image_opacity_slider
                .update(cx, |s, cx| s.set_value(slider_val, window, cx));
        }
        let rot_slider_val = model.rotation_deg() as f32;
        if (self.image_rotation_slider.read(cx).value().end() - rot_slider_val).abs() >= 0.5 {
            self.image_rotation_slider
                .update(cx, |s, cx| s.set_value(rot_slider_val, window, cx));
        }
        Self::sync_effect_slider(
            &self.image_brightness_slider,
            f32::from(model.effects.brightness),
            1.0,
            window,
            cx,
        );
        Self::sync_effect_slider(
            &self.image_contrast_slider,
            f32::from(model.effects.contrast),
            1.0,
            window,
            cx,
        );
        Self::sync_effect_slider(
            &self.image_saturation_slider,
            f32::from(model.effects.saturation),
            1.0,
            window,
            cx,
        );
        Self::sync_effect_slider(
            &self.image_gamma_slider,
            model.effects.gamma,
            0.02,
            window,
            cx,
        );
        self.syncing_image_controls = false;
    }

    pub(super) fn sync_table_sidebar_for_caret(&mut self, doc_id: DocumentId, rev: RevisionId) {
        let current_table = active_table_node_id(&self.state.session);
        let has_selected_image = selected_picture_node_for_sidebar(&self.state.session).is_some();
        let was_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        if reconcile_table_caret_layout(
            &mut self.state.chrome.pane_layout,
            &mut self.table_caret_tracker,
            current_table,
            has_selected_image,
        ) {
            self.state.reconcile_pane_docks();
            self.reconcile_pane_ephemeral_ui_state(was_version);
        }

        let sel_para = self.state.session.ordered_selection().start.paragraph_id;
        let next_key = (
            doc_id,
            rev,
            current_table.map(|_| sel_para),
            self.state.measurement_system,
        );
        if self.table_pane_key.as_ref() == Some(&next_key) {
            return;
        }
        self.table_pane_key = Some(next_key);
        self.table_pane_model = TableSidebarModel::from_session(&self.state.session);
    }

    pub(super) fn sync_effect_slider(
        slider: &Entity<SliderState>,
        target: f32,
        eps: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if (slider.read(cx).value().end() - target).abs() >= eps {
            slider.update(cx, |s, cx| s.set_value(target, window, cx));
        }
    }

    pub(super) fn create_image_effect_sliders(cx: &mut Context<Self>) -> ImageEffectSliders {
        let make_offset_slider = |cx: &mut Context<Self>| {
            cx.new(|_| {
                SliderState::new()
                    .min(-100.0)
                    .max(100.0)
                    .step(1.0)
                    .default_value(0.0)
            })
        };
        let brightness = make_offset_slider(cx);
        let contrast = make_offset_slider(cx);
        let saturation = make_offset_slider(cx);
        let gamma = cx.new(|_| {
            SliderState::new()
                .min(0.10)
                .max(10.0)
                .step(0.05)
                .default_value(1.0)
        });
        let sub_offset =
            |cx: &mut Context<Self>, slider: &Entity<SliderState>, key: &'static str| {
                cx.subscribe(slider, move |view, _, event: &SliderEvent, cx| {
                    if view.syncing_image_controls {
                        return;
                    }
                    let (raw, is_release) = match event {
                        SliderEvent::Change(val) => (val.end(), false),
                        SliderEvent::Release(val) => (val.end(), true),
                    };
                    let val_i16 = raw.round().clamp(-100.0, 100.0) as i16;
                    let group = *view
                        .effects_drag_history_group
                        .get_or_insert_with(|| HistoryGroup::fresh().0);
                    if let Some(ref model) = view.image_pane_model {
                        let mut patch = serde_json::Map::new();
                        patch.insert(key.to_owned(), json!(val_i16));
                        let cmd = model.effect_patch_command(patch, Some(group));
                        if view.state.session.execute_command(cmd).is_ok() {
                            view.invalidate_document_caches();
                        }
                    }
                    if is_release {
                        view.effects_drag_history_group = None;
                    }
                    cx.notify();
                })
            };
        let sub_gamma = cx.subscribe(&gamma, |view, _, event: &SliderEvent, cx| {
            if view.syncing_image_controls {
                return;
            }
            let (raw, is_release) = match event {
                SliderEvent::Change(val) => (val.end(), false),
                SliderEvent::Release(val) => (val.end(), true),
            };
            let g_val = ((raw * 100.0).round() / 100.0).clamp(0.10, 10.0);
            let group = *view
                .effects_drag_history_group
                .get_or_insert_with(|| HistoryGroup::fresh().0);
            if let Some(ref model) = view.image_pane_model {
                let mut patch = serde_json::Map::new();
                patch.insert("gamma".to_owned(), json!(g_val));
                let cmd = model.effect_patch_command(patch, Some(group));
                if view.state.session.execute_command(cmd).is_ok() {
                    view.invalidate_document_caches();
                }
            }
            if is_release {
                view.effects_drag_history_group = None;
            }
            cx.notify();
        });
        let subs = vec![
            sub_offset(cx, &brightness, "brightness"),
            sub_offset(cx, &contrast, "contrast"),
            sub_offset(cx, &saturation, "saturation"),
            sub_gamma,
        ];
        ImageEffectSliders {
            brightness,
            contrast,
            saturation,
            gamma,
            subs,
        }
    }

    pub(super) fn execute_image_sidebar_commands(
        &mut self,
        cmds: impl IntoIterator<Item = CommandRequest>,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        for req in cmds {
            match self.state.session.execute_command(req) {
                Ok(_) => changed = true,
                Err(err) => {
                    self.state.chrome.set_status_banner(
                        crate::state::StatusBannerKind::Error,
                        localized_command_error(self.state.session.locale(), &err),
                    );
                    break;
                }
            }
        }
        if changed {
            self.invalidate_document_caches();
        }
        cx.notify();
    }

    pub(super) fn ensure_find_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(ref existing) = self.find_input {
            return existing.clone();
        }
        let placeholder =
            catalog(self.state.session.locale()).translate("navigation.find.placeholder");
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let sub =
            cx.subscribe_in(
                &input,
                window,
                |view, entity, event: &InputEvent, _, cx| match event {
                    InputEvent::Change => {
                        view.find_query = entity.read(cx).value().to_string();
                        view.find_key = None;
                        view.active_find_index = 0;
                        cx.notify();
                    }
                    InputEvent::PressEnter { shift, .. } => {
                        view.find_query = entity.read(cx).value().to_string();
                        if *shift {
                            view.step_find_match(-1, cx);
                        } else {
                            view.step_find_match(1, cx);
                        }
                    }
                    _ => {}
                },
            );
        self._chrome_subscriptions.push(sub);
        self.find_input = Some(input.clone());
        input
    }

    pub(super) fn ensure_start_screen_search_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(ref existing) = self.start_screen_search_input {
            return existing.clone();
        }
        let placeholder =
            catalog(self.state.session.locale()).translate("startScreen.searchPlaceholder");
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let initial_query = self.state.chrome.start_screen.search_query.clone();
        if !initial_query.is_empty() {
            input.update(cx, |inp, cx| inp.set_value(initial_query, window, cx));
        }
        let sub = cx.subscribe_in(&input, window, |view, entity, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                view.state.chrome.start_screen.search_query = entity.read(cx).value().to_string();
                if view.state.chrome.start_screen.selected_category == StartScreenCategory::Settings
                {
                    view.state.chrome.start_screen.selected_category = StartScreenCategory::All;
                }
                cx.notify();
            }
        });
        self._chrome_subscriptions.push(sub);
        self.start_screen_search_input = Some(input.clone());
        input
    }

    pub(crate) fn trigger_open_start_screen(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_backstage(window, cx);
        if self
            .state
            .request_dirty_guard(PendingLifecycleAction::ShowStartScreen)
        {
            self.open_start_screen_now(window, cx);
        } else {
            self.sync_active_dialog_to_window(window, cx);
            cx.notify();
        }
    }

    pub(super) fn open_start_screen_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keytips.reset();
        self.alt_tracker.cancel();
        self.classic_menu.clear_popup();
        self.state.chrome.backstage_open = false;
        self.state.chrome.start_screen.visible = true;
        self.state.chrome.start_screen.selected_category = StartScreenCategory::All;
        self.home_template_language = None;
        self.backstage_templates_loaded = false;
        self.backstage_templates_lang = None;
        self.recent_preview_keys_source = None;
        self.recent_preview_keys.clear();
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn close_start_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = dismiss_start_screen_state(&mut self.state.chrome);
        self.apply_backstage_focus(Some(BackstageFocusTarget::Canvas), window, cx);
        cx.notify();
    }

    pub(super) fn toggle_start_screen_on_startup(&mut self, cx: &mut Context<Self>) {
        self.state.settings.show_start_screen = !self.state.settings.show_start_screen;
        let _ = self.state.sync_and_persist_settings();
        cx.notify();
    }

    pub(super) fn save_start_screen_settings(&mut self, cx: &mut Context<Self>) {
        let _ = save_start_screen_settings_state(&mut self.state);
        cx.notify();
    }

    pub(super) fn toggle_pin_recent_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        let _ = self.state.settings.toggle_pin_recent_file(path);
        let _ = self.state.sync_and_persist_settings();
        cx.notify();
    }

    pub(super) fn remove_recent_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.state.settings.remove_recent_file(path);
        let _ = self.state.sync_and_persist_settings();
        cx.notify();
    }

    pub(super) fn ensure_comment_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<InputState>, Entity<InputState>, Entity<InputState>) {
        let locale = self.state.session.locale();
        let cat = catalog(locale);
        let composer = self.ensure_single_comment_input(
            CommentInputRole::Composer,
            cat.translate("comments.addComment"),
            window,
            cx,
        );
        let reply = self.ensure_single_comment_input(
            CommentInputRole::Reply,
            cat.translate("comments.replyPlaceholder"),
            window,
            cx,
        );
        let edit = self.ensure_single_comment_input(
            CommentInputRole::Edit,
            cat.translate("comments.editText"),
            window,
            cx,
        );
        (composer, reply, edit)
    }

    pub(super) fn ensure_single_comment_input(
        &mut self,
        role: CommentInputRole,
        placeholder: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let slot = match role {
            CommentInputRole::Composer => &self.comment_composer_input,
            CommentInputRole::Reply => &self.comment_reply_input,
            CommentInputRole::Edit => &self.comment_edit_input,
        };
        if let Some(existing) = slot {
            return existing.clone();
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let sub = cx.subscribe_in(
            &input,
            window,
            move |view, entity, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { shift: false, .. } = event {
                    let text = entity.read(cx).value().to_string();
                    match role {
                        CommentInputRole::Composer => {
                            view.submit_new_comment_from_pane(text, window, cx)
                        }
                        CommentInputRole::Reply => {
                            if let Some(pid) = view.active_reply_comment_id.clone() {
                                view.submit_reply_from_pane(pid, text, window, cx);
                            }
                        }
                        CommentInputRole::Edit => {
                            if let Some(cid) = view.editing_comment_id.clone() {
                                view.submit_edit_from_pane(cid, text, window, cx);
                            }
                        }
                    }
                }
            },
        );
        self._chrome_subscriptions.push(sub);
        match role {
            CommentInputRole::Composer => self.comment_composer_input = Some(input.clone()),
            CommentInputRole::Reply => self.comment_reply_input = Some(input.clone()),
            CommentInputRole::Edit => self.comment_edit_input = Some(input.clone()),
        }
        input
    }

    pub(super) fn clear_comment_focus_and_inline_state(&mut self) {
        self.focus_comment_composer = false;
        self.focus_comment_thread = false;
        self.active_reply_comment_id = None;
        self.editing_comment_id = None;
    }

    pub(super) fn reconcile_pane_ephemeral_ui_state(&mut self, was_version: bool) {
        if !self.state.chrome.is_panel_open(ActivePanel::Comments) {
            self.clear_comment_focus_and_inline_state();
        }
        let is_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        if is_version && !was_version {
            self.bump_version_history_epoch();
        } else if !is_version {
            self.clear_version_pane_inline_state();
        }
    }
}
